//! Mentions in replies: the notification and the federated object.
//!
//! Two ends of one feature were dead in this port, and each was dead on its own:
//!
//! * `GET /api/alpha/user/mentions` reads `notification WHERE notif_type = 6`
//!   (`backend/src/alpha_user_reply.rs`), and nothing in the port ever wrote a
//!   6 — a route whose only possible answer was an empty list;
//! * a reply's ActivityStreams Note hardcoded `"tag": []`, so a body that named
//!   someone federated with no `Mention` in it at all, on a path that was live
//!   (`POST /api/comments` → `enqueue_comment_create` → `reply_to_activity`).
//!
//! pyfedi does both in one function (`app/shared/tasks/notes.py::send_reply`,
//! `:89-160`): the recipients are the parent's author plus every `@name@server`
//! the body names; each local recipient gets a `NOTIF_MENTION` (6) row with
//! subtype `comment_mention`; every recipient becomes a `Mention` in the Note's
//! `tag` **and** an entry in its `cc`; and a copy of the Create is POSTed to each
//! mentioned actor's inbox, because being named is what delivers a reply to
//! someone who does not follow you.
//!
//! The two limits this port keeps, so that a missing mention is visible rather
//! than wrong: a handle that is not already a known user resolves to nothing
//! (pyfedi's `search_for_user` would fetch the remote actor over ActivityPub),
//! and the delivery loop dedupes by inbox URL rather than by instance domain.
//!
//! Needs a running server (`PIEFED_TEST_URL`) and its database (`DATABASE_URL`).

use reqwest;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").unwrap_or_else(|_| {
        panic!(
            "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
             PIEFED_TEST_URL=http://localhost:8099"
        )
    })
}

/// The domain the server believes it is, the same way it resolves it: an empty
/// `DOMAIN` is an unset `DOMAIN` (`config::stored_domain`). A mention of a local
/// user is only local when the handle's server equals this.
fn local_domain() -> String {
    std::env::var("DOMAIN")
        .ok()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

/// The test database — required, because these tests read rows the API does not
/// expose (the notification's subtype, the enqueued activity) and write an actor
/// the API cannot create (a remote user).
async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect(
        "DATABASE_URL must point at the test database (the lane exports it); \
         without it these tests cannot read the rows they assert on",
    );
    PgPool::connect(&url).await.expect("db connect")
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

async fn user_id(pool: &PgPool, username: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM \"user\" WHERE user_name = $1")
        .bind(username)
        .fetch_one(pool)
        .await
        .unwrap_or_else(|e| panic!("no user row for {username}: {e}"))
}

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": unique("mentionc"),
            "title": "Mentions",
            "description": "who is named"
        }))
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
        .json(&json!({
            "title": unique("mention-post"),
            "community_id": community_id,
            "body": "a post to be mentioned in"
        }))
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

/// Every `NOTIF_MENTION` row for one user about one comment.
async fn mention_rows(
    pool: &PgPool,
    user_id: i64,
    comment_id: i64,
) -> Vec<(String, Option<String>, Value)> {
    sqlx::query_as(
        r#"
        SELECT COALESCE(title, ''), subtype, COALESCE(targets, '{}'::jsonb)
        FROM notification
        WHERE user_id = $1
          AND notif_type = 6
          AND targets->>'comment_id' = $2
        "#,
    )
    .bind(user_id)
    .bind(comment_id.to_string())
    .fetch_all(pool)
    .await
    .expect("mention rows")
}

/// Every `NOTIF_MENTION` row about one comment, apart from one user's.
///
/// The excluded user is the parent's author, who is left out by a *different*
/// rule (`notes.py:119`, asserted in
/// `the_author_being_replied_to_is_never_notified_as_a_mention`). Tests about
/// which handles resolve must not also be asserting that rule, or one mutation
/// would redden both and neither would isolate anything.
async fn mention_rows_for_others(pool: &PgPool, comment_id: i64, exclude: i64) -> i64 {
    sqlx::query_scalar(
        r#"
        SELECT COUNT(*) FROM notification
        WHERE notif_type = 6
          AND targets->>'comment_id' = $1
          AND user_id <> $2
        "#,
    )
    .bind(comment_id.to_string())
    .bind(exclude)
    .fetch_one(pool)
    .await
    .expect("mention count")
}

/// A remote actor, as this instance would have stored them: `ap_id` is pyfedi's
/// `name@domain`, and the inbox is what delivery needs.
async fn insert_remote_user(pool: &PgPool, name: &str, domain: &str) -> i64 {
    sqlx::query_scalar(
        r#"
        INSERT INTO "user" (user_name, ap_id, ap_profile_id, ap_public_url, ap_domain, ap_inbox_url)
        VALUES ($1, $2, $3, $3, $4, $5)
        RETURNING id
        "#,
    )
    .bind(name)
    .bind(format!("{name}@{domain}"))
    .bind(format!("https://{domain}/u/{name}"))
    .bind(domain)
    .bind(format!("https://{domain}/inbox"))
    .fetch_one(pool)
    .await
    .expect("insert remote user")
}

/// The queued delivery addressed to one inbox.
async fn queued_to(pool: &PgPool, inbox: &str) -> Vec<Value> {
    sqlx::query_scalar("SELECT payload FROM send_queue WHERE payload->>'url' = $1")
        .bind(inbox)
        .fetch_all(pool)
        .await
        .expect("send_queue rows")
}

/// A reply naming a local user notifies them, and their mentions list serves it.
///
/// Three surfaces, one event: the notification row the writer creates, the alpha
/// mentions listing that reads it, and the port's own notification list. A
/// mention that lands in only one of them is a mention the other two cannot see.
#[tokio::test]
async fn a_reply_naming_a_local_user_notifies_them_and_lands_in_their_mentions() {
    let client = reqwest::Client::new();
    let (author, author_token) = register(&client, "mnlocalauthor").await;
    let (mentioned, mentioned_token) = register(&client, "mnlocalwho").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    let pool = pool().await;
    let mentioned_id = user_id(&pool, &mentioned).await;
    let unread_before: i32 =
        sqlx::query_scalar("SELECT COALESCE(unread_notifications, 0) FROM \"user\" WHERE id = $1")
            .bind(mentioned_id)
            .fetch_one(&pool)
            .await
            .expect("unread before");

    let reply_id = reply(
        &client,
        &author_token,
        post_id,
        &format!(
            "hello @{mentioned}@{} — please look at this",
            local_domain()
        ),
    )
    .await;

    // 1. The row the writer creates.
    let rows = mention_rows(&pool, mentioned_id, reply_id).await;
    assert_eq!(
        rows.len(),
        1,
        "a reply naming a local user writes exactly one NOTIF_MENTION for them; \
         before this, every reply wrote none and `/user/mentions` could only \
         answer with an empty list: {rows:?}"
    );
    assert_eq!(
        rows[0].1.as_deref(),
        Some("comment_mention"),
        "the subtype is pyfedi's word, not a number — it is what the mentions \
         query filters on (`app/api/alpha/utils/user.py:207`): {rows:?}"
    );
    assert_eq!(
        rows[0].2["post_id"].as_i64(),
        Some(post_id),
        "targets carries the post, the comment and the author for the client to \
         render the mention without a second request: {rows:?}"
    );

    let unread_after: i32 =
        sqlx::query_scalar("SELECT COALESCE(unread_notifications, 0) FROM \"user\" WHERE id = $1")
            .bind(mentioned_id)
            .fetch_one(&pool)
            .await
            .expect("unread after");
    assert_eq!(
        unread_after,
        unread_before + 1,
        "the recipient's counter moves with the notification (pyfedi: \
         `recipient.unread_notifications += 1`, `notes.py:146`)"
    );

    // 2. The alpha listing, which is the surface a client asks.
    let resp = client
        .get(format!("{}/api/alpha/user/mentions", base_url()))
        .header("Authorization", format!("Bearer {}", mentioned_token))
        .send()
        .await
        .expect("mentions listing failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "mentions listing ({status}): {body}");
    let mentions = body["mentions"]
        .as_array()
        .unwrap_or_else(|| panic!("no mentions array in {body}"));
    assert!(
        mentions
            .iter()
            .any(|m| m["comment_id"].as_i64() == Some(reply_id)),
        "the reply that named them is in their mentions list: {body}"
    );

    // 3. The port's own notification list, which must agree.
    let resp = client
        .get(format!("{}/api/notifications", base_url()))
        .header("Authorization", format!("Bearer {}", mentioned_token))
        .send()
        .await
        .expect("notifications listing failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let row = body["notifications"]
        .as_array()
        .unwrap_or_else(|| panic!("no notifications array in {body}"))
        .iter()
        .find(|n| n["subtype"].as_str() == Some("comment_mention") && n["notif_type"] == json!(6))
        .unwrap_or_else(|| {
            panic!(
                "the notification list says nothing about the mention — the same \
                 event, told differently on two surfaces: {body}"
            )
        });
    assert_eq!(
        row["url"].as_str(),
        Some(format!("https://{}/comment/{reply_id}", local_domain()).as_str()),
        "the notification points at the comment, at the server's own URL — \
         pyfedi writes `f\"{{SERVER_URL}}/comment/{{reply.id}}\"` (`notes.py:136`), \
         which is the canonical https one, not the address this test happens to \
         reach the server on: {row}"
    );
    let _ = author;
}

/// The parent's author is not notified as a mention.
///
/// pyfedi's exclusion (`notes.py:119`: `recipient.id != parent.author.id`) keeps
/// being answered from reading as being named — and a body that names the person
/// it answers is the ordinary case, not a corner.
#[tokio::test]
async fn the_author_being_replied_to_is_never_notified_as_a_mention() {
    let client = reqwest::Client::new();
    let (author, author_token) = register(&client, "mnparentauthor").await;
    let (_other, other_token) = register(&client, "mnparentother").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    let pool = pool().await;
    let author_id = user_id(&pool, &author).await;

    // The other user answers the post, naming the post's author back **and**
    // themselves — the two exclusions in one body.
    let reply_id = reply(
        &client,
        &other_token,
        post_id,
        &format!(
            "@{author}@{} thanks for the post — cc me @{_other}@{}",
            local_domain(),
            local_domain()
        ),
    )
    .await;

    let rows = mention_rows(&pool, author_id, reply_id).await;
    assert!(
        rows.is_empty(),
        "being answered is not being mentioned: the parent's author is excluded \
         from mention notifications even when the body names them: {rows:?}"
    );

    // …and naming themselves does not notify the replier either.
    let rows = mention_rows(&pool, user_id(&pool, &_other).await, reply_id).await;
    assert!(
        rows.is_empty(),
        "a user who names themselves gets nothing — pyfedi skips their own handle \
         while building the list (`notes.py:96`): {rows:?}"
    );
    let _ = author;
}

/// A reply that names nobody writes nothing and sends nothing.
#[tokio::test]
async fn a_reply_naming_nobody_mentions_nobody() {
    let client = reqwest::Client::new();
    let (author, author_token) = register(&client, "mnnobodyauthor").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    let pool = pool().await;
    let author_id = user_id(&pool, &author).await;
    let reply_id = reply(&client, &author_token, post_id, "no handles in this one").await;

    assert_eq!(
        mention_rows_for_others(&pool, reply_id, author_id).await,
        0,
        "an empty `tag` means nobody was named, not that mentions are unimplemented"
    );

    let copies: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM send_queue WHERE payload->'body'->'object'->>'id' LIKE '%/comment/' || $1",
    )
    .bind(reply_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("send_queue count");
    assert_eq!(
        copies, 0,
        "and no Create for a body that names nobody is queued to an inbox"
    );
}

/// The Create that federates carries a `Mention` per recipient, and a copy goes
/// to the mentioned remote actor's inbox.
///
/// This is the half a local notification cannot show: a remote reader learns who
/// was named from `tag` (to render the link) and is *delivered* the reply because
/// their actor is in the recipients. pyfedi appends every recipient to `cc`
/// as well (`notes.py:158`).
#[tokio::test]
async fn the_federated_create_names_the_recipients_and_reaches_the_remotes_inbox() {
    let client = reqwest::Client::new();
    let (author, author_token) = register(&client, "mnremoteauthor").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    let pool = pool().await;
    let remote_name = unique("mnremote");
    let remote_domain = format!("remote-{}.example", unique("mn"));
    let remote_id = insert_remote_user(&pool, &remote_name, &remote_domain).await;
    let remote_public = format!("https://{remote_domain}/u/{remote_name}");
    let remote_inbox = format!("https://{remote_domain}/inbox");

    let reply_id = reply(
        &client,
        &author_token,
        post_id,
        &format!("over to you @{remote_name}@{remote_domain}"),
    )
    .await;

    let queued = queued_to(&pool, &remote_inbox).await;
    assert_eq!(
        queued.len(),
        1,
        "being named is what delivers a reply to someone who does not follow you: \
         exactly one Create for the mentioned remote actor's inbox: {queued:?}"
    );
    let object = &queued[0]["body"]["object"];
    assert!(
        object["id"]
            .as_str()
            .is_some_and(|id| id.ends_with(&format!("/comment/{reply_id}"))),
        "the queued copy is this reply: {object}"
    );

    let tag = object["tag"]
        .as_array()
        .unwrap_or_else(|| panic!("no tag array in {object}"));
    let remote_mention = tag
        .iter()
        .find(|t| t["href"].as_str() == Some(remote_public.as_str()))
        .unwrap_or_else(|| panic!("no Mention for {remote_public} in {tag:?}"));
    assert_eq!(
        remote_mention["type"], "Mention",
        "a Mention is what a remote reader renders the link from: {remote_mention}"
    );
    assert_eq!(
        remote_mention["name"],
        format!("@{remote_name}@{remote_domain}"),
        "and the name is pyfedi's `mention_tag()`: {remote_mention}"
    );
    assert!(
        object["cc"].as_array().is_some_and(|cc| cc
            .iter()
            .any(|c| c.as_str() == Some(remote_public.as_str()))),
        "every recipient is appended to `cc` as well (`notes.py:158`): {object}"
    );

    // The parent's author is the first recipient, named or not — this is
    // `recipients = [parent.author]` reaching the object through the loader's
    // `COALESCE(parent.user_id, p.user_id)`.
    assert!(
        tag.iter().any(|t| t["name"]
            .as_str()
            .is_some_and(|n| n.ends_with(&format!("@{}", local_domain())))),
        "the author of the post being answered is a Mention too, without being \
         named in the body: {tag:?}"
    );

    // A local recipient is notified in-process and never POSTed to.
    let local_copies = queued_to(&pool, &format!("https://localhost/u/{author}")).await;
    assert!(
        local_copies.is_empty(),
        "a local recipient gets a notification, not a delivery: {local_copies:?}"
    );

    let local_rows = mention_rows(&pool, user_id(&pool, &remote_name).await, reply_id).await;
    assert!(
        local_rows.is_empty(),
        "a remote actor gets no local notification row: {local_rows:?}"
    );
    let _ = remote_id;
}

/// A handle that is not a known user is skipped, not guessed at.
///
/// pyfedi's `search_for_user` fetches an unknown remote actor over ActivityPub;
/// this port does not, so the mention is simply absent. Absent and correct beats
/// present and invented — and the reply still federates to whoever else is in the
/// list.
#[tokio::test]
async fn an_unknown_remote_handle_is_skipped_and_the_reply_still_federates() {
    let client = reqwest::Client::new();
    let (author, author_token) = register(&client, "mnstrangerauthor").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    let pool = pool().await;
    let reply_id = reply(
        &client,
        &author_token,
        post_id,
        "hi @nobody-at-all@nowhere.invalid are you there?",
    )
    .await;

    let queued: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM send_queue WHERE payload->>'url' = 'https://nowhere.invalid/inbox'",
    )
    .fetch_one(&pool)
    .await
    .expect("send_queue count");
    assert_eq!(
        queued, 0,
        "a handle this instance has never seen is not delivered to — nothing is \
         invented to deliver it to"
    );

    assert_eq!(
        mention_rows_for_others(&pool, reply_id, user_id(&pool, &author).await).await,
        0,
        "an unknown handle is skipped, and no mention row is written for the reply \
         either — the parent's author is excluded here because their rule is \
         asserted in its own test, not because nothing was notified"
    );
    let _ = author;
}
