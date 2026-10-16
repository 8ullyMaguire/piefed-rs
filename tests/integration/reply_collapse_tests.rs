//! A thread behaviour whose two halves cancelled into "nothing happens".
//!
//! `post_reply.collapsible` was in the schema with no consumer, declared
//! `BOOLEAN DEFAULT FALSE` where pyfedi declares `default=True`, and no reply
//! insert named it — so every reply in this port was permanently
//! non-collapsible. The viewer's `reply_hide_threshold` was stored, exposed on
//! two settings surfaces, and read by nothing.
//!
//! Those two omissions cancel. pyfedi's hide filter is
//! `score > threshold OR collapsible == false` (`app/post/util.py:163`): a reply
//! that is not collapsible is never hidden. With every reply non-collapsible, the
//! filter could not have hidden anything even if it had been implemented — and
//! with no filter, the wrong default was invisible. Each bug hid the other, so
//! any test of one alone would have passed.
//!
//! The rule as upstream actually states it, three parts:
//!   * stamped at insert: `collapsible = user.id != post.user_id` (`models.py:2933`)
//!   * hide: `reply_hide_threshold` and not a moderator of the post's community
//!   * collapse: `(score <= reply_collapse_threshold and collapsible) or deleted`
//!     (`templates/post/_post_reply_teaser.html:12`), `-10` for a reader who is
//!     not signed in, and `-1000` — never — when a signed-in viewer's threshold is
//!     falsy (`app/post/routes.py:235`); both halves exempt a moderator.

use reqwest;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").unwrap_or_else(|_| {
        panic!(
            "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
             PIEFED_TEST_URL=http://localhost:8099"
        )
    })
}

fn unique(suffix: &str) -> String {
    // The clock alone is not enough: two threads can read the same tick under a coarse clock,
    // and a duplicate name is a 500 from the unique index rather than a test failure you can
    // read (observed as `community_name_key`, "Database error"). The counter makes uniqueness
    // within this process a property of the code rather than of the clock's resolution.
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{}_{}_{:x}_{}",
        suffix,
        std::process::id(),
        ts as u64,
        N.fetch_add(1, Ordering::Relaxed)
    )
}

async fn register(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let password = "piefed-test-pw-1";
    let resp = client
        .post(format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@example.org", username),
            "password": password
        }))
        .send()
        .await
        .expect("register failed");
    assert!(resp.status().is_success(), "register: {}", resp.status());
    let resp = client
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": username, "password": password}))
        .send()
        .await
        .expect("login failed");
    let body: Value = resp.json().await.expect("login returned no json");
    let token = body["token"].as_str().expect("no token").to_string();
    (username, token)
}

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let name = unique("collapse");
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": name, "title": "Collapse", "description": "threads"}))
        .send()
        .await
        .expect("create community failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    body["id"]
        .as_i64()
        .or_else(|| body["community"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id in {body}"))
}

async fn create_post(client: &reqwest::Client, token: &str, community_id: i64) -> i64 {
    let resp = client
        .post(format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"title": unique("thread"), "community_id": community_id, "body": "a thread"}))
        .send()
        .await
        .expect("create post failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    body["id"]
        .as_i64()
        .unwrap_or_else(|| panic!("no post id in {body}"))
}

async fn reply(client: &reqwest::Client, token: &str, post_id: i64, body: &str) -> i64 {
    let resp = client
        .post(format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "body": body}))
        .send()
        .await
        .expect("reply failed");
    let status = resp.status();
    let created: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "reply ({status}): {created}");
    created["id"]
        .as_i64()
        .or_else(|| created["comment"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no reply id in {created}"))
}

async fn set_thresholds(
    client: &reqwest::Client,
    token: &str,
    hide: Option<i32>,
    collapse: Option<i32>,
) {
    let mut body = json!({});
    if let Some(h) = hide {
        body["reply_hide_threshold"] = json!(h);
    }
    if let Some(c) = collapse {
        body["reply_collapse_threshold"] = json!(c);
    }
    let resp = client
        .post(format!("{}/api/settings", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&body)
        .send()
        .await
        .expect("settings failed");
    assert!(
        resp.status().is_success(),
        "settings returned {}",
        resp.status()
    );
}

/// The core listing, as a given viewer (or as nobody).
async fn core_comments(client: &reqwest::Client, post_id: i64, token: Option<&str>) -> Value {
    let mut req = client.get(format!("{}/api/comments?post_id={}", base_url(), post_id));
    if let Some(t) = token {
        req = req.header("Authorization", format!("Bearer {}", t));
    }
    let resp = req.send().await.expect("comment listing failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "listing ({status}): {body}");
    body
}

/// The alpha listing, which carries the same fields (a field on one surface and
/// not the other is a field missing from a page).
async fn alpha_comments(client: &reqwest::Client, post_id: i64, token: Option<&str>) -> Value {
    let mut req = client.get(format!(
        "{}/api/alpha/comment/list?post_id={}",
        base_url(),
        post_id
    ));
    if let Some(t) = token {
        req = req.header("Authorization", format!("Bearer {}", t));
    }
    let resp = req.send().await.expect("alpha listing failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "alpha listing ({status}): {body}");
    body
}

fn core_of_opt<'a>(body: &'a Value, id: i64) -> Option<&'a Value> {
    body["comments"]
        .as_array()
        .unwrap_or_else(|| panic!("no comments array in {body}"))
        .iter()
        .find(|c| c["id"].as_i64() == Some(id))
}

fn core_of<'a>(body: &'a Value, id: i64) -> &'a Value {
    core_of_opt(body, id).unwrap_or_else(|| panic!("reply {id} missing from {body}"))
}

/// The alpha listing returns each reply as a card with the reply nested under
/// `comment`, so the fields under test are one level down from the core shape —
/// a difference worth stating rather than flattening, because a client reads both.
fn alpha_of<'a>(body: &'a Value, id: i64) -> Option<&'a Value> {
    body["comments"]
        .as_array()
        .or_else(|| body["replies"].as_array())?
        .iter()
        .find(|c| c["comment"]["id"].as_i64() == Some(id))
        .map(|card| &card["comment"])
}

/// The stamp: a reply by the post's own author is not collapsible, everyone
/// else's is — on both surfaces, because the client renders one thread.

/// Grant `username` the instance-admin role.
///
/// This is the file's ONE deliberate database write, and it is here because there is no
/// other way: the only endpoint that grants a role is `POST /api/admin/users/{id}/role`,
/// which `require_admin` gates, and a fresh instance has no administrator and nothing that
/// seeds one (`backend/src/admin.rs` is the only writer of `user_role`). An operator of a
/// brand-new port has the same dead end; that is recorded as its own item rather than
/// papered over here. The write mirrors `admin::change_role`'s find-or-create of the role
/// so it stays correct whichever way that constraint is declared.
async fn make_instance_admin(username: &str) {
    let url = std::env::var("DATABASE_URL")
        .expect("the lane exports DATABASE_URL (scripts/test-lane.sh)");
    let pool = sqlx::PgPool::connect(&url)
        .await
        .expect("connect to the lane's postgres");
    sqlx::query(
        "INSERT INTO role (name) SELECT 'admin' WHERE NOT EXISTS (SELECT 1 FROM role WHERE LOWER(name) = 'admin')",
    )
    .execute(&pool)
    .await
    .expect("find-or-create the admin role");
    let user_id: i64 = sqlx::query_scalar("SELECT id FROM \"user\" WHERE user_name = $1")
        .bind(username)
        .fetch_one(&pool)
        .await
        .expect("the registered user exists");
    sqlx::query(
        "INSERT INTO user_role (user_id, role_id)
         SELECT $1, r.id FROM role r WHERE LOWER(r.name) = 'admin' ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("grant the admin role");
}

#[tokio::test]
async fn a_replys_collapsibility_is_decided_by_who_wrote_the_post() {
    let client = reqwest::Client::new();
    let (author, author_token) = register(&client, "tcauthor").await;
    let (_other, other_token) = register(&client, "tcother").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    let by_author = reply(&client, &author_token, post_id, "the author answers").await;
    let by_other = reply(&client, &other_token, post_id, "somebody else answers").await;

    let core = core_comments(&client, post_id, None).await;
    assert_eq!(
        core_of(&core, by_author)["collapsible"],
        json!(false),
        "the post's own author's reply is never collapsible — `collapsible=user.id != \
         post.user_id`, and it is the half of the rule that carries meaning: it is what \
         keeps an author's answers out of the low-score hide filter: {core}"
    );
    assert_eq!(
        core_of(&core, by_other)["collapsible"],
        json!(true),
        "anyone else's reply is collapsible: {core}"
    );

    let alpha = alpha_comments(&client, post_id, None).await;
    for (id, expected, who) in [
        (by_author, false, "the author's"),
        (by_other, true, "the other writer's"),
    ] {
        let row = alpha_of(&alpha, id)
            .unwrap_or_else(|| panic!("reply {id} missing from the alpha listing: {alpha}"));
        assert_eq!(
            row["collapsible"],
            json!(expected),
            "the alpha listing says something different about {who} reply than the core \
             listing does: {row}"
        );
    }
    let _ = author;
}

/// The hide filter, and the exemption that makes it safe: a reply the filter
/// would drop is kept when it cannot be collapsed.
#[tokio::test]
async fn a_low_scoring_reply_is_hidden_unless_it_cannot_be_collapsed() {
    let client = reqwest::Client::new();
    let (_author, author_token) = register(&client, "hdauthor").await;
    let (_writer, writer_token) = register(&client, "hdwriter").await;
    let (_viewer, viewer_token) = register(&client, "hdviewer").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    let by_author = reply(&client, &author_token, post_id, "the author's own answer").await;
    let by_writer = reply(&client, &writer_token, post_id, "a stranger's answer").await;

    // Both replies score 0, and the viewer wants replies at or below 5 hidden.
    set_thresholds(&client, &viewer_token, Some(5), None).await;

    let core = core_comments(&client, post_id, Some(&viewer_token)).await;
    let ids: Vec<i64> = core["comments"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_i64())
        .collect();
    assert!(
        !ids.contains(&by_writer),
        "a reply at or below the viewer's hide threshold is not in their listing: {core}"
    );
    assert!(
        ids.contains(&by_author),
        "and a reply that cannot be collapsed is never hidden, which is what protects \
         the post author's own answers: {core}"
    );
    assert_eq!(
        core["total"].as_i64(),
        Some(ids.len() as i64),
        "`total` counts what the page shows: {core}"
    );

    // Anonymous readers have no hide threshold, so both are there for them.
    let anon = core_comments(&client, post_id, None).await;
    let anon_ids: Vec<i64> = anon["comments"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_i64())
        .collect();
    assert!(
        anon_ids.contains(&by_writer) && anon_ids.contains(&by_author),
        "a reader with no threshold set sees both: {anon}"
    );

    // The same rule on the alpha listing.
    let alpha = alpha_comments(&client, post_id, Some(&viewer_token)).await;
    assert!(
        alpha_of(&alpha, by_writer).is_none(),
        "the alpha listing applies the viewer's hide rule too: {alpha}"
    );
    assert!(
        alpha_of(&alpha, by_author).is_some(),
        "and the same exemption: {alpha}"
    );
}

/// The collapse rule per viewer, including the value that means "never".
#[tokio::test]
async fn a_reply_collapses_at_the_viewers_own_threshold_and_a_moderator_sees_it_open() {
    let client = reqwest::Client::new();
    let (_author, author_token) = register(&client, "ccauthormod").await;
    let (_writer, writer_token) = register(&client, "ccwriter").await;
    let (_viewer, viewer_token) = register(&client, "ccviewer").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    // A creation normally scores 0, so a threshold of 1 is "collapse replies at
    // 0 or below" without needing eleven downvotes to reach -10.
    let by_writer = reply(&client, &writer_token, post_id, "a stranger's answer").await;

    // Nothing is collapsed for a reader with the default threshold: 0 > -10.
    let anon = core_comments(&client, post_id, None).await;
    assert_eq!(
        core_of(&anon, by_writer)["collapsed"],
        json!(false),
        "the default threshold is -10, and a reply at 0 is above it: {anon}"
    );

    set_thresholds(&client, &viewer_token, None, Some(1)).await;
    let raised = core_comments(&client, post_id, Some(&viewer_token)).await;
    assert_eq!(
        core_of(&raised, by_writer)["collapsed"],
        json!(true),
        "a reply at or below this viewer's threshold arrives collapsed: {raised}"
    );

    // A threshold of 0 is FALSY, and upstream reads a falsy threshold as -1000 —
    // "never collapse". Read as a number it would mean "collapse everything at or
    // below zero", which is the opposite.
    set_thresholds(&client, &viewer_token, None, Some(0)).await;
    let zero = core_comments(&client, post_id, Some(&viewer_token)).await;
    assert_eq!(
        core_of(&zero, by_writer)["collapsed"],
        json!(false),
        "a threshold of 0 means never, not always: {zero}"
    );

    // The author moderates this community, and both halves of the rule exempt a
    // moderator — otherwise the person who has to read the thread cannot.
    set_thresholds(&client, &author_token, None, Some(1)).await;
    let moderator = core_comments(&client, post_id, Some(&author_token)).await;
    assert_eq!(
        core_of(&moderator, by_writer)["collapsed"],
        json!(false),
        "a moderator reads the thread as it is: {moderator}"
    );
}

/// A deleted reply is collapsed for a signed-in reader, which is upstream's
/// signed-in branch only.
#[tokio::test]
async fn a_deleted_reply_is_collapsed_for_a_signed_in_reader_and_open_for_nobody() {
    let client = reqwest::Client::new();
    let (_author, author_token) = register(&client, "dlauthor").await;
    let (_writer, writer_token) = register(&client, "dlwriter").await;
    let (_viewer, viewer_token) = register(&client, "dlviewer").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    let doomed = reply(&client, &writer_token, post_id, "this will go").await;
    let deleted = client
        .delete(format!("{}/api/comments/{}", base_url(), doomed))
        .header("Authorization", format!("Bearer {}", writer_token))
        .send()
        .await
        .expect("delete failed");
    assert!(
        deleted.status().is_success(),
        "delete returned {}",
        deleted.status()
    );

    let signed_in = core_comments(&client, post_id, Some(&viewer_token)).await;
    assert_eq!(
        core_of(&signed_in, doomed)["collapsed"],
        json!(true),
        "a deleted reply is collapsed for a signed-in reader: {signed_in}"
    );

    let anon = core_comments(&client, post_id, None).await;
    assert_eq!(
        core_of(&anon, doomed)["collapsed"],
        json!(false),
        "and, as upstream writes it, not for a reader who is not signed in: {anon}"
    );
}

/// A moderator is offered the collapse control exactly where the endpoint would accept it.
///
/// The flag the client renders it from is the same server-side check the endpoint enforces, so
/// "offered" and "accepted" cannot diverge — the failure mode being avoided is a control that
/// appears for a reader whose request is then refused, or a moderator who is never offered one.
#[tokio::test]
async fn the_moderation_flag_matches_what_the_endpoint_accepts() {
    let client = reqwest::Client::new();
    // `register` returns (username, token) -- destructuring it the other way hands the
    // request a username as a bearer token and the first call fails with "Invalid or
    // expired token", which reads like an auth bug rather than a fixture mistake.
    let (_author, author_token) = register(&client, "flag-mod").await;
    let (_other, other_token) = register(&client, "flag-other").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;
    let reply_id = reply(&client, &author_token, post_id, "a reply by the author").await;

    // The community's creator moderates it; a reader with no standing does not; and an
    // anonymous read has none to report rather than a default that merely happens to be safe.
    let as_mod = core_comments(&client, post_id, Some(&author_token)).await;
    let as_other = core_comments(&client, post_id, Some(&other_token)).await;
    let anon = core_comments(&client, post_id, None).await;
    assert_eq!(
        core_of(&as_mod, reply_id)["can_moderate"],
        json!(true),
        "the community's moderator must be offered the control: {as_mod}"
    );
    assert_eq!(
        core_of(&as_other, reply_id)["can_moderate"],
        json!(false),
        "a reader with no standing must not be: {as_other}"
    );
    assert_eq!(
        core_of(&anon, reply_id)["can_moderate"],
        json!(false),
        "an anonymous read reports no standing: {anon}"
    );

    // And the flag is not decoration: the same request the control makes is accepted from the
    // moderator and refused from the other reader.
    let ok = client
        .post(format!("{}/api/alpha/comment/collapsible", base_url()))
        .bearer_auth(&author_token)
        .json(&json!({"comment_id": reply_id, "collapsible": false}))
        .send()
        .await
        .expect("toggle request failed");
    assert!(
        ok.status().is_success(),
        "the moderator's toggle was refused: {}",
        ok.status()
    );

    let refused = client
        .post(format!("{}/api/alpha/comment/collapsible", base_url()))
        .bearer_auth(&other_token)
        .json(&json!({"comment_id": reply_id, "collapsible": false}))
        .send()
        .await
        .expect("toggle request failed");
    assert!(
        !refused.status().is_success(),
        "a reader with no standing toggled a reply: {}",
        refused.status()
    );

    // The stored fact moved, which is what later readers are served from.
    let after = core_comments(&client, post_id, Some(&author_token)).await;
    assert_eq!(
        core_of(&after, reply_id)["collapsible"],
        json!(false),
        "the moderator's change must be the stored fact: {after}"
    );
}

/// An instance admin with NO standing in this community is exempt from both reply
/// visibility rules, on both surfaces — and that exemption is not the same question as
/// the moderation authority the moderator control asks.
///
/// Upstream exempts `viewer.is_admin_or_staff() or community.is_moderator()`
/// (`app/post/util.py:162`). The port used to exempt only the community moderator, with a
/// comment claiming the admin half could not be expressed because "on a single instance
/// there is no such user" — measured false: the operator IS the admin, and this test makes
/// one. The admin here deliberately creates neither the community nor the post, so the
/// exemption cannot be coming from the moderator path the way it would if the fixture
/// reused the author.
#[tokio::test]
async fn an_instance_admin_with_no_standing_sees_the_thread_open_on_both_surfaces() {
    let client = reqwest::Client::new();
    let (_author, author_token) = register(&client, "iaauthor").await;
    let (_writer, writer_token) = register(&client, "iawriter").await;
    let (_viewer, viewer_token) = register(&client, "iaviewer").await;
    let (admin, admin_token) = register(&client, "iaadmin").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;
    let by_writer = reply(&client, &writer_token, post_id, "a stranger's answer").await;
    make_instance_admin(&admin).await;

    // The control: an ordinary signed-in reader with the same threshold DOES see it collapsed,
    // so the admin's open thread is the exemption and not a threshold that failed to apply.
    set_thresholds(&client, &viewer_token, None, Some(1)).await;
    set_thresholds(&client, &admin_token, None, Some(1)).await;
    let viewer = core_comments(&client, post_id, Some(&viewer_token)).await;
    assert_eq!(
        core_of(&viewer, by_writer)["collapsed"],
        json!(true),
        "an ordinary reader at this threshold sees it collapsed: {viewer}"
    );
    let admin_view = core_comments(&client, post_id, Some(&admin_token)).await;
    assert_eq!(
        core_of(&admin_view, by_writer)["collapsed"],
        json!(false),
        "an instance admin with no standing here is exempt, as upstream's is_admin_or_staff is: {admin_view}"
    );

    // The alpha surface resolves the same question through the same call, so it must agree.
    let alpha_view = alpha_comments(&client, post_id, Some(&admin_token)).await;
    assert_eq!(
        alpha_of(&alpha_view, by_writer).expect("the reply is on the alpha listing")["collapsed"],
        json!(false),
        "the alpha listing exempts the admin too: {alpha_view}"
    );
    let alpha_viewer = alpha_comments(&client, post_id, Some(&viewer_token)).await;
    assert_eq!(
        alpha_of(&alpha_viewer, by_writer).expect("the reply is on the alpha listing")["collapsed"],
        json!(true),
        "and it still collapses for an ordinary reader: {alpha_viewer}"
    );
}

/// The moderator's override, and the consequence that makes it worth having: exempting a
/// reply from auto-collapse is what *un-hides* a buried one.
///
/// `app/shared/reply.py:514-536` is the rule — a moderator of the reply's community sets
/// `post_reply.collapsible`, either way — and `post_reply_options.html:156-169` is what it
/// looks like ("Exempt from auto-collapse" / "Allow auto-collapse"). It is not a cosmetic
/// flag: the hide filter only ever hides a reply that *can* be collapsed, so a moderator who
/// exempts a low-scoring reply has pulled it back into every reader's thread. That is the
/// assertion this test exists for — the flag changing is easy, the reader seeing it is the
/// feature — and it is why the payload's `collapsible` and `can_moderate` (whose only writer
/// was missing until this endpoint) are asserted on the same read.
#[tokio::test]
async fn a_moderator_can_exempt_a_reply_and_the_readers_thread_shows_it() {
    let client = reqwest::Client::new();
    let (_owner, owner_token) = register(&client, "cxowner").await;
    let (_writer, writer_token) = register(&client, "cxwriter").await;
    let (_viewer, viewer_token) = register(&client, "cxviewer").await;
    let community_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, community_id).await;

    let by_writer = reply(&client, &writer_token, post_id, "a buried answer").await;

    // The viewer wants replies scoring at or below 5 hidden; both replies score 0.
    set_thresholds(&client, &viewer_token, Some(5), None).await;

    let listing = |token: &str| {
        let client = client.clone();
        let token = token.to_string();
        async move { core_comments(&client, post_id, Some(&token)).await }
    };

    let before = listing(&viewer_token).await;
    assert!(
        core_of_opt(&before, by_writer).is_none(),
        "the premise: a score-0 reply by a stranger is hidden from this viewer: {before}"
    );

    // A reader with no standing cannot change it, and the answer is a refusal rather than
    // upstream's silence — the port's other moderation endpoints all speak.
    let resp = client
        .post(format!(
            "{}/api/comments/{}/collapsible/off",
            base_url(),
            by_writer
        ))
        .header("Authorization", format!("Bearer {}", writer_token))
        .send()
        .await
        .expect("collapse request failed");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::FORBIDDEN,
        "only a moderator of the community may exempt a reply"
    );

    // An unknown mode is a validation error, not a silent default.
    let resp = client
        .post(format!(
            "{}/api/comments/{}/collapsible/maybe",
            base_url(),
            by_writer
        ))
        .header("Authorization", format!("Bearer {}", owner_token))
        .send()
        .await
        .expect("collapse request failed");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::UNPROCESSABLE_ENTITY,
        "the mode is 'on' or 'off'"
    );

    // The moderator exempts it.
    let resp = client
        .post(format!(
            "{}/api/comments/{}/collapsible/off",
            base_url(),
            by_writer
        ))
        .header("Authorization", format!("Bearer {}", owner_token))
        .send()
        .await
        .expect("collapse request failed");
    assert!(
        resp.status().is_success(),
        "the community's moderator may exempt a reply (got {})",
        resp.status()
    );

    let after = listing(&viewer_token).await;
    let shown = core_of_opt(&after, by_writer).unwrap_or_else(|| {
        panic!("exempting a reply from collapse must un-hide it for the reader: {after}")
    });
    assert_eq!(
        shown["collapsible"], false,
        "the stored fact is what the moderator just set: {shown}"
    );
    assert_eq!(
        shown["can_moderate"], false,
        "and the flag the client gates its control on is about the *viewer*, not the reply: \
         a reader with no standing must not be offered the control: {shown}"
    );

    // The moderator's own read offers the control they just used.
    let as_mod = listing(&owner_token).await;
    assert_eq!(
        core_of(&as_mod, by_writer)["can_moderate"], true,
        "the community's owner is offered the control on the reply they exempted: {as_mod}"
    );

    // The control is two-way, and putting it back restores the hiding.
    let resp = client
        .post(format!(
            "{}/api/comments/{}/collapsible/on",
            base_url(),
            by_writer
        ))
        .header("Authorization", format!("Bearer {}", owner_token))
        .send()
        .await
        .expect("collapse request failed");
    assert!(resp.status().is_success(), "and it may be put back");
    let restored = listing(&viewer_token).await;
    assert!(
        core_of_opt(&restored, by_writer).is_none(),
        "allowing collapse again hides the buried reply, exactly as before: {restored}"
    );
}
