//! Inbound vote activities (Tier 0): does a vote that arrives from a peer do what a
//! vote cast here does?
//!
//! The port handles seven inbound activity types. Upstream handles eighteen, and the
//! gap that matters most is the *counted* half of federation: `Like`, `EmojiReact`,
//! `Dislike` and `PollVote` were all dropped, and the two that were handled wrote
//! less than they should have. A score, an `up_votes` counter, a reply's `ranking`
//! and a post's `ranking` are what every listing, the collapse rule and the hide rule
//! read — so a remote vote that does not write them is a vote that did not happen.
//!
//! Each test below drives the same route a remote instance does: a signed POST to
//! `/inbox`, with a keypair generated here and published through `ap_key` (the same
//! mechanism `ap_federation_tests.rs` uses and explains). They then read the database
//! directly, because the subject is what the server *did*, not what it answered.
//!
//! Run with:
//!   PIEFED_TEST_URL=http://localhost:8099 PORT=8099 \
//!     cargo test --package ferrisfeed-tests --test ap_vote_tests
//!
//! | test | proves | does NOT prove |
//! |---|---|---|
//! | test_a_remote_upvote_leaves_a_post_as_a_local_one_does | a remote upvote writes `score`, `up_votes` AND the post's `ranking` — the last of which it never touched — and leaves the same counters a local vote of the same value leaves | that a remote instance sends the activity this shape |
//! | test_a_remote_upvote_on_a_reply_counts_and_ranks | a remote upvote on a comment writes the comment's counters and `ranking`, which it previously did not write at all | anything about how a remote renders the reply |
//! | test_undoing_a_remote_upvote_takes_the_counters_back | an `Undo` recomputes what the vote wrote instead of leaving an inflated score behind for ever | that a peer sends the Undo promptly |
//! | test_a_remote_emoji_react_is_an_upvote_and_is_recorded | `EmojiReact` counts as the upvote upstream makes it and lands in the reaction store this port serves | that the emoji renders the same as a remote's |
//! | test_a_remote_downvote_follows_the_communitys_policy | a `Dislike` is refused exactly where a local downvote is refused, and counts where it is not | interop with a specific peer |
//! | test_a_remote_poll_vote_counts_the_choice | a `PollVote` increments the named choice through the same function the local vote endpoint uses | that a remote renders the result the same way |
//! | test_a_vote_from_a_banned_instance_is_ignored | a defederated instance cannot move a score | anything about how the ban was decided |

use serde_json::{json, Value};
use sqlx::PgPool;

// ---------------------------------------------------------------------------
// Environment
// ---------------------------------------------------------------------------

/// No default, deliberately: the binary's own default port belongs to another
/// service on the build host, and a run pointed there reports somebody else's 404s.
fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect("PIEFED_TEST_URL must point at a running backend")
}

fn unique(suffix: &str) -> String {
    // The clock alone is not enough: two threads can read the same tick under a coarse clock,
    // and a duplicate name is a 500 from the unique index rather than a readable test failure
    // (observed as `community_name_key`, "Database error"). The counter makes uniqueness within
    // this process a property of the code rather than of the clock's resolution.
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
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

fn host_header() -> String {
    base_url()
        .replace("https://", "")
        .replace("http://", "")
}

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database");
    PgPool::connect(&url)
        .await
        .expect("connect to the test database")
}

// ---------------------------------------------------------------------------
// Local fixtures
// ---------------------------------------------------------------------------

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
    let name = unique("votes");
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": name, "title": "Votes", "description": "inbound votes"}))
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
            "title": unique("vote-thread"),
            "community_id": community_id,
            "body": "a thread to be voted on"
        }))
        .send()
        .await
        .expect("create post failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "create post ({status}): {body}");
    body["id"]
        .as_i64()
        .unwrap_or_else(|| panic!("no post id in {body}"))
}

async fn create_reply(client: &reqwest::Client, token: &str, post_id: i64) -> i64 {
    let resp = client
        .post(format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "body": unique("vote-reply")}))
        .send()
        .await
        .expect("reply failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "reply ({status}): {body}");
    body["id"]
        .as_i64()
        .or_else(|| body["comment"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no reply id in {body}"))
}

// ---------------------------------------------------------------------------
// A signer of this file's own
// ---------------------------------------------------------------------------

fn generate_keypair() -> (String, String) {
    let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
    let pkey = openssl::pkey::PKey::from_rsa(rsa).unwrap();
    (
        String::from_utf8(pkey.private_key_to_pem_pkcs8().unwrap()).unwrap(),
        String::from_utf8(pkey.public_key_to_pem().unwrap()).unwrap(),
    )
}

fn date_offset(secs: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(secs))
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

/// Sign a request the way a remote instance would: RSA-SHA256 over the header list,
/// PKCS#1 v1.5, `SHA-256=` digest over the raw body.
#[allow(clippy::too_many_arguments)]
fn signed_headers(
    method: &str,
    path: &str,
    host: &str,
    date: &str,
    body: &[u8],
    header_names: &[&str],
    private_pem: &str,
    key_id: &str,
) -> std::collections::HashMap<String, String> {
    use openssl::hash::{hash, MessageDigest};
    use openssl::sign::Signer;

    let digest = format!(
        "SHA-256={}",
        base64::encode(hash(MessageDigest::sha256(), body).unwrap())
    );
    let mut all: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    all.insert("host".into(), host.to_string());
    all.insert("date".into(), date.to_string());
    all.insert("digest".into(), digest);
    all.insert("content-type".into(), "application/activity+json".into());

    let mut lines: Vec<String> = Vec::new();
    for name in header_names {
        let value = match *name {
            "(request-target)" => format!("{} {}", method.to_lowercase(), path),
            other => all.get(other).cloned().unwrap_or_default(),
        };
        lines.push(format!("{}: {}", name.to_lowercase(), value));
    }
    let cleartext = lines.join("\n");

    let key = openssl::pkey::PKey::private_key_from_pem(private_pem.as_bytes()).unwrap();
    let mut signer = Signer::new(MessageDigest::sha256(), &key).unwrap();
    signer.set_rsa_padding(openssl::rsa::Padding::PKCS1).unwrap();
    signer.update(cleartext.as_bytes()).unwrap();
    let signature = base64::encode(signer.sign_to_vec().unwrap());

    let list = header_names
        .iter()
        .map(|s| s.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    all.insert(
        "signature".into(),
        format!(
            "keyId=\"{}\",headers=\"{}\",signature=\"{}\",algorithm=\"rsa-sha256\"",
            key_id, list, signature
        ),
    );
    all
}

/// A remote actor this server has never fetched: the `user` row the inbox resolves a
/// signer through, its public key in `ap_key`, and optionally an `instance` row so the
/// ban rule can be exercised.
struct Remote {
    url: String,
    user_id: i64,
    private_pem: String,
    key_id: String,
}

async fn register_remote(db: &PgPool, suffix: &str) -> Remote {
    let (private_pem, public_pem) = generate_keypair();
    let name = unique(suffix);
    // A URL that is NOT this instance's own domain: a vote arriving from *out there* is
    // the subject, and this instance's own domain would route replies to itself.
    let url = format!("{}/u/{}", base_url().replace("localhost", "127.0.0.1"), name).to_lowercase();
    let inbox = format!("http://127.0.0.1:9/u/{name}/inbox");
    let user_id: i64 = sqlx::query_scalar(
        r#"INSERT INTO "user" (user_name, ap_profile_id, public_key, ap_id, ap_inbox_url)
           VALUES ($1, $2, $3, $2, $4) RETURNING id"#,
    )
    .bind(&name)
    .bind(&url)
    .bind(&public_pem)
    .bind(&inbox)
    .fetch_one(db)
    .await
    .expect("register the remote actor");
    // `private_key` is NOT NULL here and is deliberately empty: the key this row
    // publishes is not this server's to use.
    sqlx::query("INSERT INTO ap_key (actor_url, private_key, public_key) VALUES ($1, '', $2)")
        .bind(&url)
        .bind(&public_pem)
        .execute(db)
        .await
        .expect("publish the remote actor's key");
    Remote {
        key_id: format!("{url}#main-key"),
        url,
        user_id,
        private_pem,
    }
}

/// POST a signed activity to `/inbox`, the route a remote instance uses.
async fn deliver(client: &reqwest::Client, actor: &Remote, activity: Value) -> reqwest::StatusCode {
    let body = serde_json::to_vec(&activity).unwrap();
    let headers = signed_headers(
        "POST",
        "/inbox",
        &host_header(),
        &date_offset(0),
        &body,
        &["(request-target)", "host", "date", "digest", "content-type"],
        &actor.private_pem,
        &actor.key_id,
    );
    client
        .post(format!("{}/inbox", base_url()))
        .header("content-type", "application/activity+json")
        .header("host", host_header())
        .header("date", &headers["date"])
        .header("digest", &headers["digest"])
        .header("signature", &headers["signature"])
        .body(body)
        .send()
        .await
        .expect("POST the signed activity")
        .status()
}

/// The base URL this instance names itself by.
///
/// Read from an actor document rather than assembled here, because the base comes from the
/// server's own configuration (`activitypub::base_url()` → `https://{domain}`, `:95`) and not
/// from the address the test dials. A fixture that guessed would test the guess.
async fn self_base(client: &reqwest::Client, username: &str) -> String {
    let doc: Value = client
        .get(format!("{}/u/{}", base_url(), username))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .expect("fetch the actor document")
        .json()
        .await
        .expect("the actor document is json");
    let id = doc["id"].as_str().expect("the actor document has an id");
    id.trim_end_matches(&format!("/u/{username}")).to_string()
}

/// The id this instance serves a post under.
///
/// This is the whole point of these tests, so it is stated where it is used: a locally
/// created post has NO `ap_id` (nothing writes that column for local content), and the
/// document is served under an id computed from the row — `{base}/post/{id}`
/// (`activitypub.rs:434`, and `{base}/comment/{id}` for a reply, `:557`). A peer reads that
/// id and names it back in `object`, so that is what these tests send.
fn post_url(base: &str, post_id: i64) -> String {
    format!("{base}/post/{post_id}")
}

fn reply_url(base: &str, reply_id: i64) -> String {
    format!("{base}/comment/{reply_id}")
}

/// The stored `ap_id`, which for locally-created content is NULL — asserted here because a
/// fixture that silently started working would mean the naming had changed underneath it.
async fn assert_no_stored_ap_id(db: &PgPool, table: &str, id: i64) {
    let stored: Option<String> =
        sqlx::query_scalar(&format!("SELECT ap_id FROM {table} WHERE id = $1"))
            .bind(id)
            .fetch_one(db)
            .await
            .expect("read ap_id");
    assert!(
        stored.is_none(),
        "this fixture assumes local {table} {id} has no stored ap_id; it now has {stored:?}, \
         so either the naming changed or the resolver's other branch is what is being tested"
    );
}

fn upvote(actor: &Remote, object: &str) -> Value {
    json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/activities/like/{}", actor.url, unique("l")),
        "type": "Like",
        "actor": actor.url,
        "object": object,
    })
}

/// The activity a peer sends when it takes a vote back.
fn undo_of(actor: &Remote, inner: &Value) -> Value {
    json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/activities/undo/{}", actor.url, unique("u")),
        "type": "Undo",
        "actor": actor.url,
        "object": inner,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// Two equivalent threads, one voted from outside and one voted here. The point is not
/// that a number went up — it is that the remote vote leaves the row in the state the
/// local vote path leaves, which is what makes a score comparable across the two doors.
/// `ranking` is asserted separately under its own name because it is the field that was
/// silently missing: the listing's order comes from it, and an inline UPDATE in the inbox
/// had set `score` and left `ranking` alone.
#[tokio::test]
async fn test_a_remote_upvote_leaves_a_post_as_a_local_one_does() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let (author, token) = register(&client, "vote_author").await;
    let community_id = create_community(&client, &token).await;
    let remote_post = create_post(&client, &token, community_id).await;
    let local_post = create_post(&client, &token, community_id).await;
    let actor = register_remote(&db, "voter").await;
    let base = self_base(&client, &author).await;
    assert_no_stored_ap_id(&db, "post", remote_post).await;

    // The remote door, naming the post the way this instance served it.
    let status = deliver(&client, &actor, upvote(&actor, &post_url(&base, remote_post))).await;
    assert!(
        status.is_success(),
        "a signed Like from a registered actor must be accepted, got {status}"
    );

    // The post's hot ranking is `log10`-scaled, so ONE upvote cannot move it: with the
    // score clamped at 1, log10(1) is 0 both before and after — measured, after a first
    // version of this test asserted `ranking` moved and was told `before = after =
    // 2363.2766`. It moves at the next decade boundary. Nine more distinct voters put the
    // score at 10, where log10(10) - log10(9) is visible; the assertion is on THAT step,
    // because the property under test is that a vote arriving from a peer recomputes the
    // ranking at all (the inline UPDATE it replaced never did).
    let mut voters = Vec::new();
    for i in 0..8 {
        voters.push(register_remote(&db, &format!("voter{i}")).await);
    }
    for v in &voters {
        let status = deliver(&client, v, upvote(v, &post_url(&base, remote_post))).await;
        assert!(status.is_success(), "signed Like: {status}");
    }
    let ranking_at_nine: Option<f64> =
        sqlx::query_scalar("SELECT ranking FROM post WHERE id = $1")
            .bind(remote_post)
            .fetch_one(&db)
            .await
            .expect("read the ranking at nine");
    let tenth = register_remote(&db, "voter_tenth").await;
    let status = deliver(
        &client,
        &tenth,
        upvote(&tenth, &post_url(&base, remote_post)),
    )
    .await;
    assert!(status.is_success(), "signed Like for the tenth: {status}");

    // The local door, for the same voter's worth of one upvote: a local account.
    let (_voter, voter_token) = register(&client, "local_voter").await;
    let resp = client
        .post(format!("{}/api/votes/post", base_url()))
        .header("Authorization", format!("Bearer {voter_token}"))
        .json(&json!({"post_id": local_post, "value": 1}))
        .send()
        .await
        .expect("local vote failed");
    assert!(resp.status().is_success(), "local vote: {}", resp.status());

    let remote_row: (i32, i32, i32, Option<f64>) =
        sqlx::query_as("SELECT score, up_votes, down_votes, ranking FROM post WHERE id = $1")
            .bind(remote_post)
            .fetch_one(&db)
            .await
            .expect("read the remotely-voted post");
    let local_row: (i32, i32, i32, Option<f64>) =
        sqlx::query_as("SELECT score, up_votes, down_votes, ranking FROM post WHERE id = $1")
            .bind(local_post)
            .fetch_one(&db)
            .await
            .expect("read the locally-voted post");


    assert_eq!(
        (remote_row.0, remote_row.1, remote_row.2),
        (10, 10, 0),
        "ten remote upvotes must write the counters a local path writes"
    );
    assert_eq!(
        (local_row.0, local_row.1, local_row.2),
        (1, 1, 0),
        "the local control: one local upvote leaves 1/1/0"
    );
    assert!(
        remote_row.1 == 10 && remote_row.2 == 0,
        "ten remote upvotes must leave the same shape a local path would: up_votes=10, \
         down_votes=0 (got {}/{})",
        remote_row.1,
        remote_row.2
    );
    assert!(
        remote_row.3.is_some(),
        "the post's ranking must be set, not left NULL"
    );
    assert_eq!(
        remote_row.0, 10,
        "ten distinct remote voters must each have counted"
    );
    assert_ne!(
        ranking_at_nine, remote_row.3,
        "crossing the decade must MOVE the post's ranking. The listing orders on ranking, \
         not on score, and the inline UPDATE this replaced left ranking at its insert-time \
         value for every vote that arrived from a peer: nine_upvotes={ranking_at_nine:?} \
         ten_upvotes={:?}",
        remote_row.3
    );
}

/// The comment counterpart, which is the one that wrote *nothing*: the inbox inserted the
/// vote row and stopped, so a remote upvote on a reply left its score at 0 — invisible to
/// the thread's ordering, to the collapse rule and to the hide rule, all of which read it.
#[tokio::test]
async fn test_a_remote_upvote_on_a_reply_counts_and_ranks() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let (author, token) = register(&client, "reply_author").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let reply_id = create_reply(&client, &token, post_id).await;
    let actor = register_remote(&db, "reply_voter").await;
    let base = self_base(&client, &author).await;

    let ranking_before: Option<f64> =
        sqlx::query_scalar("SELECT ranking FROM post_reply WHERE id = $1")
            .bind(reply_id)
            .fetch_one(&db)
            .await
            .expect("read the reply's ranking before the vote");

    let status = deliver(&client, &actor, upvote(&actor, &reply_url(&base, reply_id))).await;
    assert!(status.is_success(), "signed Like on a reply: {status}");

    // `post_reply.ranking` and `post.ranking` are both FLOAT8 (upstream declares
    // them `db.Float`, and SQLAlchemy's `Float` is Postgres `double precision`).
    // Reading one as the other is a decode error, not a wrong number, which is
    // how this fixture found out — the reply's ranking was REAL and the post's
    // was not, before migration 016 made both DOUBLE PRECISION.
    let (score, up_votes, ranking): (i32, i32, Option<f64>) =
        sqlx::query_as("SELECT score, up_votes, ranking FROM post_reply WHERE id = $1")
            .bind(reply_id)
            .fetch_one(&db)
            .await
            .expect("read the reply");

    assert_eq!(
        (score, up_votes),
        (1, 1),
        "a remote upvote on a reply must write its counters — the handler used to insert the \
         vote row and stop, leaving all three of score, up_votes and ranking at their defaults"
    );
    assert!(
        ranking.is_some(),
        "and its ranking, which the thread's ordering reads"
    );
    assert_ne!(
        ranking, ranking_before,
        "a remote upvote must move a reply's ranking too (before={ranking_before:?} after={ranking:?})"
    );
}

/// An undone vote has to un-write what it wrote. The row was deleted and the counters
/// were not, so a remote upvote that was taken back left a score inflated for ever.
#[tokio::test]
async fn test_undoing_a_remote_upvote_takes_the_counters_back() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let (author, token) = register(&client, "undo_author").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let actor = register_remote(&db, "undo_voter").await;
    let object = post_url(&self_base(&client, &author).await, post_id);

    let like = upvote(&actor, &object);
    let status = deliver(&client, &actor, like.clone()).await;
    assert!(status.is_success(), "signed Like: {status}");

    let after_vote: (i32, i32) =
        sqlx::query_as("SELECT score, up_votes FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("read after the vote");
    assert_eq!(
        after_vote,
        (1, 1),
        "the vote has landed before it is undone"
    );

    let status = deliver(&client, &actor, undo_of(&actor, &like)).await;
    assert!(status.is_success(), "signed Undo: {status}");

    let after_undo: (i32, i32, i64) = sqlx::query_as(
        "SELECT score, up_votes, (SELECT COUNT(*) FROM post_vote WHERE post_id = $1) FROM post WHERE id = $1",
    )
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("read after the undo");

    assert_eq!(
        after_undo,
        (0, 0, 0),
        "an undone upvote must leave no vote row AND no residue in the counters; \
         deleting the row alone left this post counting a vote that no longer existed"
    );
}

/// Upstream treats `EmojiReact` as an upvote (`app/activitypub/routes.py:1304`) and keeps
/// the emoji on the vote. There is no `post_vote.emoji` in this schema, so the vote lands
/// as the upvote it is, and the emoji goes to the reaction store this port already serves —
/// which had no inbound door at all before this.
#[tokio::test]
async fn test_a_remote_emoji_react_is_an_upvote_and_is_recorded() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let (author, token) = register(&client, "react_author").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let actor = register_remote(&db, "reactor").await;
    let object = post_url(&self_base(&client, &author).await, post_id);

    let status = deliver(
        &client,
        &actor,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/react/{}", actor.url, unique("e")),
            "type": "EmojiReact",
            "actor": actor.url,
            "object": object,
            "content": "🚀",
        }),
    )
    .await;
    assert!(status.is_success(), "signed EmojiReact: {status}");

    let (score, up_votes): (i32, i32) =
        sqlx::query_as("SELECT score, up_votes FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("read the post");
    assert_eq!(
        (score, up_votes),
        (1, 1),
        "EmojiReact is an upvote upstream and must be one here"
    );

    let reactions: Value =
        sqlx::query_scalar("SELECT emoji_reactions FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("read the reaction store");
    let users = &reactions["🚀"];
    assert!(
        users.is_array() && users.as_array().unwrap().iter().any(|u| u.as_str() == Some(&actor.user_id.to_string())),
        "the emoji must be recorded against the reacting actor, in the shape the local \
         reaction endpoint writes (got {reactions})"
    );
}

/// A downvote from outside must be accepted and refused on exactly the terms a local
/// downvote is — the community's own `downvote_accept_mode` — which is why the handler
/// calls `voting::check_downvote_allowed` rather than reimplementing the rule.
#[tokio::test]
async fn test_a_remote_downvote_follows_the_communitys_policy() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let (author, token) = register(&client, "downv_author").await;
    let community_id = create_community(&client, &token).await;
    let accepted_post = create_post(&client, &token, community_id).await;
    let refused_post = create_post(&client, &token, community_id).await;
    let actor = register_remote(&db, "downvoter").await;
    let base = self_base(&client, &author).await;

    let dislike = |object: &str| {
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/dislike/{}", actor.url, unique("d")),
            "type": "Dislike",
            "actor": actor.url,
            "object": object,
        })
    };

    // Accepted while the community's policy allows it.
    let status = deliver(&client, &actor, dislike(&post_url(&base, accepted_post))).await;
    assert!(status.is_success(), "signed Dislike: {status}");
    let (score, down_votes, votes): (i32, i32, i64) = sqlx::query_as(
        "SELECT score, down_votes, (SELECT COUNT(*) FROM post_vote WHERE post_id = $1) FROM post WHERE id = $1",
    )
    .bind(accepted_post)
    .fetch_one(&db)
    .await
    .expect("read the downvoted post");
    assert_eq!(
        (score, down_votes, votes),
        (-1, 1, 1),
        "an accepted remote downvote must count as -1"
    );

    // Now the community refuses downvotes, and the next one must not land.
    let resp = client
        .post(format!(
            "{}/api/communities/{}/settings",
            base_url(),
            community_id
        ))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"downvote_accept_mode": "no_one"}))
        .send()
        .await
        .expect("set the community policy");
    assert!(
        resp.status().is_success(),
        "the community policy must be settable: {}",
        resp.status()
    );
    // …and the fixture asserts the COLUMN, not the response: the settings route is the one
    // that owns this field (`community_settings.rs`, `POST /api/communities/:id/settings`),
    // and a setup that only checked a status code could pass while the rule stayed off.
    let stored_policy: String =
        sqlx::query_scalar("SELECT downvote_accept_mode FROM community WHERE id = $1")
            .bind(community_id)
            .fetch_one(&db)
            .await
            .expect("read the stored policy");
    assert_eq!(
        stored_policy, "no_one",
        "the fixture must actually change the community's policy before asserting on it"
    );

    let status = deliver(&client, &actor, dislike(&post_url(&base, refused_post))).await;
    assert!(
        status.is_success(),
        "a refused vote is still an accepted activity: the sender is a stranger and the \
         activity is theirs (got {status})"
    );
    let (score, down_votes): (i32, i32) =
        sqlx::query_as("SELECT score, down_votes FROM post WHERE id = $1")
            .bind(refused_post)
            .fetch_one(&db)
            .await
            .expect("read the refused post");
    assert_eq!(
        (score, down_votes),
        (0, 0),
        "where the community refuses downvotes, a remote downvote must not count"
    );
}

/// A poll vote arrives as a `PollVote` naming the post and the chosen text. The write goes
/// through `poll::cast_votes`, the same function the local endpoint calls, so the two
/// cannot disagree about what a vote means.
#[tokio::test]
async fn test_a_remote_poll_vote_counts_the_choice() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let (author, token) = register(&client, "poll_author").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let actor = register_remote(&db, "poll_voter").await;
    let object = post_url(&self_base(&client, &author).await, post_id);

    // The poll fixture is written directly: this test's subject is the inbound activity,
    // not the poll editor, and a poll created through the API would be a second thing under
    // test. The two choices and their table are the local endpoint's own.
    // `cast_votes` reads the poll to learn its mode and expiry, and answers 404 without it —
    // which is what this fixture found out the first time it ran.
    sqlx::query("INSERT INTO poll (post_id, mode, end_poll) VALUES ($1, 'single', NULL)")
        .bind(post_id)
        .execute(&db)
        .await
        .expect("seed the poll");
    for body in ["pineapple", "no pineapple"] {
        sqlx::query("INSERT INTO poll_choice (post_id, body, vote_count) VALUES ($1, $2, 0)")
            .bind(post_id)
            .bind(body)
            .execute(&db)
            .await
            .expect("seed a poll choice");
    }

    let status = deliver(
        &client,
        &actor,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/pollvote/{}", actor.url, unique("p")),
            "type": "PollVote",
            "actor": actor.url,
            "object": object,
            "choice_text": "pineapple",
        }),
    )
    .await;
    assert!(status.is_success(), "signed PollVote: {status}");

    let (chosen, other): (i32, i32) = sqlx::query_as(
        "SELECT (SELECT vote_count FROM poll_choice WHERE post_id = $1 AND body = 'pineapple'), \
                (SELECT vote_count FROM poll_choice WHERE post_id = $1 AND body = 'no pineapple')",
    )
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("read the choice counts");
    assert_eq!(chosen, 1, "the named choice must count the vote");
    assert_eq!(other, 0, "and no other choice may");

    let stored: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM poll_choice_vote pcv JOIN poll_choice pc ON pc.id = pcv.poll_choice_id \
         WHERE pc.post_id = $1 AND pcv.user_id = $2",
    )
    .bind(post_id)
    .bind(actor.user_id)
    .fetch_one(&db)
    .await
    .expect("count the stored vote");
    assert_eq!(stored, 1, "the vote must be stored against the actor");
}

/// Defederation has to reach the inbox. Upstream refuses to act on a vote from a banned
/// instance (`app/activitypub/routes.py:2350`); without the same check, an instance the
/// site has banned could still move a score.
#[tokio::test]
async fn test_a_vote_from_a_banned_instance_is_ignored() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let (author, token) = register(&client, "ban_author").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let actor = register_remote(&db, "banned_voter").await;
    let base = self_base(&client, &author).await;

    // Put the actor's instance on the site's ban list. The actor needs an instance row for
    // the rule to be about *them*, which is how a fetched remote actor is stored.
    let domain = format!("banned-{}.example", unique("d"));
    let instance_id: i64 = sqlx::query_scalar(
        "INSERT INTO instance (domain, software, created_at) VALUES ($1, 'piefed', NOW()) RETURNING id",
    )
    .bind(&domain)
    .fetch_one(&db)
    .await
    .expect("create the instance row");
    sqlx::query("UPDATE \"user\" SET instance_id = $1 WHERE id = $2")
        .bind(instance_id)
        .bind(actor.user_id)
        .execute(&db)
        .await
        .expect("attach the actor to its instance");
    sqlx::query("INSERT INTO banned_instances (domain) VALUES ($1)")
        .bind(&domain)
        .execute(&db)
        .await
        .expect("ban the instance");

    let status = deliver(&client, &actor, upvote(&actor, &post_url(&base, post_id))).await;
    assert!(status.is_success(), "signed Like: {status}");

    let (score, votes): (i32, i64) = sqlx::query_as(
        "SELECT score, (SELECT COUNT(*) FROM post_vote WHERE post_id = $1) FROM post WHERE id = $1",
    )
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("read the post");
    assert_eq!(
        (score, votes),
        (0, 0),
        "a banned instance's upvote must not move the score"
    );
}
