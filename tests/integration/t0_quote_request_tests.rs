//! T0 federation — inbound `QuoteRequest` (FEP-044f) and the quote
//! authorization document it is answered with.
//!
//! # What this file proves
//!
//! | test | proves | does NOT prove |
//! |---|---|---|
//! | `test_quote_request_for_a_local_post_is_answered_with_an_accept` | a `QuoteRequest` signed by a party this server has never met, quoting one of OUR posts, is accepted at the real inbox route; the Accept is enqueued for that party's inbox, names the AUTHOR as its actor, carries the QuoteRequest as its object, and its `result` points at the quote-authorization document | that a third-party implementation asks this way — that would need a captured request from one |
//! | `test_quote_request_for_a_reply_is_answered_with_an_accept` | the same for a REPLY: the local object named in the authorization is the reply's own `{base}/comment/{id}`, not the post it hangs under | that a peer can dereference the comment id |
//! | `test_quote_request_for_an_unknown_object_is_ignored` | a `QuoteRequest` about an object this server does not hold is logged and produces NO Accept — the estate's recurring failure is a handler that acts on a thing it never found | that upstream's own log line is reproduced verbatim |
//! | `test_quote_request_for_a_remote_post_is_ignored` | a `QuoteRequest` quoting a post whose author is hosted elsewhere is NOT answered: upstream's rule is `post.author.is_local()`, and this is the half of it that is easy to get wrong | that upstream's `find_actor_or_create_cached` would create the actor |
//! | `test_quote_boost_auth_document` | the authorization document has upstream's shape (`type: QuoteAuthorization`, `interactionTarget` = the local object, `interactingObject` = the peer's object, `attributedTo` = this instance) and the two ids survive the `;` separator and the percent-encoding | that a peer accepts the document |
//! | `test_quote_boost_auth_without_a_stamp_is_404` | a missing `stamp` is a 404, as upstream aborts 404 | — |
//!
//! # Why the Accept is checked for its ADDRESS
//!
//! The estate has been bitten by this twice: an assertion that counted Accepts
//! anywhere in the queue passed on another test's residue, and an Accept that
//! was addressed to this instance's own domain was refused by the queue as a
//! self-target. Both are avoided here — the Accept is counted **for the
//! requestor's inbox**, and the requestor is a host that is not this one.

use reqwest;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on \
         purpose: the binary defaults to port 8006, which an unrelated service \
         holds on the build host, so a defaulted run silently tests the wrong \
         server and reports API failures that are not bugs.",
    )
}

const ACTOR_BASE: &str = "https://localhost";

fn unique(suffix: &str) -> String {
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

async fn pool() -> sqlx::PgPool {
    let db_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database");
    sqlx::PgPool::connect(&db_url)
        .await
        .expect("connect to the test database")
}

async fn register_and_get_token(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
            "password": "pass123456"
        }))
        .send()
        .await
        .expect("register failed");
    assert!(
        resp.status().is_success(),
        "register failed: {}",
        resp.status()
    );
    let body: Value = resp.json().await.expect("register non-JSON");
    let token = body["token"]
        .as_str()
        .expect("no token in register response")
        .to_string();
    (username, token)
}

async fn create_community(client: &reqwest::Client, token: &str, suffix: &str) -> (i64, String) {
    let name = unique(suffix);
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": format!("Test Community {}", suffix),
            "description": format!("Description for {}", suffix)
        }))
        .send()
        .await
        .expect("create community failed");
    assert!(
        resp.status().is_success(),
        "create community failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.unwrap();
    let id = body["id"].as_i64().unwrap();
    (id, name)
}

async fn create_post(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
    suffix: &str,
) -> i64 {
    let title = unique(suffix);
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": &title,
            "body": format!("Body of post {}", suffix),
            "community_id": community_id
        }))
        .send()
        .await
        .expect("create post failed");
    assert!(
        resp.status().is_success(),
        "create post failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.unwrap();
    body["id"].as_i64().unwrap()
}

async fn create_reply(client: &reqwest::Client, token: &str, post_id: i64, suffix: &str) -> i64 {
    let resp = client
        .post(&format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "post_id": post_id,
            "body": format!("Reply body {}", suffix)
        }))
        .send()
        .await
        .expect("create reply failed");
    assert!(
        resp.status().is_success(),
        "create reply failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.unwrap();
    body["id"].as_i64().unwrap()
}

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

fn host_header() -> String {
    base_url()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .to_string()
}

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
            "keyId=\"{}\",algorithm=\"rsa-sha256\",headers=\"{}\",signature=\"{}\"",
            key_id, list, signature
        ),
    );
    all
}

/// A remote actor this server has never met, with a keypair of its own.
///
/// The host is deliberately NOT this instance's own domain: the Accept is
/// addressed to the requestor's inbox, and a requestor inside our own domain
/// would make it a self-target the queue refuses to deliver — a correct
/// behaviour that would fail the test for a reason unrelated to the feature.
struct RemoteParty {
    name: String,
    url: String,
    key_id: String,
    inbox: String,
    private_pem: String,
    id: i64,
}

/// Register a remote party this server has never met.
///
/// It is hosted on its OWN domain, not on this instance's: the Accept is
/// addressed to the requestor's inbox, and a requestor inside our own domain
/// would make it a self-target the queue refuses to deliver — a correct
/// behaviour that would fail the test for a reason unrelated to the feature.
///
/// The party has an `instance` row, because upstream's handler looks the
/// requestor up with `find_actor_or_create_cached(actor).instance.inbox` —
/// the INSTANCE's inbox, not the actor's personal one.
async fn register_remote_party(db: &sqlx::PgPool, suffix: &str) -> RemoteParty {
    let (private_pem, public_pem) = generate_keypair();
    let name = unique(suffix);
    let domain = format!("{}.example", unique("d"));
    let url = format!("https://{}/u/{}", domain, name);
    let key_id = format!("{}#main-key", url);
    let inbox = format!("http://{}/inbox", domain);
    let instance_id: i64 = sqlx::query_scalar(
        "INSERT INTO instance (domain, inbox, shared_inbox) VALUES ($1, $2, $2) RETURNING id",
    )
    .bind(&domain)
    .bind(&inbox)
    .fetch_one(db)
    .await
    .expect("register the remote instance");
    let id: i64 = sqlx::query_scalar(
        r#"INSERT INTO "user" (user_name, ap_profile_id, public_key, ap_id, ap_public_url,
                               ap_inbox_url, instance_id)
           VALUES ($1, $2, $3, $2, $2, $4, $5) RETURNING id"#,
    )
    .bind(&name)
    .bind(&url)
    .bind(&public_pem)
    .bind(&inbox)
    .bind(instance_id)
    .fetch_one(db)
    .await
    .expect("register the remote party");
    sqlx::query("INSERT INTO ap_key (actor_url, private_key, public_key) VALUES ($1, '', $2)")
        .bind(&url)
        .bind(&public_pem)
        .execute(db)
        .await
        .expect("publish the signer's public key");
    RemoteParty {
        name,
        url,
        key_id,
        inbox,
        private_pem,
        id,
    }
}

/// POST a signed activity to the inbox and return the status and body.
async fn post_signed(
    client: &reqwest::Client,
    party: &RemoteParty,
    activity: &Value,
) -> (reqwest::StatusCode, String) {
    let body = serde_json::to_vec(activity).unwrap();
    let headers = signed_headers(
        "POST",
        "/inbox",
        &host_header(),
        &date_offset(0),
        &body,
        &["(request-target)", "host", "date", "digest", "content-type"],
        &party.private_pem,
        &party.key_id,
    );
    let resp = client
        .post(&format!("{}/inbox", base_url()))
        .header("content-type", "application/activity+json")
        .header("host", host_header())
        .header("date", &headers["date"])
        .header("digest", &headers["digest"])
        .header("signature", &headers["signature"])
        .body(body.clone())
        .send()
        .await
        .expect("POST the signed activity");
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    (status, text)
}

/// The Accept this server sent, addressed to the given inbox.
///
/// The queued payload is `{"url": …, "body": <the activity>}` — the activity
/// is under `body`, not at the top level, so the type and the fields are read
/// from there.
async fn accept_for(
    db: &sqlx::PgPool,
    inbox: &str,
) -> Option<Value> {
    let payload: Option<String> = sqlx::query_scalar(
        // The parentheses matter: `->` binds tighter than `::`, so
        // `payload->'body'::text` parses as `payload->('body'::text)` and
        // yields JSONB, which does not decode into a String.
        "SELECT (payload->'body')::text FROM send_queue \
         WHERE payload->>'url' = $1 AND payload->'body'->>'type' = 'Accept' AND sent = FALSE \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(inbox)
    .fetch_optional(db)
    .await
    .expect("query the send queue");
    payload.map(|p| serde_json::from_str(&p).expect("the queued payload is JSON"))
}

/// The `result` of an Accept, split back into the two ids it encodes.
fn split_stamp(result: &str) -> (String, String) {
    let stamp = result
        .split_once("stamp=")
        .expect("the Accept's result carries a stamp")
        .1;
    let (a, b) = stamp
        .split_once(';')
        .expect("the stamp separates the two ids with ';'");
    (percent_decode(a), percent_decode(b))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ══════════════════════════════════════════════════════════════
// 1. A QuoteRequest for one of our posts
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_quote_request_for_a_local_post_is_answered_with_an_accept() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let party = register_remote_party(&db, "qr_party").await;

    // Our own post, by our own user.
    let (author, token) = register_and_get_token(&client, "qr_author").await;
    let (community_id, _cname) = create_community(&client, &token, "qr_comm").await;
    let post_id = create_post(&client, &token, community_id, "qr_post").await;

    let quoted = format!("{}/post/{}", ACTOR_BASE, post_id);
    let their_post = format!("{}/post/{}", party.url, 4242);

    let activity = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            {"QuoteRequest": "https://w3id.org/fep/044f#QuoteRequest"}
        ],
        "id": format!("{}/activities/quoterequest/{}", party.url, unique("q")),
        "type": "QuoteRequest",
        "actor": party.url,
        "object": quoted,
        "instrument": {
            "id": their_post,
            "type": "Note"
        },
        "to": [format!("{}/u/{}", ACTOR_BASE, author)],
    });

    let (status, text) = post_signed(&client, &party, &activity).await;
    assert!(
        status.is_success(),
        "a signed QuoteRequest must be accepted, got {} {}",
        status,
        text
    );

    let accept = accept_for(&db, &party.inbox)
        .await
        .expect("a QuoteRequest for a local post must be answered with an Accept");

    // The Accept is the post's AUTHOR's to give — not the community's, and not
    // the instance's. Upstream signs it with `post.author.private_key`.
    assert_eq!(
        accept["actor"], format!("{}/u/{}", ACTOR_BASE, author),
        "the Accept must be signed as the author of the quoted post"
    );
    assert_eq!(accept["type"], "Accept");
    // Upstream: `"object": core_activity` — the whole QuoteRequest.
    assert_eq!(accept["object"]["type"], "QuoteRequest");
    assert_eq!(accept["object"]["object"], quoted);
    // Upstream: `"to": core_activity['actor']` — the requestor.
    assert_eq!(accept["to"], party.url);
    // Upstream's `result` names the quote-authorization document.
    let result = accept["result"]
        .as_str()
        .expect("the Accept carries a result")
        .to_string();
    assert!(
        result.starts_with(&format!("{}/quote_boost_auth?stamp=", ACTOR_BASE)),
        "the result must point at the quote authorization document, got {}",
        result
    );
    let (local_id, their_id) = split_stamp(&result);
    assert_eq!(
        local_id, quoted,
        "the authorization is about the local post we were asked about"
    );
    assert_eq!(
        their_id, their_post,
        "the authorization names the requestor's own object"
    );
}

// ══════════════════════════════════════════════════════════════
// 2. A QuoteRequest for one of our replies
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_quote_request_for_a_reply_is_answered_with_an_accept() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let party = register_remote_party(&db, "qr_reply_party").await;

    let (author, token) = register_and_get_token(&client, "qr_reply_author").await;
    let (community_id, _cname) = create_community(&client, &token, "qr_reply_comm").await;
    let post_id = create_post(&client, &token, community_id, "qr_reply_post").await;
    let reply_id = create_reply(&client, &token, post_id, "qr_reply").await;

    let quoted = format!("{}/comment/{}", ACTOR_BASE, reply_id);
    let their_post = format!("{}/post/{}", party.url, 777);

    let activity = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            {"QuoteRequest": "https://w3id.org/fep/044f#QuoteRequest"}
        ],
        "id": format!("{}/activities/quoterequest/{}", party.url, unique("q")),
        "type": "QuoteRequest",
        "actor": party.url,
        "object": quoted,
        "instrument": {"id": their_post, "type": "Note"},
    });

    let (status, text) = post_signed(&client, &party, &activity).await;
    assert!(
        status.is_success(),
        "a signed QuoteRequest must be accepted, got {} {}",
        status,
        text
    );

    let accept = accept_for(&db, &party.inbox)
        .await
        .expect("a QuoteRequest for a local reply must be answered with an Accept");
    let result = accept["result"].as_str().expect("a result").to_string();
    let (local_id, their_id) = split_stamp(&result);
    assert_eq!(
        local_id, quoted,
        "the authorization is about the REPLY, not the post it hangs under"
    );
    assert_eq!(their_id, their_post);
}

// ══════════════════════════════════════════════════════════════
// 3. A QuoteRequest for something we do not hold
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_quote_request_for_an_unknown_object_is_ignored() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let party = register_remote_party(&db, "qr_unknown_party").await;

    let activity = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            {"QuoteRequest": "https://w3id.org/fep/044f#QuoteRequest"}
        ],
        "id": format!("{}/activities/quoterequest/{}", party.url, unique("q")),
        "type": "QuoteRequest",
        "actor": party.url,
        // A post id that does not exist here.
        "object": format!("{}/post/99999999", ACTOR_BASE),
        "instrument": {"id": format!("{}/post/1", party.url), "type": "Note"},
    });

    let (status, text) = post_signed(&client, &party, &activity).await;
    assert!(
        status.is_success(),
        "a signed QuoteRequest must be accepted at the route, got {} {}",
        status,
        text
    );

    // No Accept — the handler must not act on a thing it never found. This is
    // the estate's recurring failure in reverse: a handler that answers anyway.
    assert!(
        accept_for(&db, &party.inbox).await.is_none(),
        "a QuoteRequest about an object we do not hold must NOT be answered"
    );

    // It is recorded, as ignored.
    let logged: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM activity_pub_log WHERE activity_type = 'QuoteRequest' AND status = 'ignored'",
    )
    .fetch_one(&db)
    .await
    .expect("count the logged QuoteRequest");
    assert!(
        logged >= 1,
        "the unmatched QuoteRequest must be logged as ignored"
    );
}

// ══════════════════════════════════════════════════════════════
// 4. A QuoteRequest for a post whose author is hosted elsewhere
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_quote_request_for_a_remote_post_is_ignored() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let party = register_remote_party(&db, "qr_remote_party").await;

    // A post federated IN from elsewhere: its author is hosted on another
    // instance, so it is not ours to authorize a quote of.
    let domain = format!("{}.example", unique("d"));
    let instance_id: i64 = sqlx::query_scalar(
        "INSERT INTO instance (domain, inbox, shared_inbox) VALUES ($1, $2, $2) RETURNING id",
    )
    .bind(&domain)
    .bind(format!("http://{}/inbox", domain))
    .fetch_one(&db)
    .await
    .expect("register the remote instance");
    let remote_author: i64 = sqlx::query_scalar(
        r#"INSERT INTO "user" (user_name, ap_profile_id, ap_id, ap_inbox_url, instance_id, public_key)
           VALUES ($1, $2, $2, $3, $4, '') RETURNING id"#,
    )
    .bind(unique("ra"))
    .bind(format!("https://{}/u/remote", domain))
    .bind(format!("http://{}/u/remote/inbox", domain))
    .bind(instance_id)
    .fetch_one(&db)
    .await
    .expect("register the remote author");

    let (community_id, _cname) = {
        let (u, t) = register_and_get_token(&client, "qr_remote_host").await;
        create_community(&client, &t, "qr_remote_comm").await
    };
    let post_id: i64 = sqlx::query_scalar(
        "INSERT INTO post (title, body, community_id, user_id, posted_at) \
         VALUES ($1, $2, $3, $4, NOW()) RETURNING id",
    )
    .bind(unique("rp"))
    .bind("body")
    .bind(community_id)
    .bind(remote_author)
    .fetch_one(&db)
    .await
    .expect("insert the remote post");

    let quoted = format!("{}/post/{}", ACTOR_BASE, post_id);
    let activity = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            {"QuoteRequest": "https://w3id.org/fep/044f#QuoteRequest"}
        ],
        "id": format!("{}/activities/quoterequest/{}", party.url, unique("q")),
        "type": "QuoteRequest",
        "actor": party.url,
        "object": quoted,
        "instrument": {"id": format!("{}/post/9", party.url), "type": "Note"},
    });

    let (status, text) = post_signed(&client, &party, &activity).await;
    assert!(
        status.is_success(),
        "the inbox must accept the activity, got {} {}",
        status,
        text
    );

    assert!(
        accept_for(&db, &party.inbox).await.is_none(),
        "a QuoteRequest for a REMOTE author's post must not be answered: \
         upstream's rule is post.author.is_local()"
    );
}

// ══════════════════════════════════════════════════════════════
// 5. The quote authorization document
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_quote_boost_auth_document() {
    let client = reqwest::Client::new();

    // Two ids with characters that must survive the `;` separator and the
    // percent-encoding: a `;` inside the id, a `/`, and a space.
    let local = format!("{}/post/1;with/semicolon and space", ACTOR_BASE);
    let theirs = format!("https://peer.example/u/a b/post/2;x");
    let stamp = format!(
        "{};{}",
        percent_encode(&local),
        percent_encode(&theirs)
    );

    let resp = client
        .get(&format!(
            "{}/quote_boost_auth?stamp={}",
            base_url(),
            stamp
        ))
        .send()
        .await
        .expect("GET the quote authorization document");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();

    assert_eq!(body["type"], "QuoteAuthorization");
    assert_eq!(
        body["interactionTarget"], local,
        "interactionTarget is the LOCAL object being quoted"
    );
    assert_eq!(
        body["interactingObject"], theirs,
        "interactingObject is the PEER's object doing the quoting"
    );
    assert_eq!(
        body["attributedTo"], ACTOR_BASE,
        "the authorization is attributed to this instance"
    );
    // The context must carry the FEP-044f terms, or a peer cannot read it.
    let ctx = body["@context"].as_array().expect("a context array");
    let ctx_text = ctx
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        ctx_text.contains("https://w3id.org/fep/044f#QuoteAuthorization"),
        "the context must declare the QuoteAuthorization term, got {}",
        ctx_text
    );
    assert!(
        ctx_text.contains("gts:interactionTarget")
            && ctx_text.contains("gts:interactingObject"),
        "the context must declare the interactingObject/interactionTarget terms, got {}",
        ctx_text
    );
    // The id is the URL the Accept pointed at.
    assert!(body["id"]
        .as_str()
        .expect("an id")
        .contains("/quote_boost_auth?stamp="));
}

#[tokio::test]
async fn test_quote_boost_auth_without_a_stamp_is_404() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/quote_boost_auth", base_url()))
        .send()
        .await
        .expect("GET the quote authorization document without a stamp");
    assert_eq!(
        resp.status(),
        404,
        "a missing stamp is a 404, as upstream aborts 404"
    );
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}
