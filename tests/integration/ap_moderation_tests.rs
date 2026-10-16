//! Inbound moderation activities (Tier 0): when a peer reports something or a remote
//! moderator locks a thread, does this instance's moderation see it?
//!
//! Two doors lead to moderation here, and this pass found both of them silent:
//!
//! * A **Flag** (a report) had no handler at all, so a report from a peer vanished —
//!   the moderators' queue never learned of it. Upstream resolves the reported object
//!   and calls `process_report` (`app/activitypub/routes.py:1320`), and the point of it
//!   is that the report lands in the queue as the same `report` row a local report
//!   creates (`util.py:3278`). This port's `report` table already carries
//!   `source_instance_id` for that reason.
//! * A **Lock** had no handler either, and the port's own lock endpoint updated only the
//!   reply it was aimed at, while upstream closes the reply *and its whole subtree*
//!   (`path @> ARRAY[parent_id]`, `routes.py:1363`).
//! * The **mod log** was written by nothing at all: the table, its API (`GET /api/modlog`),
//!   its insert helper and its `via_ap` column all existed, and `mod_log` on the live
//!   instance held 0 rows. The API answered "no moderation has happened" whatever happened.
//!
//! Each test drives the route a remote instance drives — a signed POST to `/inbox`, with a
//! keypair generated here and published through `ap_key` (see `ap_federation_tests.rs` for
//! the mechanism) — and then reads what the server *did*, through the moderators' own API
//! where one exists and the database where one does not.
//!
//! Run with:
//!   PIEFED_TEST_URL=http://localhost:8099 PORT=8099 \
//!     cargo test --package ferrisfeed-tests --test ap_moderation_tests
//!
//! | test | proves | does NOT prove |
//! |---|---|---|
//! | test_a_remote_flag_lands_in_the_moderators_queue | a Flag naming one of our posts creates the report row the local path creates, with the sender's instance recorded, and the queue API returns it | that a particular peer sends Flag this shape |
//! | test_a_remote_flag_on_a_reply_is_a_reply_report | the same for a reply, typed as a reply report | how a remote renders the reported comment |
//! | test_a_flag_with_only_content_still_carries_its_reason | the PeerTube shape (no `summary`) keeps its reason text | that PeerTube sends this and nothing else |
//! | test_a_second_open_flag_is_not_a_second_row | a repeat while the first is unresolved adds nothing; once resolved, a new report is accepted | anything about a different reporter |
//! | test_a_remote_lock_closes_the_whole_branch_and_is_logged | a moderator's Lock closes the reply AND its child, and records a `via_ap` modlog entry | that a remote's own UI shows it as locked |
//! | test_a_remote_lock_without_the_role_changes_nothing | a stranger's Lock closes nothing and records nothing | how the peer came to send it |
//! | test_the_local_lock_records_itself_too | the local endpoint writes the same modlog entry and the API serves it | any UI for it |
//! | test_a_remote_lock_on_a_post_closes_its_comments | a post Lock sets `comments_enabled` and logs `lock_post` | that the queue is closed for replies to replies |
//! | test_a_remote_undo_lock_reopens_the_whole_branch_and_is_logged | an `Undo{Lock}` reopens the reply AND its child, and logs `unlock_post_reply` with `via_ap` | that a peer's UI shows it reopened |
//! | test_a_remote_undo_lock_reopens_a_post | the same for a post's `comments_enabled` | anything about a lock this instance itself applied |
//! | test_a_stranger_cannot_unlock | a sender without the role reopens nothing and logs nothing | how the peer came to send it |
//! | test_an_undo_lock_for_an_unknown_target_is_ignored | an id this instance never had is accepted and changes nothing | interop with a peer that names it differently |

use serde_json::{json, Value};
use sqlx::PgPool;

// ---------------------------------------------------------------------------
// Environment
// ---------------------------------------------------------------------------

/// No default, deliberately: the binary's own default port belongs to another service
/// on the build host, and a run pointed there reports somebody else's 404s.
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
    base_url().replace("https://", "").replace("http://", "")
}

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database");
    PgPool::connect(&url).await.expect("connect to the test database")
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

/// The moderation queue (`GET /api/admin/reports`) is the *instance* admin's view
/// (`admin.rs:519` → `is_admin_or_staff`: `id == 1` or the `Admin` role, case-insensitively,
/// `post.rs:715`), not a community moderator's. A community's own moderators have no report
/// view in this port at all — named in the pass notes, not papered over here.
async fn make_admin(db: &PgPool, client: &reqwest::Client, username: &str) {
    let role_id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM role WHERE LOWER(name) = 'admin' LIMIT 1")
            .fetch_optional(db)
            .await
            .expect("look for the Admin role");
    let role_id = match role_id {
        Some(id) => id,
        None => sqlx::query_scalar("INSERT INTO role (name) VALUES ('Admin') RETURNING id")
            .fetch_one(db)
            .await
            .expect("create the Admin role"),
    };
    let user_id: i64 = sqlx::query_scalar(r#"SELECT id FROM "user" WHERE user_name = $1"#)
        .bind(username)
        .fetch_one(db)
        .await
        .expect("find the test user");
    sqlx::query("INSERT INTO user_role (user_id, role_id) VALUES ($1, $2)")
        .bind(user_id)
        .bind(role_id)
        .execute(db)
        .await
        .expect("grant the admin role");
    let _ = client;
}

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let name = unique("modc");
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"name": name, "title": "Moderation", "description": "inbound moderation"}))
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
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "title": unique("mod-thread"),
            "community_id": community_id,
            "body": "a thread to be reported on"
        }))
        .send()
        .await
        .expect("create post failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "create post ({status}): {body}");
    body["id"].as_i64().unwrap_or_else(|| panic!("no post id in {body}"))
}

async fn create_reply(
    client: &reqwest::Client,
    token: &str,
    post_id: i64,
    parent_id: Option<i64>,
) -> i64 {
    let mut payload = json!({"post_id": post_id, "body": unique("mod-reply")});
    if let Some(pid) = parent_id {
        payload["parent_id"] = json!(pid);
    }
    let resp = client
        .post(format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&payload)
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
/// signer through, its public key in `ap_key`, and an `instance` row so a report can
/// record where it came from.
struct Remote {
    url: String,
    user_id: i64,
    instance_id: i64,
    private_pem: String,
    key_id: String,
}

async fn register_remote(db: &PgPool, suffix: &str) -> Remote {
    let (private_pem, public_pem) = generate_keypair();
    let name = unique(suffix);
    // A URL that is NOT this instance's own domain: an activity arriving from out there is
    // the subject, and this instance's own domain would route replies to itself.
    let url = format!("{}/u/{}", base_url().replace("localhost", "127.0.0.1"), name).to_lowercase();
    let inbox = format!("http://127.0.0.1:9/u/{name}/inbox");
    // `instance` needs a domain and a posting_warning, and nothing else.
    let instance_id: i64 = sqlx::query_scalar(
        "INSERT INTO instance (domain, posting_warning) VALUES ($1, '') RETURNING id",
    )
    .bind(format!("{}.remote.example", name))
    .fetch_one(db)
    .await
    .expect("create the remote's instance row");
    let user_id: i64 = sqlx::query_scalar(
        r#"INSERT INTO "user" (user_name, ap_profile_id, public_key, ap_id, ap_inbox_url, instance_id)
           VALUES ($1, $2, $3, $2, $4, $5) RETURNING id"#,
    )
    .bind(&name)
    .bind(&url)
    .bind(&public_pem)
    .bind(&inbox)
    .bind(instance_id)
    .fetch_one(db)
    .await
    .expect("register the remote actor");
    // `private_key` is NOT NULL here and is deliberately empty: the key this row publishes
    // is not this server's to use.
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
        instance_id,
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

/// The base URL this instance names itself by, read from an actor document rather than
/// assembled here: the base comes from the server's own configuration
/// (`activitypub::base_url()` → `https://{domain}`) and not from the address the test dials.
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

/// A locally created post or reply has NO `ap_id`; the document is served under an id
/// computed from the row — `{base}/post/{id}` (`activitypub.rs:434`) and
/// `{base}/comment/{id}` (`:557`). A peer reads that id and names it back, so that is what
/// these tests send.
fn post_url(base: &str, id: i64) -> String {
    format!("{base}/post/{id}")
}

fn comment_url(base: &str, id: i64) -> String {
    format!("{base}/comment/{id}")
}

/// The moderators' queue, read the way a moderator reads it.
async fn queue(client: &reqwest::Client, token: &str) -> Value {
    let resp = client
        .get(format!("{}/api/admin/reports", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("fetch the report queue");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "report queue ({status}): {body}");
    body
}

fn queue_contains(body: &Value, report_id: i64) -> bool {
    let rows = body
        .as_array()
        .cloned()
        .or_else(|| body["reports"].as_array().cloned())
        .unwrap_or_default();
    rows.iter().any(|r| r["id"].as_i64() == Some(report_id))
}

// ---------------------------------------------------------------------------
// Flag: a report from a peer must reach the moderators
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_a_remote_flag_lands_in_the_moderators_queue() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "modowner").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let base = self_base(&client, &username).await;
    let remote = register_remote(&db, "flagger").await;

    let status = deliver(
        &client,
        &remote,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/flag/1", remote.url),
            "type": "Flag",
            "actor": remote.url,
            "object": post_url(&base, post_id),
            // Both fields present, deliberately: upstream prefers `summary` and only falls
            // back to `content` (`util.py:3279-3286`). With only one of them in the payload
            // the precedence is unobservable, and a mutation gate said so — this test killed
            // nothing until the other field was here.
            "summary": "this post is spam",
            "content": "and this is the fallback nobody should read",
            "to": [format!("{base}/c/{}", "mods")]
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the Flag: {status}");

    let row: Option<(i64, i32, Option<i64>, String, Option<i64>)> = sqlx::query_as(
        "SELECT id, type, suspect_post_id, reasons, source_instance_id FROM report \
         WHERE reporter_id = $1 AND suspect_post_id = $2 ORDER BY id DESC LIMIT 1",
    )
    .bind(remote.user_id)
    .bind(post_id)
    .fetch_optional(&db)
    .await
    .expect("read the report row");
    let (report_id, report_type, suspect, reasons, source) =
        row.unwrap_or_else(|| panic!("a remote Flag created no report for post {post_id}"));
    assert_eq!(report_type, 1, "a post report is type 1");
    assert_eq!(suspect, Some(post_id));
    assert_eq!(reasons, "this post is spam", "the reason is upstream's `summary`");
    assert_eq!(
        source,
        Some(remote.instance_id),
        "the report must record where it came from"
    );

    // The counter the community's badge reads, exactly as the local report path bumps it.
    let counter: i32 = sqlx::query_scalar("SELECT COALESCE(reports, 0) FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(counter >= 1, "the post's report counter did not move");

    // And the view a moderator actually looks at. It is the instance admin's queue.
    make_admin(&db, &client, &username).await;
    let body = queue(&client, &token).await;
    assert!(
        queue_contains(&body, report_id),
        "the report exists but the moderators' queue does not list it: {body}"
    );
}

#[tokio::test]
async fn test_a_remote_flag_on_a_reply_is_a_reply_report() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "modowner2").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let reply_id = create_reply(&client, &token, post_id, None).await;
    let base = self_base(&client, &username).await;
    let remote = register_remote(&db, "flagger2").await;

    let status = deliver(
        &client,
        &remote,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/flag/2", remote.url),
            "type": "Flag",
            "actor": remote.url,
            "object": comment_url(&base, reply_id),
            "summary": "abuse"
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the Flag: {status}");

    let row: Option<(i32, Option<i64>)> = sqlx::query_as(
        "SELECT type, suspect_post_reply_id FROM report WHERE reporter_id = $1 AND reasons = 'abuse' \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(remote.user_id)
    .fetch_optional(&db)
    .await
    .expect("read the report row");
    let (report_type, suspect) = row.expect("a remote Flag on a reply created no report");
    assert_eq!(report_type, 2, "a reply report is type 2");
    assert_eq!(suspect, Some(reply_id));
}

#[tokio::test]
async fn test_a_flag_with_only_content_still_carries_its_reason() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "modowner3").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let base = self_base(&client, &username).await;
    let remote = register_remote(&db, "peertube").await;

    // PeerTube sends no `summary`; upstream falls back to `content` (`util.py:3282`).
    let status = deliver(
        &client,
        &remote,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/flag/3", remote.url),
            "type": "Flag",
            "actor": remote.url,
            "object": post_url(&base, post_id),
            "content": "wrong language"
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the Flag: {status}");

    let reasons: Option<String> = sqlx::query_scalar(
        "SELECT reasons FROM report WHERE reporter_id = $1 AND suspect_post_id = $2",
    )
    .bind(remote.user_id)
    .bind(post_id)
    .fetch_optional(&db)
    .await
    .unwrap();
    assert_eq!(reasons.as_deref(), Some("wrong language"));
}

#[tokio::test]
async fn test_a_second_open_flag_is_not_a_second_row() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "modowner4").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let base = self_base(&client, &username).await;
    let remote = register_remote(&db, "repeatflagger").await;

    for n in 0..3 {
        let status = deliver(
            &client,
            &remote,
            json!({
                "@context": "https://www.w3.org/ns/activitystreams",
                "id": format!("{}/activities/flag/{}", remote.url, 10 + n),
                "type": "Flag",
                "actor": remote.url,
                "object": post_url(&base, post_id),
                "summary": "spam"
            }),
        )
        .await;
        assert!(status.is_success(), "the inbox refused Flag #{n}: {status}");
    }

    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM report WHERE reporter_id = $1 AND suspect_post_id = $2 AND status = 0",
    )
    .bind(remote.user_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(open, 1, "three identical open reports must leave one row");

    // Once the first is resolved, the same reporter may report it again.
    sqlx::query("UPDATE report SET status = 1 WHERE reporter_id = $1 AND suspect_post_id = $2")
        .bind(remote.user_id)
        .bind(post_id)
        .execute(&db)
        .await
        .unwrap();
    let status = deliver(
        &client,
        &remote,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/flag/99", remote.url),
            "type": "Flag",
            "actor": remote.url,
            "object": post_url(&base, post_id),
            "summary": "still spam"
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the follow-up Flag: {status}");
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM report WHERE reporter_id = $1 AND suspect_post_id = $2",
    )
    .bind(remote.user_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(total, 2, "a report after the first was resolved must be accepted");
}

// ---------------------------------------------------------------------------
// Lock: a remote moderator's action, and the trace it must leave
// ---------------------------------------------------------------------------

async fn grant_mod(db: &PgPool, user_id: i64, community_id: i64) {
    // `role >= 2` is what `community::is_community_mod` reads (`community.rs:1612`).
    sqlx::query("INSERT INTO community_member (user_id, community_id, role) VALUES ($1, $2, 2)")
        .bind(user_id)
        .bind(community_id)
        .execute(db)
        .await
        .expect("grant the moderator role");
}

async fn replies_enabled(db: &PgPool, comment_id: i64) -> bool {
    sqlx::query_scalar("SELECT replies_enabled FROM post_reply WHERE id = $1")
        .bind(comment_id)
        .fetch_one(db)
        .await
        .expect("read replies_enabled")
}

/// The inbox's own log for one activity, by its exact id.
///
/// `handle_undo` writes exactly one row per activity. A nested handler logging its own outcome
/// produced two rows for the same id — `ignored` and then `processed` — which this reads for.
/// The id must be unique per run: the log outlives a run, and a fixed id made this count every
/// earlier run's rows as well.
async fn activity_log_rows(db: &PgPool, ap_id: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT activity_type, status FROM activity_pub_log WHERE ap_id = $1 ORDER BY id",
    )
    .bind(ap_id)
    .fetch_all(db)
    .await
    .expect("read the activity log")
}

async fn modlog_rows(db: &PgPool, comment_id: i64) -> Vec<(String, bool, Option<i64>)> {
    sqlx::query_as(
        "SELECT action, via_ap, user_id FROM mod_log WHERE post_reply_id = $1 ORDER BY id",
    )
    .bind(comment_id)
    .fetch_all(db)
    .await
    .expect("read the mod log")
}

#[tokio::test]
async fn test_a_remote_lock_closes_the_whole_branch_and_is_logged() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "lockowner").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let parent = create_reply(&client, &token, post_id, None).await;
    let child = create_reply(&client, &token, post_id, Some(parent)).await;
    let base = self_base(&client, &username).await;
    let remote = register_remote(&db, "remotemod").await;
    grant_mod(&db, remote.user_id, community_id).await;

    assert!(replies_enabled(&db, child).await, "fixture: the child starts open");

    let status = deliver(
        &client,
        &remote,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/lock/1", remote.url),
            "type": "Lock",
            "actor": remote.url,
            "object": comment_url(&base, parent),
            "summary": "derailing"
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the Lock: {status}");

    assert!(
        !replies_enabled(&db, parent).await,
        "the locked reply still accepts replies"
    );
    assert!(
        !replies_enabled(&db, child).await,
        "the child of a locked reply still accepts replies — the subtree is the rule"
    );

    let rows = modlog_rows(&db, parent).await;
    let entry = rows
        .iter()
        .find(|(action, _, _)| action == "lock_post_reply")
        .unwrap_or_else(|| panic!("no lock_post_reply entry in the mod log: {rows:?}"));
    assert!(entry.1, "an inbound lock must be marked `via_ap`");
    assert_eq!(entry.2, Some(remote.user_id), "the log names who did it");
}

#[tokio::test]
async fn test_a_remote_lock_without_the_role_changes_nothing() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "lockowner2").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let reply_id = create_reply(&client, &token, post_id, None).await;
    let base = self_base(&client, &username).await;
    // A stranger: no membership row anywhere, so no moderator rights over this community.
    let stranger = register_remote(&db, "stranger").await;

    let status = deliver(
        &client,
        &stranger,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/lock/2", stranger.url),
            "type": "Lock",
            "actor": stranger.url,
            "object": comment_url(&base, reply_id),
            "summary": "because I say so"
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the activity: {status}");

    assert!(
        replies_enabled(&db, reply_id).await,
        "a stranger locked a comment on this instance"
    );
    assert!(
        modlog_rows(&db, reply_id).await.is_empty(),
        "a refused lock left a moderator-visible log entry"
    );
}

#[tokio::test]
async fn test_the_local_lock_records_itself_too() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "locallock").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let reply_id = create_reply(&client, &token, post_id, None).await;
    let child = create_reply(&client, &token, post_id, Some(reply_id)).await;

    // The community's owner is its moderator; the lock endpoint is the local door.
    let resp = client
        .post(format!("{}/api/comments/{}/lock/lock", base_url(), reply_id))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("the local lock request");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        status.is_success(),
        "the local lock failed ({status}): {body} — the route is main.rs:142, \
         `POST /api/comments/{{id}}/lock/{{mode}}`"
    );

    assert!(!replies_enabled(&db, reply_id).await);
    assert!(
        !replies_enabled(&db, child).await,
        "the local door must close the branch too, not just the comment it was aimed at"
    );

    let rows = modlog_rows(&db, reply_id).await;
    let entry = rows
        .iter()
        .find(|(action, _, _)| action == "lock_post_reply")
        .unwrap_or_else(|| panic!("the local lock wrote no mod log entry: {rows:?}"));
    assert!(!entry.1, "a lock made here is not `via_ap`");

    // And the moderators' log serves it: the reader that had nothing to read.
    let resp = client
        .get(format!("{}/api/modlog", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("fetch the mod log");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "the mod log ({status}): {body}");
    let text = body.to_string();
    assert!(
        text.contains("lock_post_reply"),
        "the mod log API does not serve the entry that was just written: {body}"
    );
    let _ = username;
}

#[tokio::test]
async fn test_a_remote_lock_on_a_post_closes_its_comments() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "lockpost").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let base = self_base(&client, &username).await;
    let remote = register_remote(&db, "remotemod2").await;
    grant_mod(&db, remote.user_id, community_id).await;

    let status = deliver(
        &client,
        &remote,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/lock/3", remote.url),
            "type": "Lock",
            "actor": remote.url,
            "object": post_url(&base, post_id),
            "summary": "cool it"
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the Lock: {status}");

    let enabled: bool = sqlx::query_scalar("SELECT comments_enabled FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!enabled, "a remote moderator's post Lock did not close the comments");

    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM mod_log WHERE post_id = $1 ORDER BY id")
            .bind(post_id)
            .fetch_all(&db)
            .await
            .unwrap();
    assert!(
        actions.iter().any(|a| a == "lock_post"),
        "the post lock was not recorded: {actions:?}"
    );
}

// ---------------------------------------------------------------------------
// The local door into the same queue
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_a_local_report_reaches_the_queue() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "localreporter").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;

    // The local report endpoint — the other writer into `report`. It left `type` NULL, and
    // because the column is nullable that was silent, while the queue's row struct wanted a
    // non-null `i32`: so the moderators' list answered 500 to the only account allowed to
    // open it. A local report was as invisible as a remote one.
    let resp = client
        .post(format!("{}/api/alpha/post/report", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "reason": "off topic"}))
        .send()
        .await
        .expect("the local report request");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        status.is_success(),
        "the local report failed ({status}): {body} — route: main.rs:1355 `/post/report`, \
         nested at `/api/alpha` (main.rs:377)"
    );

    let typed: Option<i32> =
        sqlx::query_scalar("SELECT type FROM report WHERE suspect_post_id = $1 ORDER BY id DESC LIMIT 1")
            .bind(post_id)
            .fetch_optional(&db)
            .await
            .expect("read the report row");
    assert_eq!(typed, Some(1), "a locally reported post is a post report");

    make_admin(&db, &client, &username).await;
    let body = queue(&client, &token).await;
    let rows = body["reports"].as_array().cloned().unwrap_or_default();
    assert!(
        rows.iter().any(|r| r["suspect_post_id"].as_i64() == Some(post_id)),
        "the queue does not list a report made here: {body}"
    );
}


// ---------------------------------------------------------------------------
// Unlock: the same rule with the sign flipped, arriving as `Undo{Lock}`
//
// ActivityPub has no `Unlock` activity. A peer reopens what it closed by sending the outer
// `Undo` wrapping the original `Lock` (upstream: `app/activitypub/routes.py:1736`). Until this
// was handled, that activity was dropped: the state the network agreed on and the state this
// instance served could not be made to agree again, so a post closed by a peer's moderator
// stayed closed here for good.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_a_remote_undo_lock_reopens_the_whole_branch_and_is_logged() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "unlockowner").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let parent = create_reply(&client, &token, post_id, None).await;
    let child = create_reply(&client, &token, post_id, Some(parent)).await;
    let base = self_base(&client, &username).await;
    let remote = register_remote(&db, "remoteunlocker").await;
    let undos = unique("undo-lock");
    grant_mod(&db, remote.user_id, community_id).await;

    // Close it first, through the wire, so the reopen is of something a peer really locked.
    let status = deliver(
        &client,
        &remote,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/{undos}-lock", remote.url),
            "type": "Lock",
            "actor": remote.url,
            "object": comment_url(&base, parent),
            "summary": "cool it"
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the Lock: {status}");
    assert!(!replies_enabled(&db, child).await, "fixture: the branch is closed");

    let status = deliver(
        &client,
        &remote,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/{undos}", remote.url),
            "type": "Undo",
            "actor": remote.url,
            "object": {
                "id": format!("{}/activities/{undos}-lock", remote.url),
                "type": "Lock",
                "actor": remote.url,
                "object": comment_url(&base, parent),
                "summary": "cool it"
            },
            "summary": "ok now"
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the Undo(Lock): {status}");

    assert!(
        replies_enabled(&db, parent).await,
        "the reply is still closed after the remote moderator reopened it"
    );
    assert!(
        replies_enabled(&db, child).await,
        "the child of a reopened reply is still closed — the subtree is the rule in both directions"
    );

    let rows = modlog_rows(&db, parent).await;
    let entry = rows
        .iter()
        .find(|(action, _, _)| action == "unlock_post_reply")
        .unwrap_or_else(|| panic!("no unlock_post_reply entry in the mod log: {rows:?}"));
    assert!(entry.1, "an inbound unlock must be marked `via_ap`");
    assert_eq!(entry.2, Some(remote.user_id), "the log names who did it");

    // One row for the activity, carrying the status the branch produced.
    let logged = activity_log_rows(&db, &format!("{}/activities/{undos}", remote.url)).await;
    assert_eq!(
        logged,
        vec![("Undo".to_string(), "processed".to_string())],
        "an accepted unlock must leave exactly one `processed` row"
    );
}

#[tokio::test]
async fn test_a_remote_undo_lock_reopens_a_post() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "unlockpost").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let base = self_base(&client, &username).await;
    let remote = register_remote(&db, "remoteunlocker2").await;
    grant_mod(&db, remote.user_id, community_id).await;

    // The Lock this peer sends, and then the Undo that wraps that same Lock.
    let lock = json!({
        "id": format!("{}/activities/lock/unlock-2", remote.url),
        "type": "Lock",
        "actor": remote.url,
        "object": post_url(&base, post_id),
        "summary": "cool it"
    });
    let payloads = [
        ("Lock", json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/lock/unlock-2", remote.url),
            "type": "Lock",
            "actor": remote.url,
            "object": post_url(&base, post_id),
            "summary": "cool it"
        })),
        ("Undo", json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/undo-lock/unlock-2", remote.url),
            "type": "Undo",
            "actor": remote.url,
            "object": lock,
            "summary": "ok now"
        })),
    ];

    for (kind, payload) in payloads {
        let status = deliver(&client, &remote, payload).await;
        assert!(status.is_success(), "the inbox refused {kind}: {status}");
        let enabled: bool = sqlx::query_scalar("SELECT comments_enabled FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_one(&db)
            .await
            .unwrap();
        let expected = kind == "Undo";
        assert_eq!(
            enabled, expected,
            "after {kind}: comments_enabled should be {expected}"
        );
    }

    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM mod_log WHERE post_id = $1 ORDER BY id")
            .bind(post_id)
            .fetch_all(&db)
            .await
            .unwrap();
    assert!(
        actions.iter().any(|a| a == "lock_post") && actions.iter().any(|a| a == "unlock_post"),
        "both directions must reach the moderators' log: {actions:?}"
    );
}

#[tokio::test]
async fn test_a_stranger_cannot_unlock() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "unlockguard").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let parent = create_reply(&client, &token, post_id, None).await;
    let base = self_base(&client, &username).await;
    let moderator = register_remote(&db, "remoteunlocker3").await;
    grant_mod(&db, moderator.user_id, community_id).await;
    let stranger = register_remote(&db, "remotestranger").await;
    let refused = unique("undo-refused");

    deliver(
        &client,
        &moderator,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/lock/unlock-3", moderator.url),
            "type": "Lock",
            "actor": moderator.url,
            "object": comment_url(&base, parent),
            "summary": "cool it"
        }),
    )
    .await;

    let status = deliver(
        &client,
        &stranger,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/{refused}", stranger.url),
            "type": "Undo",
            "actor": stranger.url,
            "object": {
                "id": format!("{}/activities/{refused}-lock", moderator.url),
                "type": "Lock",
                "actor": moderator.url,
                "object": comment_url(&base, parent)
            }
        }),
    )
    .await;
    assert!(status.is_success(), "the inbox refused the activity: {status}");

    assert!(
        !replies_enabled(&db, parent).await,
        "a stranger reopened a reply they do not moderate"
    );
    let rows = modlog_rows(&db, parent).await;
    assert!(
        !rows.iter().any(|(action, _, _)| action == "unlock_post_reply"),
        "a refused unlock was recorded as if it had happened: {rows:?}"
    );
    let logged = activity_log_rows(&db, &format!("{}/activities/{refused}", stranger.url)).await;
    assert_eq!(
        logged,
        vec![("Undo".to_string(), "ignored".to_string())],
        "a refused unlock must leave exactly one `ignored` row, not one of each"
    );
}

#[tokio::test]
async fn test_an_undo_lock_for_an_unknown_target_is_ignored() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "unlockghost").await;
    let community_id = create_community(&client, &token).await;
    let _ = create_post(&client, &token, community_id).await;
    let base = self_base(&client, &username).await;
    let remote = register_remote(&db, "remoteunlocker4").await;
    grant_mod(&db, remote.user_id, community_id).await;

    let status = deliver(
        &client,
        &remote,
        json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": format!("{}/activities/undo-lock/ghost", remote.url),
            "type": "Undo",
            "actor": remote.url,
            "object": {
                "id": format!("{}/activities/lock/ghost", remote.url),
                "type": "Lock",
                "actor": remote.url,
                "object": comment_url(&base, 99999999)
            }
        }),
    )
    .await;
    assert!(
        status.is_success(),
        "an unlock naming an id this instance never had must not be an error: {status}"
    );
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT action FROM mod_log WHERE post_reply_id = 99999999")
            .fetch_all(&db)
            .await
            .unwrap();
    assert!(rows.is_empty(), "a ghost unlock wrote a log entry: {rows:?}");
}
