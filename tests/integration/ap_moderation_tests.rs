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
//! | test_a_peer_moves_their_own_post_between_communities | upstream's `Move` moves the post AND records a `via_ap` `move_post` row | that a particular peer sends `Move` this shape |
//! | test_a_moderator_of_the_origin_moves_a_post | upstream's second branch: a moderator of the ORIGIN may move it, with no standing in the target | how the peer came to moderate the origin |
//! | test_a_moderator_of_an_unrelated_community_cannot_move_a_post | the deliberate narrowing: naming a community the post is not in is refused | that upstream also refuses it (it does not — this port is stricter on purpose) |
//! | test_a_stranger_cannot_move_a_post | a sender with no relation changes nothing and logs nothing | how the peer came to send it |
//! | test_a_move_out_of_a_local_community_is_re_announced | upstream's re-announce: the move is delivered to the origin community's remote members | the behaviour when the origin is a community we mirror from a peer |
//! | test_a_remote_moderator_bans_a_user_from_their_community | a peer moderator's `Block` creates the same `community_ban` row the local route creates, records the peer as its initiator, takes the membership away, stops the target commenting, and lands in the mod log as `via_ap` | that a particular peer sends `Block` this shape, and anything about `removeData` |
//! | test_a_stranger_cannot_ban_anyone | a sender without the role changes nothing and records nothing | how the peer came to send it |
//! | test_a_remote_block_does_not_replace_a_moderators_ban | a ban already in force stands, and its initiator and reason are untouched — the port's answer to upstream's own TODO | that upstream behaves the same (it guards on a different field) |
//! | test_a_remote_undo_lifts_only_its_own_ban | an `Undo` from another moderator of the same community is refused; from the one who imposed it, the ban goes and `unban_user` is logged | that a peer's UI shows it reopened |
//! | test_a_block_for_a_user_we_do_not_have_is_ignored | an actor this instance has never met is not created, nothing is banned, and the activity log says ignored | interop with a peer that names the actor another way |
//! | test_a_mastodon_block_without_a_target_is_a_personal_block | the no-`target` shape records a `user_block` row — the table the local block route writes and the block list reads | that Mastodon is the only sender of this shape |
//! | test_a_site_block_is_recorded_against_the_signing_instance | a site ban lands in `instance_ban` for *(user, the signer's instance)*, leaves this instance's own ban flag alone, and ignores a user of a third instance | that anything enforces `instance_ban` here yet |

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
/// `post.rs:715`). A community's own moderators have their own now — `GET
/// /api/communities/{id}/reports` (`community.rs::community_reports`, upstream's reports tab
/// on the moderation page, `app/community/routes.py:1826`) — and the tests at the foot of this
/// file are the ones that hold it and the notifications around it.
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

// ---------------------------------------------------------------------------
// Move — a peer moving a post between communities (upstream `routes.py:1547`)
// ---------------------------------------------------------------------------

/// Move the post's authorship to a remote actor, so a test can drive a `Move` as the post's
/// own author. Upstream's first permission branch is exactly that comparison.
async fn make_post_author(db: &PgPool, post_id: i64, user_id: i64) {
    sqlx::query("UPDATE post SET user_id = $1 WHERE id = $2")
        .bind(user_id)
        .bind(post_id)
        .execute(db)
        .await
        .expect("reassign the post's author");
}

async fn community_of(db: &PgPool, post_id: i64) -> i64 {
    sqlx::query_scalar("SELECT community_id FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(db)
        .await
        .expect("read the post's community")
}

/// Send a `Move` naming two communities this instance publishes, and say what the server did.
async fn send_move(
    client: &reqwest::Client,
    actor: &Remote,
    base: &str,
    activity_id: &str,
    post_id: i64,
    origin: &str,
    target: &str,
) -> reqwest::StatusCode {
    deliver(
        client,
        actor,
        json!({
            "id": activity_id,
            "type": "Move",
            "actor": actor.url,
            "object": post_url(base, post_id),
            "origin": origin,
            "target": target,
        }),
    )
    .await
}

#[tokio::test]
async fn test_a_peer_moves_their_own_post_between_communities() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "moveauthor").await;
    let source_id = create_community(&client, &owner_token).await;
    let target_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, source_id).await;
    let base = self_base(&client, &owner).await;
    let source_name = community_name_of(&db, source_id).await;
    let target_name = community_name_of(&db, target_id).await;

    // The author needs no standing here — upstream's first branch is the author's own row.
    let author = register_remote(&db, "movetheauthor").await;
    make_post_author(&db, post_id, author.user_id).await;

    let activity_id = format!("{}/activities/move/{}", author.url, unique("mv"));
    let status = send_move(
        &client,
        &author,
        &base,
        &activity_id,
        post_id,
        &format!("{base}/c/{source_name}"),
        &format!("{base}/c/{target_name}"),
    )
    .await;
    assert!(status.is_success(), "Move delivered: {status}");

    assert_eq!(
        community_of(&db, post_id).await,
        target_id,
        "the post is in the target community"
    );
    let log = modlog_actions(&db, target_id).await;
    assert!(
        log.iter().any(|(action, via_ap)| action == "move_post" && *via_ap),
        "the move is in the mod log, marked as arriving over ActivityPub: {log:?}"
    );
}

#[tokio::test]
async fn test_a_moderator_of_the_origin_moves_a_post() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "movemodowner").await;
    let source_id = create_community(&client, &owner_token).await;
    let target_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, source_id).await;
    let base = self_base(&client, &owner).await;
    let source_name = community_name_of(&db, source_id).await;
    let target_name = community_name_of(&db, target_id).await;

    // A moderator of the ORIGIN only. Upstream requires nothing of the target, and neither does
    // this port — the mover is not a member of the target at all.
    let mover = register_remote(&db, "moveoriginmod").await;
    make_remote_mod(&db, mover.user_id, source_id).await;
    assert_eq!(role_of(&db, mover.user_id, target_id).await, None);

    let status = send_move(
        &client,
        &mover,
        &base,
        &format!("{}/activities/move/{}", mover.url, unique("mv")),
        post_id,
        &format!("{base}/c/{source_name}"),
        &format!("{base}/c/{target_name}"),
    )
    .await;
    assert!(status.is_success(), "Move delivered: {status}");
    assert_eq!(
        community_of(&db, post_id).await,
        target_id,
        "a moderator of the origin moved it, with no standing in the target"
    );
}

#[tokio::test]
async fn test_a_moderator_of_an_unrelated_community_cannot_move_a_post() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "moveunrelowner").await;
    let source_id = create_community(&client, &owner_token).await;
    let target_id = create_community(&client, &owner_token).await;
    let elsewhere_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, source_id).await;
    let base = self_base(&client, &owner).await;
    let source_name = community_name_of(&db, source_id).await;
    let target_name = community_name_of(&db, target_id).await;
    let elsewhere_name = community_name_of(&db, elsewhere_id).await;

    // A moderator — of a community the post is not in. Upstream would accept this, because it
    // asks only whether the mover moderates the community NAMED as the origin; this port
    // requires the named origin to be the community the post is actually in, so a peer cannot
    // nominate a community they moderate and pull somebody else's post out of its home.
    let mover = register_remote(&db, "moveunrelatedmod").await;
    make_remote_mod(&db, mover.user_id, elsewhere_id).await;

    let status = send_move(
        &client,
        &mover,
        &base,
        &format!("{}/activities/move/{}", mover.url, unique("mv")),
        post_id,
        &format!("{base}/c/{elsewhere_name}"),
        &format!("{base}/c/{target_name}"),
    )
    .await;
    assert!(status.is_success(), "Move accepted for processing: {status}");
    assert_eq!(
        community_of(&db, post_id).await,
        source_id,
        "the post did not move: the named origin is not its community"
    );
    assert!(
        !modlog_actions(&db, target_id)
            .await
            .iter()
            .any(|(action, _)| action == "move_post"),
        "and nothing was logged against the target"
    );
}

#[tokio::test]
async fn test_a_stranger_cannot_move_a_post() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "movestrangerowner").await;
    let source_id = create_community(&client, &owner_token).await;
    let target_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, source_id).await;
    let base = self_base(&client, &owner).await;
    let source_name = community_name_of(&db, source_id).await;
    let target_name = community_name_of(&db, target_id).await;

    // Positive control in the same test: the AUTHOR may move it. Then the stranger may not.
    let author = register_remote(&db, "movestrangerauthor").await;
    let stranger = register_remote(&db, "movestranger").await;
    make_post_author(&db, post_id, author.user_id).await;

    let stranger_status = send_move(
        &client,
        &stranger,
        &base,
        &format!("{}/activities/move/{}", stranger.url, unique("mv")),
        post_id,
        &format!("{base}/c/{source_name}"),
        &format!("{base}/c/{target_name}"),
    )
    .await;
    assert!(
        stranger_status.is_success(),
        "a refused Move is still accepted for processing: {stranger_status}"
    );
    assert_eq!(
        community_of(&db, post_id).await,
        source_id,
        "the stranger moved nothing"
    );

    let author_status = send_move(
        &client,
        &author,
        &base,
        &format!("{}/activities/move/{}", author.url, unique("mv")),
        post_id,
        &format!("{base}/c/{source_name}"),
        &format!("{base}/c/{target_name}"),
    )
    .await;
    assert!(author_status.is_success(), "author's Move: {author_status}");
    assert_eq!(
        community_of(&db, post_id).await,
        target_id,
        "the author's identical Move did work, so the refusal above was the rule and not a broken fixture"
    );
}

#[tokio::test]
async fn test_a_move_out_of_a_local_community_is_re_announced() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "moveannounceowner").await;
    let source_id = create_community(&client, &owner_token).await;
    let target_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, source_id).await;
    let base = self_base(&client, &owner).await;
    let source_name = community_name_of(&db, source_id).await;
    let target_name = community_name_of(&db, target_id).await;

    // Upstream re-announces when the ORIGIN community is local: the move is news to its
    // followers. `enqueue_to_community_followers` delivers to the community's remote members,
    // so the fixture is one remote member of the source community.
    let author = register_remote(&db, "moveannounceauthor").await;
    let follower = register_remote(&db, "moveannouncefollower").await;
    make_post_author(&db, post_id, author.user_id).await;
    sqlx::query(
        "INSERT INTO community_member (user_id, community_id, role, joined) VALUES ($1, $2, 1, NOW()) \
         ON CONFLICT (user_id, community_id) DO NOTHING",
    )
    .bind(follower.user_id)
    .bind(source_id)
    .execute(&db)
    .await
    .expect("add a remote member to the origin community");

    // `register_remote` writes `ap_profile_id` but not `ap_public_url`, and the follower query
    // filters on `ap_public_url IS NOT NULL` — so a remote member without it is a member the
    // delivery path cannot see, and the first version of this test proved nothing.
    sqlx::query("UPDATE \"user\" SET ap_public_url = ap_profile_id WHERE id = $1")
        .bind(follower.user_id)
        .execute(&db)
        .await
        .expect("publish the follower's profile URL");

    // The preconditions the delivery path itself applies, asserted here: a fixture the code
    // cannot see must report itself, rather than making the re-announce look broken.
    let visible: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM community_member cm JOIN \"user\" u ON u.id = cm.user_id \
         WHERE cm.community_id = $1 AND u.ap_public_url IS NOT NULL",
    )
    .bind(source_id)
    .fetch_one(&db)
    .await
    .expect("count the community's visible remote members");
    assert!(visible >= 1, "the follower is visible to the delivery query");
    let origin_ap_id: Option<String> =
        sqlx::query_scalar("SELECT ap_id FROM community WHERE id = $1")
            .bind(source_id)
            .fetch_one(&db)
            .await
            .expect("read the origin community's ap_id");
    assert!(
        origin_ap_id.is_none(),
        "the origin community is local, so upstream re-announces: ap_id is {origin_ap_id:?}"
    );

    let activity_id = format!("{}/activities/move/{}", author.url, unique("mv"));
    let status = send_move(
        &client,
        &author,
        &base,
        &activity_id,
        post_id,
        &format!("{base}/c/{source_name}"),
        &format!("{base}/c/{target_name}"),
    )
    .await;
    assert!(status.is_success(), "Move delivered: {status}");
    assert_eq!(community_of(&db, post_id).await, target_id, "it moved");

    let queued: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM send_queue WHERE payload->'body'->>'id' = $1")
            .bind(&activity_id)
            .fetch_one(&db)
            .await
            .expect("count the queued deliveries");
    assert!(
        queued >= 1,
        "the move was re-announced to the origin community's remote members ({queued} queued)"
    );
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

// ---------------------------------------------------------------------------
// A report has to reach the people who can act on it
// ---------------------------------------------------------------------------
//
// Before this, a report of a post or a comment was written and told nobody, and the only
// surface that could read one belonged to the *instance* admin: a community's own moderators
// could neither be told nor look. Upstream routes a report (`process_report`,
// `app/activitypub/util.py:3278`): a post or a comment report notifies the reported
// community's moderators (`:3366-3374`), the site's admins as well when that community is
// local and un-moderated, and a report about a *user* (`:3288`) goes to the admins alone.

async fn user_id_of(db: &PgPool, username: &str) -> i64 {
    sqlx::query_scalar(r#"SELECT id FROM "user" WHERE user_name = $1"#)
        .bind(username)
        .fetch_one(db)
        .await
        .expect("find the user")
}

/// Add `username` as a moderator of `community_id`, through the API, as the owner does.
async fn add_moderator(
    client: &reqwest::Client,
    owner_token: &str,
    community_id: i64,
    user_id: i64,
) {
    let resp = client
        .post(format!(
            "{}/api/communities/{}/moderators/add/{}",
            base_url(),
            community_id,
            user_id
        ))
        .header("Authorization", format!("Bearer {owner_token}"))
        .send()
        .await
        .expect("add the moderator");
    assert!(
        resp.status().is_success(),
        "add moderator: {}",
        resp.status()
    );
}

/// How many report notifications this user has, optionally narrowed to one subtype.
async fn report_notifications(db: &PgPool, user_id: i64, subtype: Option<&str>) -> i64 {
    match subtype {
        Some(subtype) => sqlx::query_scalar(
            "SELECT COUNT(*) FROM notification WHERE user_id = $1 AND notif_type = 20 AND subtype = $2",
        )
        .bind(user_id)
        .bind(subtype)
        .fetch_one(db)
        .await
        .expect("count report notifications"),
        None => sqlx::query_scalar(
            "SELECT COUNT(*) FROM notification WHERE user_id = $1 AND notif_type = 20",
        )
        .bind(user_id)
        .fetch_one(db)
        .await
        .expect("count report notifications"),
    }
}

/// The newest report notification's url for this user — where the notification sends them.
async fn newest_report_url(db: &PgPool, user_id: i64) -> Option<String> {
    sqlx::query_scalar(
        "SELECT url FROM notification WHERE user_id = $1 AND notif_type = 20 \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(db)
    .await
    .expect("read the notification url")
}

async fn report_post_locally(client: &reqwest::Client, token: &str, post_id: i64) -> Value {
    let resp = client
        // The alpha router's report endpoint (main.rs:1355 `/post/report`, nested at
        // `/api/alpha`), the same one the older test above uses.
        .post(format!("{}/api/alpha/post/report", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "reason": "reported by a test"}))
        .send()
        .await
        .expect("report the post");
    assert!(
        resp.status().is_success(),
        "report post: {}",
        resp.status()
    );
    resp.json().await.unwrap_or(Value::Null)
}

#[tokio::test]
async fn test_a_local_post_report_notifies_every_moderator_and_nobody_else() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (_owner, owner_token) = register(&client, "repreowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, community_id).await;

    // A second moderator, and an onlooker in neither role.
    let (mod_name, _mod_token) = register(&client, "repremod").await;
    let mod_id = user_id_of(&db, &mod_name).await;
    add_moderator(&client, &owner_token, community_id, mod_id).await;
    let (bystander, bystander_token) = register(&client, "repreby").await;
    let bystander_id = user_id_of(&db, &bystander).await;

    report_post_locally(&client, &bystander_token, post_id).await;

    for who in [mod_id, user_id_of(&db, &_owner).await] {
        assert_eq!(
            report_notifications(&db, who, Some("post_reported")).await,
            1,
            "user {who} should have been told the post was reported"
        );
    }
    assert_eq!(
        newest_report_url(&db, mod_id).await.as_deref(),
        Some(format!("{}/post/{post_id}", self_base(&client, &_owner).await).as_str()),
        "the moderator is sent to the reported post itself"
    );
    assert_eq!(
        report_notifications(&db, bystander_id, None).await,
        0,
        "someone who is neither a moderator nor an admin is told nothing"
    );
    let title: Option<String> = sqlx::query_scalar(
        "SELECT title FROM notification WHERE user_id = $1 AND subtype = 'post_reported'",
    )
    .bind(mod_id)
    .fetch_optional(&db)
    .await
    .expect("read the notification's title");
    assert_eq!(
        title.as_deref(),
        Some("A post has been reported"),
        "the notification says what was reported"
    );

    // The invariant: whoever was notified can read the queue this notification links to.
    let resp = client
        .get(format!(
            "{}/api/communities/{}/reports",
            base_url(),
            community_id
        ))
        .header("Authorization", format!("Bearer {_mod_token}"))
        .send()
        .await
        .expect("read the community's reports");
    assert!(
        resp.status().is_success(),
        "a notified moderator must be able to read the report: {}",
        resp.status()
    );
}

#[tokio::test]
async fn test_a_communitys_owner_is_told_even_without_a_member_row() {
    let db = pool().await;
    let client = reqwest::Client::new();
    // `create_community` goes through the API, which inserts the creator as a `role = 3`
    // member (`community.rs:649`), so the owner arm of the recipient rule is invisible from
    // there — and invisible on a hand-written row too unless a test writes one. A community
    // row inserted directly is exactly what a live fixture (and an admin's own SQL) produces.
    let (owner, owner_token) = register(&client, "reprfounder").await;
    let owner_id = user_id_of(&db, &owner).await;
    let community_id: i64 = sqlx::query_scalar(
        "INSERT INTO community (name, title, description, user_id) \
         VALUES ($1, 'Hand-written', 'no member row for the owner', $2) RETURNING id",
    )
    .bind(unique("handlerowned"))
    .bind(owner_id)
    .fetch_one(&db)
    .await
    .expect("insert the community by hand");
    let post_id = create_post(&client, &owner_token, community_id).await;

    let (_reporter, reporter_token) = register(&client, "reprfounderrep").await;
    report_post_locally(&client, &reporter_token, post_id).await;

    assert_eq!(
        report_notifications(&db, owner_id, Some("post_reported")).await,
        1,
        "the community's owner is a moderator of it even with no member row to say so"
    );
}

#[tokio::test]
async fn test_a_comment_report_notifies_the_moderators_with_the_comment_link() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "reprcreply").await;
    let community_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let reply_id = create_reply(&client, &owner_token, post_id, None).await;
    let (mod_name, _mod_token) = register(&client, "reprcreplymod").await;
    let mod_id = user_id_of(&db, &mod_name).await;
    add_moderator(&client, &owner_token, community_id, mod_id).await;

    // A comment report is a different writer (`comment.rs::report_comment`) reaching the same
    // routing rule, and it must land on the comment rather than the post.
    let (_reporter, reporter_token) = register(&client, "reprcreplyrep").await;
    let resp = client
        .post(format!("{}/api/comments/{}/report", base_url(), reply_id))
        .header("Authorization", format!("Bearer {reporter_token}"))
        .json(&json!({"reasons": "abusive"}))
        .send()
        .await
        .expect("report the comment");
    assert!(
        resp.status().is_success(),
        "report comment: {}",
        resp.status()
    );

    assert_eq!(
        report_notifications(&db, mod_id, Some("comment_reported")).await,
        1,
        "a reported comment reaches the community's moderators"
    );
    let (title, url): (String, String) = sqlx::query_as(
        "SELECT title, url FROM notification WHERE user_id = $1 AND subtype = 'comment_reported'",
    )
    .bind(mod_id)
    .fetch_one(&db)
    .await
    .expect("read the comment notification");
    assert_eq!(title, "A comment has been reported");
    assert_eq!(
        url,
        format!("{}/comment/{}", self_base(&client, &owner).await, reply_id),
        "the moderator is sent to the comment itself"
    );
}

#[tokio::test]
async fn test_a_remote_flag_on_a_post_notifies_the_communitys_moderators() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "reprerowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let (mod_name, _mod_token) = register(&client, "reprermod").await;
    let mod_id = user_id_of(&db, &mod_name).await;
    add_moderator(&client, &owner_token, community_id, mod_id).await;

    let base = self_base(&client, &owner).await;
    let remote = register_remote(&db, "reprerflag").await;
    let status = deliver(
        &client,
        &remote,
        json!({
            "id": format!("{}/activities/flag/{}", remote.url, unique("f")),
            "type": "Flag",
            "actor": remote.url,
            "object": post_url(&base, post_id),
            "summary": "this breaks the rules",
        }),
    )
    .await;
    assert!(status.is_success(), "Flag delivered: {status}");

    assert_eq!(
        report_notifications(&db, mod_id, Some("post_reported")).await,
        1,
        "a report from a peer must reach the community's moderators too"
    );
}

#[tokio::test]
async fn test_a_user_report_reaches_the_admins_and_no_moderators() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "reprurowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let (mod_name, _mod_token) = register(&client, "reprurmod").await;
    let mod_id = user_id_of(&db, &mod_name).await;
    add_moderator(&client, &owner_token, community_id, mod_id).await;
    // A third user with the admin role, and a fourth to be reported.
    let (admin_name, _admin_token) = register(&client, "repruradmin").await;
    let admin_id = user_id_of(&db, &admin_name).await;
    make_admin(&db, &client, &admin_name).await;
    let (suspect, _suspect_token) = register(&client, "reprursuspect").await;

    let base = self_base(&client, &owner).await;
    let remote = register_remote(&db, "reprurflag").await;
    // A reported *user*: upstream's second implemented kind (`util.py:3288`), and one whose
    // report names no community at all.
    let status = deliver(
        &client,
        &remote,
        json!({
            "id": format!("{}/activities/flag-user/{}", remote.url, unique("f")),
            "type": "Flag",
            "actor": remote.url,
            "object": format!("{base}/u/{suspect}"),
            "summary": "harassment",
        }),
    )
    .await;
    assert!(status.is_success(), "Flag delivered: {status}");

    assert_eq!(
        report_notifications(&db, admin_id, Some("user_reported")).await,
        1,
        "a report about a user goes to the instance's admins"
    );
    assert_eq!(
        report_notifications(&db, mod_id, None).await,
        0,
        "a report about a user is not a community moderator's business"
    );
}

#[tokio::test]
async fn test_an_unmoderated_local_communitys_report_also_reaches_the_admins() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "reprumowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let (admin_name, _admin_token) = register(&client, "reprumadmin").await;
    let admin_id = user_id_of(&db, &admin_name).await;
    make_admin(&db, &client, &admin_name).await;
    sqlx::query("UPDATE community SET un_moderated = TRUE WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .expect("mark the community un-moderated");

    let (_reporter, reporter_token) = register(&client, "reprumreporter").await;
    report_post_locally(&client, &reporter_token, post_id).await;

    assert_eq!(
        report_notifications(&db, admin_id, Some("post_reported")).await,
        1,
        "with no moderator able to act, the admins are told (upstream `util.py:3360`)"
    );
}

#[tokio::test]
async fn test_a_moderator_who_is_also_an_admin_is_told_once() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "repronce").await;
    let community_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let owner_id = user_id_of(&db, &owner).await;
    // The same person in both roles, in a community whose reports reach both lists.
    make_admin(&db, &client, &owner).await;
    sqlx::query("UPDATE community SET un_moderated = TRUE WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .expect("mark the community un-moderated");

    let (_reporter, reporter_token) = register(&client, "reproncerep").await;
    report_post_locally(&client, &reporter_token, post_id).await;

    assert_eq!(
        report_notifications(&db, owner_id, Some("post_reported")).await,
        1,
        "one event, one line in their list — the rule `mentions::notify_locals` already states"
    );
}

#[tokio::test]
async fn test_the_reports_tab_is_the_moderators_and_shows_only_their_community() {
    let db = pool().await;
    let client = reqwest::Client::new();
    // Community A, with a moderator and an open report.
    let (owner_a, token_a) = register(&client, "reprtaba").await;
    let community_a = create_community(&client, &token_a).await;
    let post_a = create_post(&client, &token_a, community_a).await;
    let (mod_a, mod_a_token) = register(&client, "reprtabmod").await;
    let mod_a_id = user_id_of(&db, &mod_a).await;
    add_moderator(&client, &token_a, community_a, mod_a_id).await;
    let (_reporter, reporter_token) = register(&client, "reprtabrep").await;
    report_post_locally(&client, &reporter_token, post_a).await;

    // Community B, reported too: it must not appear in A's tab.
    let (_owner_b, token_b) = register(&client, "reprtabb").await;
    let community_b = create_community(&client, &token_b).await;
    let post_b = create_post(&client, &token_b, community_b).await;
    report_post_locally(&client, &reporter_token, post_b).await;

    // A stranger gets nothing.
    let (_stranger, stranger_token) = register(&client, "reprtabstr").await;
    let refused = client
        .get(format!(
            "{}/api/communities/{}/reports",
            base_url(),
            community_a
        ))
        .header("Authorization", format!("Bearer {stranger_token}"))
        .send()
        .await
        .expect("read as a stranger");
    assert_eq!(
        refused.status(),
        reqwest::StatusCode::FORBIDDEN,
        "a non-moderator is refused, as upstream's `is_moderator() or is_admin()` does"
    );

    // A resolved report leaves the tab it was in (upstream reads `status = 0`,
    // `routes.py:1832`). This must resolve the report **community A** filed: resolving B's
    // only proves the community filter, which the assertions below already do.
    sqlx::query("UPDATE report SET status = 3 WHERE suspect_post_id = $1")
        .bind(post_a)
        .execute(&db)
        .await
        .expect("resolve community A's report");

    let resp = client
        .get(format!(
            "{}/api/communities/{}/reports",
            base_url(),
            community_a
        ))
        .header("Authorization", format!("Bearer {mod_a_token}"))
        .send()
        .await
        .expect("read as the moderator");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "moderator read ({status}): {body}");
    let rows = body["reports"].as_array().cloned().unwrap_or_default();
    assert!(
        !rows.iter().any(|r| r["suspect_post_id"].as_i64() == Some(post_a)),
        "the community's own report is resolved, so the open tab does not list it: {body}"
    );
    assert!(
        !rows.iter().any(|r| r["suspect_post_id"].as_i64() == Some(post_b)),
        "another community's report is not listed at all: {body}"
    );
    let _ = (owner_a, community_b);
}

#[tokio::test]
async fn test_the_reports_tab_splits_local_from_remote() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "reprsplit").await;
    let community_id = create_community(&client, &owner_token).await;
    let local_post = create_post(&client, &owner_token, community_id).await;
    let remote_post = create_post(&client, &owner_token, community_id).await;
    let (_reporter, reporter_token) = register(&client, "reprsplitrep").await;
    report_post_locally(&client, &reporter_token, local_post).await;

    let base = self_base(&client, &owner).await;
    let remote = register_remote(&db, "reprsplitflag").await;
    deliver(
        &client,
        &remote,
        json!({
            "id": format!("{}/activities/flag/{}", remote.url, unique("f")),
            "type": "Flag",
            "actor": remote.url,
            "object": post_url(&base, remote_post),
            "summary": "from a peer",
        }),
    )
    .await;

    let read = |filter: &'static str| {
        let client = client.clone();
        let token = owner_token.clone();
        async move {
            let resp = client
                .get(format!(
                    "{}/api/communities/{}/reports?local_remote={}",
                    base_url(),
                    community_id,
                    filter
                ))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .await
                .expect("read the filtered tab");
            let status = resp.status();
            let body: Value = resp.json().await.unwrap_or(Value::Null);
            assert!(status.is_success(), "read {filter} ({status}): {body}");
            body["reports"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|r| r["suspect_post_id"].as_i64())
                .collect::<Vec<i64>>()
        }
    };

    let local = read("local").await;
    let remote = read("remote").await;
    assert!(
        local.contains(&local_post) && !local.contains(&remote_post),
        "the local tab shows what was reported here: {local:?}"
    );
    assert!(
        remote.contains(&remote_post) && !remote.contains(&local_post),
        "the remote tab shows what arrived from a peer: {remote:?}"
    );
}

// ---------------------------------------------------------------------------
// Add / Remove: who is a moderator here, and what is stuck at the top
// ---------------------------------------------------------------------------
//
// Upstream reads one activity type with three targets each (`routes.py:1372`, `:1445`): a
// community's featured collection (a sticky post), its moderators collection (a moderator), or
// a feed. This port handled none of them — both fell to the "ignored" arm — so a remote
// moderator appointed by their own instance could never pass the Lock permission check written
// in Round 56. These tests are as much about that permission as about the two collections.

/// Make a remote actor a moderator of a community here, with SQL: the state a previous `Add`
/// (or an admin's own repair) would have left.
async fn make_remote_mod(db: &PgPool, actor_user_id: i64, community_id: i64) {
    sqlx::query(
        "INSERT INTO community_member (user_id, community_id, role, joined) VALUES ($1, $2, 2, NOW()) \
         ON CONFLICT (user_id, community_id) DO UPDATE SET role = 2",
    )
    .bind(actor_user_id)
    .bind(community_id)
    .execute(db)
    .await
    .expect("insert the moderator row");
}

async fn role_of(db: &PgPool, user_id: i64, community_id: i64) -> Option<i32> {
    sqlx::query_scalar("SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2")
        .bind(user_id)
        .bind(community_id)
        .fetch_optional(db)
        .await
        .expect("read the role")
        .flatten()
}

async fn modlog_actions(db: &PgPool, community_id: i64) -> Vec<(String, bool)> {
    sqlx::query_as("SELECT action, via_ap FROM mod_log WHERE community_id = $1 ORDER BY id")
        .bind(community_id)
        .fetch_all(db)
        .await
        .expect("read the mod log")
}

/// The community's own name (there is no `GET /api/communities/{id}`; the name is this
/// instance's identifier for it, and the collection URLs below are taken from the document the
/// instance publishes rather than assembled here).
async fn community_name_of(db: &PgPool, community_id: i64) -> String {
    sqlx::query_scalar("SELECT name FROM community WHERE id = $1")
        .bind(community_id)
        .fetch_one(db)
        .await
        .expect("read the community's name")
}

/// The collection URL **as the community's own document advertises it** — what a peer reads
/// before sending an `Add`, rather than a URL this test invented. Asserts the field exists.
async fn advertised_collection(
    client: &reqwest::Client,
    name: &str,
    field: &str,
) -> String {
    let doc: Value = client
        .get(format!("{}/c/{}", base_url(), name))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .expect("fetch the community document")
        .json()
        .await
        .unwrap_or(Value::Null);
    doc[field]
        .as_str()
        .unwrap_or_else(|| panic!("the community document advertises no `{field}`: {doc}"))
        .to_string()
}

#[tokio::test]
async fn test_a_remote_add_appoints_a_moderator_here_and_their_lock_then_works() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "addmodowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let name = community_name_of(&db, community_id).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let base = self_base(&client, &owner).await;

    // The appointing peer must already moderate here (upstream's permission rule); the
    // appointed peer must not.
    let appointer = register_remote(&db, "addmodkeeper").await;
    let appointed = register_remote(&db, "addmodnew").await;
    make_remote_mod(&db, appointer.user_id, community_id).await;
    assert_eq!(role_of(&db, appointed.user_id, community_id).await, None);

    let status = deliver(
        &client,
        &appointer,
        json!({
            "id": format!("{}/activities/add-mod/{}", appointer.url, unique("a")),
            "type": "Add",
            "actor": appointer.url,
            "target": advertised_collection(&client, &name, "moderators").await,
            "object": appointed.url,
        }),
    )
    .await;
    assert!(status.is_success(), "Add delivered: {status}");

    assert!(
        role_of(&db, appointed.user_id, community_id).await.unwrap_or(0) >= 2,
        "the appointed peer is a moderator here now"
    );
    let log = modlog_actions(&db, community_id).await;
    assert!(
        log.iter().any(|(action, via_ap)| action == "add_mod" && *via_ap),
        "the appointment is in the mod log, marked as arriving over ActivityPub: {log:?}"
    );

    // The payoff, and the reason this round matters: the permission check written in Round 56
    // can now pass for a moderator appointed from elsewhere.
    let lock = deliver(
        &client,
        &appointed,
        json!({
            "id": format!("{}/activities/lock/{}", appointed.url, unique("l")),
            "type": "Lock",
            "actor": appointed.url,
            "object": format!("{base}/post/{post_id}"),
            "summary": "closing this thread",
        }),
    )
    .await;
    assert!(lock.is_success(), "Lock delivered: {lock}");
    let comments_enabled: bool =
        sqlx::query_scalar("SELECT comments_enabled FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("read the post");
    assert!(
        !comments_enabled,
        "a peer appointed as a moderator here can lock this community's posts"
    );
}

#[tokio::test]
async fn test_a_stranger_cannot_appoint_a_moderator() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "addstranger").await;
    let community_id = create_community(&client, &owner_token).await;
    let name = community_name_of(&db, community_id).await;
    let base = self_base(&client, &owner).await;
    let stranger = register_remote(&db, "addstrangerpeer").await;
    let victim = register_remote(&db, "addstrangertarget").await;
    assert!(role_of(&db, stranger.user_id, community_id).await.is_none());

    deliver(
        &client,
        &stranger,
        json!({
            "id": format!("{}/activities/add-mod/{}", stranger.url, unique("a")),
            "type": "Add",
            "actor": stranger.url,
            "target": advertised_collection(&client, &name, "moderators").await,
            "object": victim.url,
        }),
    )
    .await;

    assert_eq!(
        role_of(&db, victim.user_id, community_id).await,
        None,
        "someone who does not moderate here cannot appoint a moderator"
    );
    assert!(
        !modlog_actions(&db, community_id).await.iter().any(|(a, _)| a == "add_mod"),
        "and nothing is recorded as if they had"
    );
}

#[tokio::test]
async fn test_a_remote_remove_takes_the_moderator_away_and_their_lock_stops_working() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "remmodowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let name = community_name_of(&db, community_id).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let base = self_base(&client, &owner).await;
    let appointer = register_remote(&db, "remmodkeeper").await;
    let moderator = register_remote(&db, "remmodgone").await;
    make_remote_mod(&db, appointer.user_id, community_id).await;
    make_remote_mod(&db, moderator.user_id, community_id).await;

    let status = deliver(
        &client,
        &appointer,
        json!({
            "id": format!("{}/activities/remove-mod/{}", appointer.url, unique("r")),
            "type": "Remove",
            "actor": appointer.url,
            "target": advertised_collection(&client, &name, "moderators").await,
            "object": moderator.url,
        }),
    )
    .await;
    assert!(status.is_success(), "Remove delivered: {status}");
    assert_eq!(
        role_of(&db, moderator.user_id, community_id).await,
        Some(1),
        "the removed peer is an ordinary member, not a moderator"
    );
    let log = modlog_actions(&db, community_id).await;
    assert!(
        log.iter().any(|(action, via_ap)| action == "remove_mod" && *via_ap),
        "the removal is in the mod log for the moderators to read: {log:?}"
    );

    // The community's own owner cannot be removed this way either: the local route refuses it
    // (`community.rs::remove_moderator`), and one rule about "who is a moderator" is the point.
    let owner_actor = format!("{base}/u/{owner}");
    deliver(
        &client,
        &appointer,
        json!({
            "id": format!("{}/activities/remove-mod/{}", appointer.url, unique("r")),
            "type": "Remove",
            "actor": appointer.url,
            "target": advertised_collection(&client, &name, "moderators").await,
            "object": owner_actor,
        }),
    )
    .await;
    let owner_id = user_id_of(&db, &owner).await;
    assert_eq!(
        role_of(&db, owner_id, community_id).await,
        Some(3),
        "the owner keeps their role however a peer asks"
    );

    deliver(
        &client,
        &moderator,
        json!({
            "id": format!("{}/activities/lock/{}", moderator.url, unique("l")),
            "type": "Lock",
            "actor": moderator.url,
            "object": format!("{base}/post/{post_id}"),
            "summary": "not mine to close",
        }),
    )
    .await;
    let comments_enabled: bool =
        sqlx::query_scalar("SELECT comments_enabled FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("read the post");
    assert!(
        comments_enabled,
        "a peer who is no longer a moderator here cannot lock this community's posts"
    );
}

#[tokio::test]
async fn test_a_remote_add_stickies_a_post_and_the_featured_collection_shows_it() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "stickyowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let name = community_name_of(&db, community_id).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let base = self_base(&client, &owner).await;
    let peer = register_remote(&db, "stickypeer").await;
    make_remote_mod(&db, peer.user_id, community_id).await;

    let status = deliver(
        &client,
        &peer,
        json!({
            "id": format!("{}/activities/add-featured/{}", peer.url, unique("s")),
            "type": "Add",
            "actor": peer.url,
            "target": advertised_collection(&client, &name, "featured").await,
            "object": format!("{base}/post/{post_id}"),
        }),
    )
    .await;
    assert!(status.is_success(), "Add delivered: {status}");

    let sticky: bool = sqlx::query_scalar("SELECT sticky FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&db)
        .await
        .expect("read the post");
    assert!(sticky, "the peer's sticky is recorded");

    // And a peer reading the collection this instance publishes sees it — the half that makes
    // the first half mean anything.
    let doc: Value = client
        .get(format!("{}/c/{}/featured", base_url(), name))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .expect("fetch the featured collection")
        .json()
        .await
        .unwrap_or(Value::Null);
    let listed = doc["orderedItems"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|item| {
            item["id"].as_str() == Some(format!("{base}/post/{post_id}").as_str())
                || item["id"].as_str() == Some(format!("{}/post/{post_id}", base_url()).as_str())
        });
    assert!(listed, "the stickied post is in the featured collection: {doc}");

    // Remove it again: the collection this instance publishes must follow.
    deliver(
        &client,
        &peer,
        json!({
            "id": format!("{}/activities/remove-featured/{}", peer.url, unique("s")),
            "type": "Remove",
            "actor": peer.url,
            "target": advertised_collection(&client, &name, "featured").await,
            "object": format!("{base}/post/{post_id}"),
        }),
    )
    .await;
    let sticky: bool = sqlx::query_scalar("SELECT sticky FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&db)
        .await
        .expect("read the post");
    assert!(!sticky, "and unstickied when the peer removes it");
    let doc: Value = client
        .get(format!("{}/c/{}/featured", base_url(), name))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .expect("fetch the featured collection again")
        .json()
        .await
        .unwrap_or(Value::Null);
    let listed = doc["orderedItems"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|item| item["id"].as_str().map(|s| s.ends_with(&format!("/post/{post_id}"))).unwrap_or(false));
    assert!(!listed, "the post is gone from the collection: {doc}");
}

#[tokio::test]
async fn test_a_stranger_cannot_sticky_a_post() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "strainstickowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let name = community_name_of(&db, community_id).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let base = self_base(&client, &owner).await;
    let stranger = register_remote(&db, "strainstickpeer").await;

    deliver(
        &client,
        &stranger,
        json!({
            "id": format!("{}/activities/add-featured/{}", stranger.url, unique("s")),
            "type": "Add",
            "actor": stranger.url,
            "target": advertised_collection(&client, &name, "featured").await,
            "object": format!("{base}/post/{post_id}"),
        }),
    )
    .await;
    let sticky: bool = sqlx::query_scalar("SELECT sticky FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&db)
        .await
        .expect("read the post");
    assert!(!sticky, "someone who does not moderate here cannot pin a post");
}

#[tokio::test]
async fn test_choose_answer_marks_the_reply_and_tells_its_author() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "answerowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    // A local user answers; a peer moderator chooses the answer.
    let (answerer, answerer_token) = register(&client, "answerer").await;
    let answerer_id = user_id_of(&db, &answerer).await;
    let reply_id = create_reply(&client, &answerer_token, post_id, None).await;
    let base = self_base(&client, &owner).await;
    let peer = register_remote(&db, "answerpeer").await;
    make_remote_mod(&db, peer.user_id, community_id).await;

    let status = deliver(
        &client,
        &peer,
        json!({
            "id": format!("{}/activities/choose-answer/{}", peer.url, unique("c")),
            "type": "ChooseAnswer",
            "actor": peer.url,
            "object": format!("{base}/comment/{reply_id}"),
        }),
    )
    .await;
    assert!(status.is_success(), "ChooseAnswer delivered: {status}");

    let answer: bool = sqlx::query_scalar("SELECT answer FROM post_reply WHERE id = $1")
        .bind(reply_id)
        .fetch_one(&db)
        .await
        .expect("read the reply");
    assert!(answer, "the reply is marked as the answer");
    let told: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notification WHERE user_id = $1 AND notif_type = 12",
    )
    .bind(answerer_id)
    .fetch_one(&db)
    .await
    .expect("count answer notifications");
    assert_eq!(told, 1, "the chosen answerer is told (upstream NOTIF_ANSWER = 12)");
}

#[tokio::test]
async fn test_choose_answer_by_a_stranger_changes_nothing() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "answernone").await;
    let community_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let (answerer, answerer_token) = register(&client, "answernoneer").await;
    let answerer_id = user_id_of(&db, &answerer).await;
    let reply_id = create_reply(&client, &answerer_token, post_id, None).await;
    let base = self_base(&client, &owner).await;
    let stranger = register_remote(&db, "answernonepeer").await;

    deliver(
        &client,
        &stranger,
        json!({
            "id": format!("{}/activities/choose-answer/{}", stranger.url, unique("c")),
            "type": "ChooseAnswer",
            "actor": stranger.url,
            "object": format!("{base}/comment/{reply_id}"),
        }),
    )
    .await;

    let answer: bool = sqlx::query_scalar("SELECT answer FROM post_reply WHERE id = $1")
        .bind(reply_id)
        .fetch_one(&db)
        .await
        .expect("read the reply");
    assert!(!answer, "neither the question's author nor a moderator: nothing is chosen");
    let told: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notification WHERE user_id = $1 AND notif_type = 12",
    )
    .bind(answerer_id)
    .fetch_one(&db)
    .await
    .expect("count answer notifications");
    assert_eq!(told, 0, "and nobody is told anything was chosen");
}

/// A collection this instance does not have is ignored — which is also upstream's third target,
/// a **feed**: this port has no federated feed actor for a peer to name, so an `Add` naming one
/// must change nothing rather than be read as something else.
#[tokio::test]
async fn test_a_collection_this_instance_does_not_have_changes_nothing() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "unknowncoll").await;
    let community_id = create_community(&client, &owner_token).await;
    let name = community_name_of(&db, community_id).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let base = self_base(&client, &owner).await;
    let peer = register_remote(&db, "unknowncollpeer").await;
    make_remote_mod(&db, peer.user_id, community_id).await;
    let appointed = register_remote(&db, "unknowncolltarget").await;

    for target in [
        // Neither collection. The second one matters as much as the first: the recogniser derives
        // the community by stripping `/featured`'s own length from the target, so a suffix of a
        // *different* length leaves the community unresolvable and the branch is never reached —
        // "/discover" is exactly that length, which is what makes the recogniser's negative case
        // observable rather than merely absent.
        format!("{base}/c/{name}/feed"),
        format!("{base}/c/{name}/discover"),
        format!("{base}/f/the-peers-feed"),
    ] {
        deliver(
            &client,
            &peer,
            json!({
                "id": format!("{}/activities/add/{}", peer.url, unique("u")),
                "type": "Add",
                "actor": peer.url,
                "target": target,
                "object": appointed.url,
            }),
        )
        .await;
    }

    assert_eq!(
        role_of(&db, appointed.user_id, community_id).await,
        None,
        "a target that is neither the featured nor the moderators collection appoints nobody"
    );
    let sticky: bool = sqlx::query_scalar("SELECT sticky FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&db)
        .await
        .expect("read the post");
    assert!(!sticky, "and stickies nothing");
    assert!(
        !modlog_actions(&db, community_id)
            .await
            .iter()
            .any(|(a, _)| a == "add_mod"),
        "and is not recorded as if it had done either"
    );
}

// ---------------------------------------------------------------------------
// Inbound bans — upstream's `Block`, the type it calls a "user ban"
// ---------------------------------------------------------------------------
//
// One type, three meanings, told apart by `target` (upstream `routes.py:1566`): a community ban, a
// site ban, and Mastodon's personal block. The community half is the one this instance can carry
// out end to end — the target stops being able to post in that community — so that is the half
// whose *consequence* these tests assert rather than its storage.

async fn actor_id_of_user(db: &PgPool, username: &str) -> i64 {
    sqlx::query_scalar(r#"SELECT id FROM "user" WHERE user_name = $1"#)
        .bind(username)
        .fetch_one(db)
        .await
        .expect("find the test user's id")
}

/// The URL this instance publishes for a user or a community: what a peer reads, and then names in
/// a `Block`. Read from the row, because a test that assembled the URL itself would be testing its
/// own string rather than what this instance publishes.
///
/// `user` is a reserved word in Postgres, so the table name is quoted here: `FROM user` is a syntax
/// error, and the failure reads as "the fixture has no URL" rather than "the fixture is not SQL".
async fn published_url_of(db: &PgPool, table: &str, id: i64) -> String {
    let table_sql = if table == "user" { "\"user\"" } else { table };
    let sql = format!("SELECT ap_profile_id FROM {table_sql} WHERE id = $1");
    let url: Option<String> = sqlx::query_scalar(&sql)
        .bind(id)
        .fetch_one(db)
        .await
        .expect("read the published URL");
    url.unwrap_or_else(|| panic!("{table} {id} publishes no URL for a peer to name"))
}

async fn join_community(db: &PgPool, user_id: i64, community_id: i64, role: i32) {
    sqlx::query(
        "INSERT INTO community_member (user_id, community_id, role, joined) VALUES ($1, $2, $3, NOW()) \
         ON CONFLICT (user_id, community_id) DO UPDATE SET role = $3",
    )
    .bind(user_id)
    .bind(community_id)
    .bind(role)
    .execute(db)
    .await
    .expect("insert the member row");
}

/// `(who imposed it, why)`, or `None` when there is no ban. `initiator_id` is the field the whole
/// remote half turns on — it is what the `Undo` is checked against — so the tests read it.
async fn ban_row(
    db: &PgPool,
    user_id: i64,
    community_id: i64,
) -> Option<(Option<i64>, Option<String>)> {
    sqlx::query_as::<_, (Option<i64>, Option<String>)>(
        "SELECT initiator_id, reason FROM community_ban WHERE user_id = $1 AND community_id = $2",
    )
    .bind(user_id)
    .bind(community_id)
    .fetch_optional(db)
    .await
    .expect("read the ban row")
}

async fn instance_banned_by(db: &PgPool, user_id: i64, instance_id: i64) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM instance_ban WHERE user_id = $1 AND instance_id = $2)",
    )
    .bind(user_id)
    .bind(instance_id)
    .fetch_one(db)
    .await
    .expect("read the instance ban")
}

async fn user_banned_flag(db: &PgPool, user_id: i64) -> bool {
    sqlx::query_scalar::<_, bool>(r#"SELECT COALESCE(banned, FALSE) FROM "user" WHERE id = $1"#)
        .bind(user_id)
        .fetch_one(db)
        .await
        .expect("read this instance's ban flag")
}

async fn personal_block_recorded(db: &PgPool, blocker_id: i64, blocked_id: i64) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM user_block WHERE user_id = $1 AND blocked_id = $2)",
    )
    .bind(blocker_id)
    .bind(blocked_id)
    .fetch_one(db)
    .await
    .expect("read the personal block")
}

async fn activity_status(db: &PgPool, ap_id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT status FROM activity_pub_log WHERE ap_id = $1 ORDER BY id DESC LIMIT 1")
        .bind(ap_id)
        .fetch_optional(db)
        .await
        .expect("read the activity log")
}

async fn send_block(
    client: &reqwest::Client,
    actor: &Remote,
    activity_id: &str,
    object: &str,
    target: Option<&str>,
    summary: Option<&str>,
) -> reqwest::StatusCode {
    let mut activity = json!({
        "id": activity_id,
        "type": "Block",
        "actor": actor.url,
        "object": object,
    });
    if let Some(target) = target {
        activity["target"] = json!(target);
    }
    if let Some(summary) = summary {
        activity["summary"] = json!(summary);
    }
    deliver(client, actor, activity).await
}

/// The same ban coming back undone: `Undo{Block}` names the ban itself as its object, and what
/// that inner activity names is the blocked actor.
async fn send_undo_block(
    client: &reqwest::Client,
    actor: &Remote,
    activity_id: &str,
    block_id: &str,
    object: &str,
    target: Option<&str>,
) -> reqwest::StatusCode {
    let mut inner = json!({
        "id": block_id,
        "type": "Block",
        "actor": actor.url,
        "object": object,
    });
    if let Some(target) = target {
        inner["target"] = json!(target);
    }
    deliver(
        client,
        actor,
        json!({
            "id": activity_id,
            "type": "Undo",
            "actor": actor.url,
            "object": inner,
        }),
    )
    .await
}

async fn is_moderator_here(db: &PgPool, user_id: i64, community_id: i64) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM community_member WHERE user_id = $1 AND community_id = $2 AND role >= 2)",
    )
    .bind(user_id)
    .bind(community_id)
    .fetch_one(db)
    .await
    .expect("read the membership")
}

/// Can this user comment on that post? The question the ban is supposed to answer.
async fn can_comment(
    client: &reqwest::Client,
    token: &str,
    post_id: i64,
) -> (bool, String) {
    let resp = client
        .post(format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "body": unique("block-probe")}))
        .send()
        .await
        .expect("comment failed");
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    (status.is_success(), format!("{status} {body}"))
}

#[tokio::test]
async fn test_a_remote_moderator_bans_a_user_from_their_community() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "blkowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let post_id = create_post(&client, &owner_token, community_id).await;
    let community_url = published_url_of(&db, "community", community_id).await;

    // The target is one of ours, so the ban's *consequence* is observable: they can comment
    // before it and not after.
    let (victim, victim_token) = register(&client, "blkvictim").await;
    let victim_id = actor_id_of_user(&db, &victim).await;
    join_community(&db, victim_id, community_id, 1).await;

    // A moderator of that community, from an instance that is not this one.
    let peer = register_remote(&db, "blkpeer").await;
    make_remote_mod(&db, peer.user_id, community_id).await;

    let (ok, detail) = can_comment(&client, &victim_token, post_id).await;
    assert!(ok, "the target can comment before the ban: {detail}");

    let block_id = format!("{}/activities/block/{}", peer.url, unique("blk"));
    let status = send_block(
        &client,
        &peer,
        &block_id,
        &published_url_of(&db, "user", victim_id).await,
        Some(&community_url),
        Some("ban evasion"),
    )
    .await;
    assert!(status.is_success(), "the Block is accepted: {status}");

    assert_eq!(
        ban_row(&db, victim_id, community_id).await.map(|r| r.0),
        Some(Some(peer.user_id)),
        "the ban names the peer that imposed it as its initiator"
    );
    assert_eq!(
        ban_row(&db, victim_id, community_id).await.and_then(|r| r.1),
        Some("ban evasion".to_string()),
        "and carries the reason the peer gave"
    );
    assert_eq!(
        role_of(&db, victim_id, community_id).await,
        None,
        "a banned member is not a member"
    );

    let (still_ok, detail) = can_comment(&client, &victim_token, post_id).await;
    assert!(
        !still_ok,
        "and the ban has its consequence: the target cannot comment any more ({detail})"
    );

    let log = modlog_actions(&db, community_id).await;
    assert!(
        log.iter().any(|(action, via_ap)| action == "ban_user" && *via_ap),
        "the moderators' log records a ban that arrived over ActivityPub: {log:?}"
    );
}

#[tokio::test]
async fn test_a_stranger_cannot_ban_anyone() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "blksowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let community_url = published_url_of(&db, "community", community_id).await;
    let (victim, victim_token) = register(&client, "blksvictim").await;
    let _ = victim_token;
    let victim_id = actor_id_of_user(&db, &victim).await;
    let _ = owner;

    // A peer this instance has met, but which moderates nothing here.
    let stranger = register_remote(&db, "blkstranger").await;
    assert!(
        !is_moderator_here(&db, stranger.user_id, community_id).await,
        "the fixture's stranger is not a moderator"
    );

    let status = send_block(
        &client,
        &stranger,
        &format!("{}/activities/block/{}", stranger.url, unique("blks")),
        &published_url_of(&db, "user", victim_id).await,
        Some(&community_url),
        None,
    )
    .await;
    assert!(status.is_success(), "the activity is accepted: {status}");

    assert!(
        ban_row(&db, victim_id, community_id).await.is_none(),
        "a stranger's Block bans nobody"
    );
    let log = modlog_actions(&db, community_id).await;
    assert!(
        !log.iter().any(|(action, _)| action == "ban_user"),
        "and records no moderation that did not happen: {log:?}"
    );
}

#[tokio::test]
async fn test_a_remote_block_does_not_replace_a_moderators_ban() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "blkrowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let community_url = published_url_of(&db, "community", community_id).await;
    let (victim, _victim_token) = register(&client, "blkrvictim").await;
    let victim_id = actor_id_of_user(&db, &victim).await;
    let owner_id = actor_id_of_user(&db, &owner).await;

    // The community's own moderator bans first, through the local route.
    let resp = client
        .post(format!("{}/api/alpha/community/moderate/ban", base_url()))
        .header("Authorization", format!("Bearer {owner_token}"))
        .json(&json!({
            "community_id": community_id,
            "person_id": victim_id,
            "reason": "a local decision"
        }))
        .send()
        .await
        .expect("local ban failed");
    assert!(resp.status().is_success(), "the local ban lands: {}", resp.status());

    // Then a peer moderator's Block arrives for the same person.
    let peer = register_remote(&db, "blkrpeer").await;
    make_remote_mod(&db, peer.user_id, community_id).await;
    let status = send_block(
        &client,
        &peer,
        &format!("{}/activities/block/{}", peer.url, unique("blkr")),
        &published_url_of(&db, "user", victim_id).await,
        Some(&community_url),
        Some("the peer's reason"),
    )
    .await;
    assert!(status.is_success(), "the activity is accepted: {status}");

    let row = ban_row(&db, victim_id, community_id).await.expect("a ban row");
    assert_eq!(
        row.0,
        Some(owner_id),
        "the ban is still the local moderator's — a peer cannot claim it"
    );
    assert_eq!(
        row.1,
        Some("a local decision".to_string()),
        "and its reason is untouched"
    );
}

#[tokio::test]
async fn test_a_remote_undo_lifts_only_its_own_ban() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "blkuowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let community_url = published_url_of(&db, "community", community_id).await;
    let (victim, _victim_token) = register(&client, "blkuvictim").await;
    let victim_id = actor_id_of_user(&db, &victim).await;
    let _ = owner;
    let victim_url = published_url_of(&db, "user", victim_id).await;

    let banning_peer = register_remote(&db, "blkupeer").await;
    make_remote_mod(&db, banning_peer.user_id, community_id).await;
    let other_peer = register_remote(&db, "blkuother").await;
    make_remote_mod(&db, other_peer.user_id, community_id).await;

    let block_id = format!("{}/activities/block/{}", banning_peer.url, unique("blku"));
    let status = send_block(
        &client,
        &banning_peer,
        &block_id,
        &victim_url,
        Some(&community_url),
        None,
    )
    .await;
    assert!(status.is_success(), "the Block is accepted: {status}");
    assert!(ban_row(&db, victim_id, community_id).await.is_some(), "the ban landed");

    // Another moderator of the same community undoes a ban that is not theirs. Upstream would
    // lift it and wishes it did not (`routes.py:1789`); here it is refused.
    let status = send_undo_block(
        &client,
        &other_peer,
        &format!("{}/activities/undo/{}", other_peer.url, unique("blku")),
        &block_id,
        &victim_url,
        Some(&community_url),
    )
    .await;
    assert!(status.is_success(), "the Undo is accepted: {status}");
    assert!(
        ban_row(&db, victim_id, community_id).await.is_some(),
        "a ban another moderator imposed is not lifted by this one"
    );

    // The moderator who imposed it lifts it.
    let status = send_undo_block(
        &client,
        &banning_peer,
        &format!("{}/activities/undo/{}", banning_peer.url, unique("blku")),
        &block_id,
        &victim_url,
        Some(&community_url),
    )
    .await;
    assert!(status.is_success(), "the Undo is accepted: {status}");
    assert!(
        ban_row(&db, victim_id, community_id).await.is_none(),
        "the ban its own imposition is lifted"
    );
    let log = modlog_actions(&db, community_id).await;
    assert!(
        log.iter().any(|(action, via_ap)| action == "unban_user" && *via_ap),
        "and the lifting is in the moderators' log: {log:?}"
    );
}

#[tokio::test]
async fn test_a_block_for_a_user_we_do_not_have_is_ignored() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (owner, owner_token) = register(&client, "blkiowner").await;
    let community_id = create_community(&client, &owner_token).await;
    let community_url = published_url_of(&db, "community", community_id).await;
    let _ = owner;

    let peer = register_remote(&db, "blkipeer").await;
    make_remote_mod(&db, peer.user_id, community_id).await;

    // An actor this instance has never met. Upstream logs 'Does not exist here' and returns, and
    // deliberately does not create the actor: a ban of somebody we hold no row for is a fact about
    // another instance's moderation rather than about ours.
    let unknown = format!("https://elsewhere.example/u/{}", unique("nobody"));
    let activity_id = format!("{}/activities/block/{}", peer.url, unique("blki"));
    let status = send_block(
        &client,
        &peer,
        &activity_id,
        &unknown,
        Some(&community_url),
        None,
    )
    .await;
    assert!(status.is_success(), "the activity is accepted: {status}");

    let created: i64 =
        sqlx::query_scalar(r#"SELECT COUNT(*) FROM "user" WHERE LOWER(ap_profile_id) = $1"#)
            .bind(&unknown)
            .fetch_one(&db)
            .await
            .expect("count the actor we were told about");
    assert_eq!(created, 0, "a Block does not create the actor it names");
    assert_eq!(
        activity_status(&db, &activity_id).await.as_deref(),
        Some("ignored"),
        "and the activity log says so rather than claiming it was processed"
    );
}

#[tokio::test]
async fn test_a_mastodon_block_without_a_target_is_a_personal_block() {
    let db = pool().await;
    let client = reqwest::Client::new();

    // This shape needs no community at all: Mastodon sends `object` and nothing else, which
    // upstream records as a `UserBlock` between the two people.
    let blocker = register_remote(&db, "blkmblocker").await;
    let (blocked, _blocked_token) = register(&client, "blkmblocked").await;
    let blocked_id = actor_id_of_user(&db, &blocked).await;

    let status = send_block(
        &client,
        &blocker,
        &format!("{}/activities/block/{}", blocker.url, unique("blkm")),
        &published_url_of(&db, "user", blocked_id).await,
        None,
        None,
    )
    .await;
    assert!(status.is_success(), "the activity is accepted: {status}");
    assert!(
        personal_block_recorded(&db, blocker.user_id, blocked_id).await,
        "the personal block is recorded where the local block route and the block list look"
    );
}

#[tokio::test]
async fn test_a_site_block_is_recorded_against_the_signing_instance() {
    let db = pool().await;
    let client = reqwest::Client::new();

    let signer = register_remote(&db, "blksitesigner").await;
    // A user on the signer's own instance: upstream applies a site ban only to the signer's own
    // users, and this port keeps that rule.
    let their_name = unique("theirs");
    // The signer's own origin, taken from the URL the signer is registered under rather than
    // assembled from the instance row's domain, so the two cannot disagree.
    let origin = signer
        .url
        .rsplit_once("/u/")
        .map(|(origin, _)| origin.to_string())
        .unwrap_or_else(|| signer.url.clone());
    let their_url = format!("{origin}/u/{their_name}");
    let theirs_id: i64 = sqlx::query_scalar(
        r#"INSERT INTO "user" (user_name, ap_profile_id, public_key, ap_id, instance_id)
           VALUES ($1, $2, '', $2, $3) RETURNING id"#,
    )
    .bind(&their_name)
    .bind(&their_url)
    .bind(signer.instance_id)
    .fetch_one(&db)
    .await
    .expect("register a user of the signer's instance");
    // And a user of a third instance, whose ban is neither ours nor the signer's to impose.
    let third = register_remote(&db, "blksitethird").await;

    let status = send_block(
        &client,
        &signer,
        &format!("{}/activities/block/{}", signer.url, unique("blksi")),
        &their_url,
        Some("https://peer.example"),
        None,
    )
    .await;
    assert!(status.is_success(), "the activity is accepted: {status}");

    assert!(
        instance_banned_by(&db, theirs_id, signer.instance_id).await,
        "the site ban is recorded against the instance that imposed it"
    );
    // The rule that matters: this instance's own ban flag is not what a peer's site ban writes.
    // Setting it would refuse that user's *login* here (`auth.rs`), which is the opposite of what
    // the peer said — they are banned from the peer's site, not from their own.
    assert_eq!(
        user_banned_flag(&db, theirs_id).await,
        false,
        "a peer's site ban is not this instance's own ban"
    );

    // A user of a third instance is neither ours nor theirs to ban from here.
    let third_user_id: i64 = sqlx::query_scalar(r#"SELECT id FROM "user" WHERE user_name = $1"#)
        .bind(&third.url.rsplit('/').next().unwrap())
        .fetch_one(&db)
        .await
        .expect("find the third instance's actor");
    let status = send_block(
        &client,
        &signer,
        &format!("{}/activities/block/{}", signer.url, unique("blksit")),
        &third.url,
        Some("https://peer.example"),
        None,
    )
    .await;
    assert!(status.is_success(), "the activity is accepted: {status}");
    assert!(
        !instance_banned_by(&db, third_user_id, signer.instance_id).await,
        "and a user of a third instance is not banned anywhere by it"
    );
}
