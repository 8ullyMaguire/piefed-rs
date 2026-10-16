//! Outbound delivery (Tier 0) — can this instance actually deliver an activity,
//! and does it know what to do when it cannot?
//!
//! Written because nothing did. Until this pass NOTHING called the drain: the
//! only caller was `GET /admin/drain-send-queue`, so a local post reached its
//! community's remote followers never. Two of the four delivery paths also
//! addressed a profile URL where an inbox belongs, and every fan-out delivery
//! was enqueued **unsigned** — which any peer that checks signatures refuses,
//! including this server's own inbox (400 "No signature header present").
//!
//! What each test proves, and what it does not:
//!
//! | test | proves | does NOT prove |
//! |---|---|---|
//! | `drain_delivers_a_queued_activity_to_its_inbox` | a queued row is POSTed to the row's inbox and marked sent | that a third-party implementation accepts it |
//! | `a_delayed_row_is_signed_when_it_is_sent` | a row queued three hours ago is delivered with a `Date` seconds old — signing happens at send time, so a wait does not poison it | anything about a peer's clock skew |
//! | `the_delivered_request_carries_a_verifiable_signature` | a receiver can fetch the key from the actor document and verify the request — the real check, done the way a peer does it | interop with Mastodon/Lemmy's own signing code |
//! | `a_retryable_failure_is_retried_with_upstream_backoff` | 500 and 429 leave the row unsent with upstream's 120 s / 240 s backoff | that a peer returns those codes in the same situations |
//! | `a_permanent_failure_is_dropped_not_retried` | 404 ends the attempt with its reason recorded | — |
//! | `a_410_marks_the_instance_gone_forever_and_drops_its_queue` | 410 is permanent for the whole domain | — |
//! | `a_dormant_instances_queue_is_left_alone` | a dormant instance is not attempted and its rows are kept | that a real peer's dormancy is detected correctly |
//! | `a_row_past_its_retry_cap_is_given_up_on` | the cap stops the loop | — |
//! | `a_row_with_no_signing_key_is_recorded_not_retried` | an unsignable row is dropped with its reason, not retried forever | — |
//! | `delivered_rows_are_cleaned_after_retention_and_pending_ones_are_not` | retention applies to delivered rows only | — |
//! | `a_post_reaches_a_remote_follower_signed_as_the_community` | the real pipeline: a post enqueues a delivery to a remote follower and it arrives SIGNED as the community actor, verifiably | that a peer accepts the Announce semantics |
//! | `an_edited_post_reaches_the_communities_remote_followers` | an edit arrives as an `Update` naming the id the `Create` carried, carrying the edited text, signed as the author | that a peer replaces rather than duplicates on seeing that id |
//! | `a_deleted_post_reaches_the_communities_remote_followers` | a deletion arrives as a `Delete` naming the published id, signed as the author | that a peer purges a cached copy on receipt |
//! | `an_edited_reply_reaches_the_authors_remote_followers` | a reply edit reaches the author's remote followers carrying the Note's own id | that a mentioned non-follower is reached by the edit |
//! | `a_deleted_reply_reaches_the_authors_remote_followers` | a reply deletion reaches the author's remote followers, naming the Note | that a mentioned non-follower is reached — a deleted reply's body is gone from the listing, so its mentions are not recomputed |
//! | `an_edited_community_reaches_its_remote_followers_signed_as_itself` | a community edit arrives as an `Update` signed as the community, carrying the same Group document `GET /c/{name}` serves | that a peer applies a Group it only partly understands |
//! | `a_deleted_community_tells_its_remote_followers` | a community deletion arrives as a `Delete` naming the id its followers hold | that a peer removes the mirror rather than tombstoning it |
//! | `a_locked_post_reaches_the_communities_remote_followers` | a moderator's lock arrives as an `Update` of the same Page carrying `commentsEnabled: false`, signed as the author | that a peer *refuses* a reply on seeing it — the document says so, and nothing here posts one |
//! | `an_unlocked_post_carries_the_open_state_back` | lock then unlock arrive as two `Update`s, `false` then `true` — the second separates "reports the state it wrote" from "reports a value" | that a peer re-opens on the second (asserted as a document, not as behaviour) |
//! | `a_locked_reply_announces_the_whole_branch_it_closed` | locking a reply announces the locked Note *and* the reply under it, both `repliesEnabled: false` | that a peer refuses a reply to either one |
//! | `the_alpha_lock_surface_announces_it_too` | the *other* local door onto the same action — `/api/alpha/post/lock` — announces the same `Update`, because both doors now call one effect | that the alpha door's permission rule matches the community door's (not asserted here) |
//!
//! Run with:
//!   PIEFED_TEST_URL=http://localhost:8099 PORT=8099 SEND_QUEUE_TICK_SECONDS=0 \
//!     DATABASE_URL=postgres://piefed@127.0.0.1:5455/piefed \
//!     cargo test -p ferrisfeed-tests --test t0_outbound_delivery_tests

use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on \
         purpose: the binary defaults to port 8006, which an unrelated service \
         holds on the build host, so a defaulted run silently tests the wrong \
         server and reports failures that are not bugs.",
    )
}

async fn pool() -> PgPool {
    let db_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database");
    PgPool::connect(&db_url)
        .await
        .expect("connect to the test database")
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

/// A peer that records every request it is sent and answers the status the test
/// asks for. A raw TCP listener rather than a test framework on purpose: these
/// tests assert on the REQUEST — which headers it carries, what they say — and a
/// framework would parse that evidence away.
///
/// Each peer binds its own loopback address (127.0.0.N), which gives it its own
/// destination domain. `instance` rows are keyed by domain and the drain gates on
/// that row, so two peers in parallel tests cannot interfere.
struct Peer {
    pub inbox: String,
    pub domain: String,
    status: Arc<AtomicU16>,
    requests: Arc<Mutex<Vec<String>>>,
}


/// Read one request and answer it with the status the test set. A read deadline,
/// so a malformed request cannot leave a task (and a half-open socket) behind.
async fn serve(mut sock: tokio::net::TcpStream, status: Arc<AtomicU16>, requests: Arc<Mutex<Vec<String>>>) {
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let n = match sock.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buf).to_string();
            if let Some(pos) = text.find("\r\n\r\n") {
                if buf.len() >= pos + 4 + content_length(&text[..pos]) {
                    break;
                }
            }
            if buf.len() > 1_000_000 {
                break;
            }
        }
        requests.lock().unwrap().push(String::from_utf8_lossy(&buf).to_string());
        let code = status.load(Ordering::SeqCst);
        let body = "{}";
        let resp = format!(
            "HTTP/1.1 {code} status\r\ncontent-type: application/activity+json\r\n\
             content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = sock.write_all(resp.as_bytes()).await;
    })
    .await;
    let _ = sock.shutdown().await;
}

impl Peer {
    async fn start(octet: u8) -> Peer {
        let listener = TcpListener::bind(format!("127.0.0.{}:0", octet))
            .await
            .unwrap_or_else(|e| panic!("bind the fixture peer on 127.0.0.{}: {e}", octet));
        let addr = listener.local_addr().unwrap();
        let status = Arc::new(AtomicU16::new(200));
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let (s, r) = (status.clone(), requests.clone());
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((sock, _)) => {
                        let (s, r) = (s.clone(), r.clone());
                        tokio::spawn(async move { serve(sock, s, r).await });
                    }
                    Err(e) => {
                        // One transient accept error (a client that connected and
                        // reset — ECONNABORTED) must not kill the peer: the first
                        // version returned here and every later request for the
                        // rest of the test was refused, which reads as "the drain
                        // could not reach it" rather than "the fixture gave up".
                        eprintln!("fixture peer: accept failed, still listening: {e}");
                        continue;
                    }
                }
            }
        });
        Peer {
            inbox: format!("http://{}/inbox", addr),
            domain: format!("127.0.0.{}", octet),
            status,
            requests,
        }
    }

    fn answer(&self, code: u16) {
        self.status.store(code, Ordering::SeqCst);
    }

    fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    fn request(&self, i: usize) -> String {
        self.requests
            .lock()
            .unwrap()
            .get(i)
            .cloned()
            .unwrap_or_else(|| panic!("the peer was never sent request {i}"))
    }

    fn header(&self, i: usize, name: &str) -> Option<String> {
        header_of(&self.request(i), name)
    }

    fn body(&self, i: usize) -> Value {
        let req = self.request(i);
        let (_, body) = req.split_once("\r\n\r\n").expect("a request has a body");
        serde_json::from_str(body).unwrap_or(Value::Null)
    }
}

fn content_length(head: &str) -> usize {
    head.lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.eq_ignore_ascii_case("content-length") {
                v.trim().parse().ok()
            } else {
                None
            }
        })
        .unwrap_or(0)
}

fn header_of(req: &str, name: &str) -> Option<String> {
    let head = req.split("\r\n\r\n").next().unwrap_or("");
    head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if k.eq_ignore_ascii_case(name) {
            Some(v.trim().to_string())
        } else {
            None
        }
    })
}

fn method_of(req: &str) -> String {
    req.lines()
        .next()
        .unwrap_or("")
        .split(' ')
        .next()
        .unwrap_or("")
        .to_string()
}

fn request_path(req: &str) -> String {
    req.lines()
        .next()
        .unwrap_or("")
        .split(' ')
        .nth(1)
        .unwrap_or("/")
        .to_string()
}

// ---------------------------------------------------------------------------
// Verifying the signature the way a receiving instance does
// ---------------------------------------------------------------------------

fn between<'a>(haystack: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = haystack.find(open)? + open.len();
    let rest = &haystack[start..];
    let end = rest.find(close)?;
    Some(&rest[..end])
}

/// Check a delivered request exactly as a peer would: read the `keyId` out of the
/// Signature header, **fetch that actor's document over HTTP** for its public key,
/// rebuild the signing string from the headers the signature says it covers, and
/// verify RSA-SHA256.
///
/// Fetching the key rather than reading it from `ap_key` is the point: it is the
/// only version of this check that proves a stranger could accept the request.
async fn verify_signature(req: &str, client: &reqwest::Client) -> Result<String, String> {
    let sig = header_of(req, "signature")
        .ok_or_else(|| "the request carried no Signature header".to_string())?;
    let key_id = between(&sig, "keyId=\"", "\"")
        .ok_or("no keyId in the Signature header")?
        .to_string();
    let covered = between(&sig, "headers=\"", "\"")
        .ok_or("no headers= list")?
        .to_string();
    let sig_b64 = between(&sig, "signature=\"", "\"")
        .ok_or("no signature= value")?
        .to_string();
    let actor_url = key_id.trim_end_matches("#main-key").to_string();

    // The actor URL is rendered with the configured DOMAIN (`https://localhost`), which
    // no test host serves; the PATH is what identifies the actor, so the document is
    // fetched from the server under test. The key material is the part that matters —
    // a real peer fetches the published URL, which is this same document.
    let path = actor_url
        .split_once("://")
        .map(|(_, rest)| rest.splitn(2, '/').nth(1).unwrap_or("").to_string())
        .unwrap_or_default();
    let doc_url = format!("{}/{}", base_url(), path.trim_start_matches('/'));
    let doc: Value = client
        .get(&doc_url)
        .header("accept", "application/activity+json")
        .send()
        .await
        .map_err(|e| format!("fetch {actor_url}: {e}"))?
        .json()
        .await
        .map_err(|e| format!("{actor_url} did not answer with JSON: {e}"))?;
    let pem = doc["publicKey"]["publicKeyPem"]
        .as_str()
        .ok_or_else(|| format!("{actor_url} publishes no publicKey.publicKeyPem"))?
        .to_string();

    let mut lines: Vec<String> = Vec::new();
    for name in covered.split(' ') {
        let value = if name == "(request-target)" {
            format!("{} {}", method_of(req).to_lowercase(), request_path(req))
        } else {
            header_of(req, name)
                .ok_or_else(|| format!("the signature covers {name}, which the request lacks"))?
        };
        lines.push(format!("{name}: {value}"));
    }
    let cleartext = lines.join("\n");

    let signature = base64::decode(sig_b64).map_err(|e| format!("signature is not base64: {e}"))?;
    let key = openssl::pkey::PKey::public_key_from_pem(pem.as_bytes())
        .map_err(|e| format!("public key: {e}"))?;
    let mut verifier = openssl::sign::Verifier::new(openssl::hash::MessageDigest::sha256(), &key)
        .map_err(|e| e.to_string())?;
    verifier
        .set_rsa_padding(openssl::rsa::Padding::PKCS1)
        .map_err(|e| e.to_string())?;
    verifier
        .update(cleartext.as_bytes())
        .map_err(|e| e.to_string())?;
    if verifier.verify(&signature).map_err(|e| e.to_string())? {
        Ok(key_id)
    } else {
        Err(format!(
            "the signature did not verify against the key {actor_url} publishes"
        ))
    }
}

// ---------------------------------------------------------------------------
// Queue helpers
// ---------------------------------------------------------------------------

/// The bare domain of an inbox URL, as the queue stores it — no scheme, no port.
fn domain_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .and_then(|h| h.split(':').next())
        .unwrap_or("")
        .to_string()
}

/// Queue a row directly, in the shape the drain consumes.
///
/// Deliberately not through a handler: half of what the drain must handle is rows
/// no handler would produce — one queued three hours ago, one already at its
/// retry cap, one whose signer has no key.
#[allow(clippy::too_many_arguments)]
async fn queue_row(
    pool: &PgPool,
    url: &str,
    body: &Value,
    actor_url: Option<&str>,
    retries: i32,
    max_retries: i32,
    age_secs: i64,
    due_secs: i64,
) -> i64 {
    sqlx::query_scalar(
        r#"
        INSERT INTO send_queue (payload, created_at, sent, destination_domain,
                                actor_url, retries, max_retries, send_after)
        VALUES ($1, NOW() - make_interval(secs => $2), FALSE, $3, $4, $5, $6,
                NOW() + make_interval(secs => $7))
        RETURNING id
        "#,
    )
    .bind(json!({ "url": url, "body": body }))
    .bind(age_secs as f64)
    .bind(domain_of(url))
    .bind(actor_url)
    .bind(retries)
    .bind(max_retries)
    .bind(due_secs as f64)
    .fetch_one(pool)
    .await
    .expect("insert a queue row")
}

/// (sent, retries, retry_reason, seconds until due) — what the drain left behind.
async fn row_state(pool: &PgPool, id: i64) -> (bool, i32, Option<String>, i64) {
    sqlx::query_as(
        r#"
        SELECT sent, retries, retry_reason,
               EXTRACT(EPOCH FROM (send_after - NOW()))::bigint
        FROM send_queue WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("read the queue row back")
}

/// Whether a queue row still exists.
async fn row_exists(pool: &PgPool, id: i64) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM send_queue WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("count the queue row")
}

/// An activity body with a unique id, so rows are never confused with each other.
fn activity(kind: &str, suffix: &str) -> Value {
    json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("https://localhost/activities/{}/{}", kind, unique(suffix)),
        "type": kind,
        "actor": format!("https://localhost/u/{}", unique(suffix)),
        "object": format!("https://localhost/posts/{}", unique(suffix)),
        "to": ["https://www.w3.org/ns/activitystreams#Public"]
    })
}

/// A local actor whose `ap_key` row the drain can find. Created through the API,
/// because registration is what provisions the key (`auth.rs:143`).
async fn local_actor(pool: &PgPool, suffix: &str) -> String {
    let client = reqwest::Client::new();
    let username = unique(suffix);
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{username}@test.com"),
            "password": "pass123456"
        }))
        .send()
        .await
        .expect("register failed");
    assert!(resp.status().is_success(), "register failed: {}", resp.status());
    let actor_url = format!("https://localhost/u/{username}");
    let keys: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ap_key WHERE actor_url = $1")
        .bind(&actor_url)
        .fetch_one(pool)
        .await
        .unwrap();
    assert!(
        keys > 0,
        "registration must provision the actor's signing key; ap_key has no row for {actor_url}"
    );
    actor_url
}

/// Run the drain the way an operator (or the ticker) does.
async fn drain_once() -> Value {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/admin/drain-send-queue", base_url()))
        .send()
        .await
        .expect("drain request failed");
    assert_eq!(resp.status(), 200, "the drain endpoint must answer");
    resp.json().await.expect("the drain response must be JSON")
}

/// Run the drain until it stops attempting anything.
///
/// A drain call attempts a bounded number of rows, and this database is shared with
/// every run that has ever used it — including rows left by earlier builds that can
/// never be delivered. A test that called the drain once and asserted about its own
/// row therefore failed for a reason that had nothing to do with what it was
/// testing (measured: 19 undeliverable rows ahead of it consumed the whole batch).
/// Ending on "nothing was due" is the only state in which "my row was attempted" is
/// a statement about the code.
async fn drain() {
    for _ in 0..40 {
        let out = drain_once().await;
        // A call that was elbowed aside by another drain is not a quiet queue: its
        // counters are all zero because it never looked. Only `skipped: false` with
        // nothing attempted means there was nothing to do.
        if out["skipped"].as_bool().unwrap_or(false) {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            continue;
        }
        if out["attempted"].as_i64().unwrap_or(0) == 0 {
            return;
        }
    }
    panic!("the drain never went quiet — is something re-arming rows?");
}

/// Make the drain treat a domain the way it would a peer it has met before.
async fn set_instance(pool: &PgPool, domain: &str, dormant: bool, gone_forever: bool) {
    sqlx::query(
        r#"
        INSERT INTO instance (domain, software, dormant, gone_forever)
        VALUES ($1, 'unknown', $2, $3)
        ON CONFLICT (domain) DO UPDATE SET dormant = $2, gone_forever = $3
        "#,
    )
    .bind(domain)
    .bind(dormant)
    .bind(gone_forever)
    .execute(pool)
    .await
    .expect("write the instance row");
}

// ---------------------------------------------------------------------------
// 1. Does anything actually go out?
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn drain_delivers_a_queued_activity_to_its_inbox() {
    let pool = pool().await;
    let peer = Peer::start(31).await;
    let actor = local_actor(&pool, "t0out_send").await;
    let body = activity("Create", "t0out_send");
    let id = queue_row(&pool, &peer.inbox, &body, Some(&actor), 0, 40, 0, 0).await;

    drain().await;

    assert_eq!(
        peer.count(),
        1,
        "the queued activity must be POSTed to the inbox the row names"
    );
    assert_eq!(method_of(&peer.request(0)), "POST");
    assert_eq!(request_path(&peer.request(0)), "/inbox");
    assert_eq!(peer.body(0)["id"], body["id"], "the body must be the activity that was queued");
    let (sent, retries, reason, _) = row_state(&pool, id).await;
    assert!(sent, "a 200 must mark the row sent (reason: {reason:?})");
    assert_eq!(retries, 0);
}

// ---------------------------------------------------------------------------
// 2. A row that waited is still deliverable — the window every peer enforces
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delayed_row_is_signed_when_it_is_sent() {
    let pool = pool().await;
    let peer = Peer::start(32).await;
    let actor = local_actor(&pool, "t0out_delay").await;
    let body = activity("Create", "t0out_delay");
    // Queued three hours ago — far outside the one-hour window this server's own
    // verifier (and Mastodon) enforces on a signed Date.
    let id = queue_row(&pool, &peer.inbox, &body, Some(&actor), 0, 40, 3 * 3600, 0).await;

    drain().await;

    assert_eq!(peer.count(), 1, "a delayed row must still be delivered");
    let date = peer
        .header(0, "date")
        .expect("a signed request carries a Date header");
    let parsed = chrono::DateTime::parse_from_rfc2822(&date)
        .unwrap_or_else(|e| panic!("Date is not an HTTP date: {date:?} ({e})"));
    let age = (chrono::Utc::now() - parsed.with_timezone(&chrono::Utc))
        .num_seconds()
        .abs();
    assert!(
        age < 300,
        "the signature must be made when the request is SENT, not when the row was \
         queued: this row was queued 3 h ago and the Date it carried is {age}s old ({date})"
    );
    let (sent, ..) = row_state(&pool, id).await;
    assert!(sent);
}

// ---------------------------------------------------------------------------
// 3. …and a stranger could accept it
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_delivered_request_carries_a_verifiable_signature() {
    use openssl::hash::{hash, MessageDigest};

    let pool = pool().await;
    let peer = Peer::start(33).await;
    let actor = local_actor(&pool, "t0out_sig").await;
    let body = activity("Update", "t0out_sig");
    let id = queue_row(&pool, &peer.inbox, &body, Some(&actor), 0, 40, 0, 0).await;

    drain().await;
    assert_eq!(peer.count(), 1);

    let client = reqwest::Client::new();
    let key_id = verify_signature(&peer.request(0), &client)
        .await
        .expect("a receiving instance must be able to verify this request");
    assert_eq!(
        key_id,
        format!("{actor}#main-key"),
        "the signature must be made as the actor the activity belongs to"
    );

    // The digest must cover the body that was actually sent.
    // The signature covers content-type, so the value sent must be the value signed —
    // and exactly one of it: the first version of this queue sent
    // `content-type: application/json` (from reqwest's `.json()`) *beside* the signed
    // `application/activity+json`, which is why no peer could verify the delivery.
    let content_types: Vec<String> = peer
        .request(0)
        .lines()
        .take_while(|l| !l.trim().is_empty())
        .filter(|l| l.to_ascii_lowercase().starts_with("content-type:"))
        .map(|l| l.split_once(':').unwrap().1.trim().to_string())
        .collect();
    assert_eq!(
        content_types,
        vec!["application/activity+json".to_string()],
        "a signed request must carry exactly the content-type it signed"
    );

    let digest = peer
        .header(0, "digest")
        .expect("a request with a body must carry a Digest");
    let raw = peer.request(0);
    let (_, sent_body) = raw.split_once("\r\n\r\n").unwrap();
    let expected = format!(
        "SHA-256={}",
        base64::encode(hash(MessageDigest::sha256(), sent_body.as_bytes()).unwrap())
    );
    assert_eq!(digest, expected, "the Digest must be over the body that was sent");
    let (sent, ..) = row_state(&pool, id).await;
    assert!(sent);
}

// ---------------------------------------------------------------------------
// 4. Retryable failures: upstream's backoff, and nothing else
// ---------------------------------------------------------------------------

/// The backoff upstream's own numbers produce, for the attempt count the row
/// actually reached: `min(60 * 2**retries, 15360)`, with the incremented count
/// (`app/cli.py:990` → `app/activitypub/signature.py:159-160`).
fn expected_backoff(retries: i32) -> i64 {
    (60i64.saturating_mul(1i64 << retries.clamp(1, 20))).min(15360)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retryable_failure_is_retried_with_upstream_backoff() {
    let pool = pool().await;
    let peer = Peer::start(34).await;
    let actor = local_actor(&pool, "t0out_retry").await;
    let body = activity("Create", "t0out_retry");
    let id = queue_row(&pool, &peer.inbox, &body, Some(&actor), 0, 40, 0, 0).await;

    peer.answer(500);
    drain().await;
    let (sent, retries, reason, due_in) = row_state(&pool, id).await;
    assert!(!sent, "a 500 must leave the row for another attempt");
    assert!(retries >= 1, "the attempt count must rise; it is {retries}");
    assert!(
        reason.unwrap_or_default().contains("500"),
        "the reason must name the status that caused the retry"
    );
    let want = expected_backoff(retries);
    assert!(
        (want - 30..=want + 15).contains(&due_in),
        "the retry must be due in upstream's backoff ({want}s) for {retries} attempt(s); \
         it is due in {due_in}s"
    );

    // A 429 is retryable too, and the backoff doubles.
    sqlx::query("UPDATE send_queue SET send_after = NOW() WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    peer.answer(429);
    drain().await;
    let (sent, retries2, _, due_in2) = row_state(&pool, id).await;
    assert!(!sent, "a 429 must leave the row for another attempt");
    assert!(
        retries2 > retries,
        "the second failure must advance the attempt count ({retries} -> {retries2})"
    );
    let want2 = expected_backoff(retries2);
    assert!(
        (want2 - 30..=want2 + 15).contains(&due_in2),
        "the second backoff must be upstream's ({want2}s) for {retries2} attempts; \
         it is due in {due_in2}s"
    );
}

// ---------------------------------------------------------------------------
// 5. A permanent failure is not retried
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_permanent_failure_is_dropped_not_retried() {
    let pool = pool().await;
    let peer = Peer::start(35).await;
    let actor = local_actor(&pool, "t0out_perm").await;
    let body = activity("Create", "t0out_perm");
    let id = queue_row(&pool, &peer.inbox, &body, Some(&actor), 0, 40, 0, 0).await;

    peer.answer(404);
    drain().await;

    let (sent, retries, reason, _) = row_state(&pool, id).await;
    let reason = reason.unwrap_or_default();
    assert!(
        sent,
        "a 404 is not retryable — upstream re-queues only 429/5xx \
         (app/activitypub/signature.py:156) — so the row must be finished"
    );
    assert_eq!(retries, 0, "a dropped row was never retried");
    assert!(
        reason.contains("404"),
        "the reason must record what happened: {reason:?}"
    );
}

// ---------------------------------------------------------------------------
// 6. 410/418: never send to that instance again
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_410_marks_the_instance_gone_forever_and_drops_its_queue() {
    let pool = pool().await;
    let peer = Peer::start(36).await;
    let actor = local_actor(&pool, "t0out_gone").await;
    set_instance(&pool, &peer.domain, false, false).await;

    let first = queue_row(&pool, &peer.inbox, &activity("Create", "gone_a"), Some(&actor), 0, 40, 0, 0).await;
    let second = queue_row(&pool, &peer.inbox, &activity("Create", "gone_b"), Some(&actor), 0, 40, 0, 0).await;

    peer.answer(410);
    drain().await;

    let gone: bool = sqlx::query_scalar("SELECT gone_forever FROM instance WHERE domain = $1")
        .bind(&peer.domain)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        gone,
        "410 means the instance is gone for good and must be marked so \
         (app/activitypub/signature.py:128-132)"
    );
    assert!(
        (1..=2).contains(&peer.count()),
        "the request that reveals the 410 is sent; rows behind it are dropped, not \
         posted — at most one per drain that raced past the gate before it closed \
         (two drains can each take one row), and never zero: {}",
        peer.count()
    );
    // The first row is the one that learns the answer; the second is then dropped by
    // the instance gate — which the first row's 410 just closed. Both are finished,
    // and each records the path that finished it, so neither can be mistaken for a
    // delivery that is still waiting.
    let (sent, _, reason, _) = row_state(&pool, first).await;
    assert!(sent, "the row that revealed the 410 must be finished, not left to retry");
    let reason = reason.unwrap_or_default();
    assert!(
        reason.contains("410"),
        "the row that met the 410 must record it: {reason:?}"
    );

    let (sent, _, reason, _) = row_state(&pool, second).await;
    assert!(sent, "the second queued row must be finished, not left to retry");
    let reason = reason.unwrap_or_default();
    assert!(
        reason.contains("gone forever"),
        "a row behind one that discovered a 410 is dropped by the instance gate, \
         not posted: {reason:?}"
    );
}

// ---------------------------------------------------------------------------
// 7. A dormant instance is waited for, not posted to
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dormant_instances_queue_is_left_alone() {
    let pool = pool().await;
    let peer = Peer::start(37).await;
    let actor = local_actor(&pool, "t0out_dormant").await;
    set_instance(&pool, &peer.domain, true, false).await;
    let id = queue_row(&pool, &peer.inbox, &activity("Create", "dormant"), Some(&actor), 0, 40, 0, 0).await;

    drain().await;

    assert_eq!(
        peer.count(),
        0,
        "a dormant instance must not be posted to — its queue waits for it to wake \
         (app/cli.py:986-993)"
    );
    let (sent, retries, _, _) = row_state(&pool, id).await;
    assert!(!sent, "the row must be kept, not finished");
    assert_eq!(retries, 0, "waiting is not an attempt: the count must not rise");
}

// ---------------------------------------------------------------------------
// 8. The retry cap actually stops the loop
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_row_past_its_retry_cap_is_given_up_on() {
    let pool = pool().await;
    let peer = Peer::start(38).await;
    let actor = local_actor(&pool, "t0out_cap").await;
    // max_retries 40 (pyfedi's default), already attempted 41 times.
    let id = queue_row(&pool, &peer.inbox, &activity("Create", "cap"), Some(&actor), 41, 40, 0, 0).await;

    drain().await;

    assert_eq!(peer.count(), 0, "a row past the cap must not be attempted again");
    let (sent, _, reason, _) = row_state(&pool, id).await;
    assert!(sent, "a row past the cap must be finished, not left in the queue forever");
    let reason = reason.unwrap_or_default();
    assert!(
        reason.contains("gave up"),
        "the reason must say the cap was reached: {reason:?}"
    );
}

// ---------------------------------------------------------------------------
// 9. A row that cannot be signed is recorded, not retried forever
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_row_with_no_signing_key_is_recorded_not_retried() {
    let pool = pool().await;
    let peer = Peer::start(39).await;
    // A local-shaped actor URL with no `ap_key` row: nothing can ever sign as it.
    let ghost = format!("https://localhost/u/{}", unique("t0out_ghost"));
    let id = queue_row(&pool, &peer.inbox, &activity("Create", "ghost"), Some(&ghost), 0, 40, 0, 0).await;

    drain().await;

    assert_eq!(peer.count(), 0, "an unsignable row must not be sent unsigned");
    let (sent, _, reason, _) = row_state(&pool, id).await;
    assert!(
        sent,
        "a missing key never heals itself, so retrying it forever is the wrong \
         answer: the row must be finished"
    );
    let reason = reason.unwrap_or_default();
    assert!(
        reason.contains("no signing key"),
        "the reason must name the cause: {reason:?}"
    );
}

// ---------------------------------------------------------------------------
// 10. Retention removes delivered rows — and only delivered ones
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delivered_rows_are_cleaned_after_retention_and_pending_ones_are_not() {
    let pool = pool().await;
    let peer = Peer::start(40).await;
    let actor = local_actor(&pool, "t0out_keep").await;

    // A delivered row from eight days ago: upstream's retention removes it.
    let old_sent = queue_row(&pool, &peer.inbox, &activity("Create", "old_sent"), Some(&actor), 0, 40, 8 * 86_400, 0).await;
    sqlx::query("UPDATE send_queue SET sent = TRUE WHERE id = $1")
        .bind(old_sent)
        .execute(&pool)
        .await
        .unwrap();
    // A delivered row from now: kept.
    let fresh_sent = queue_row(&pool, &peer.inbox, &activity("Create", "fresh_sent"), Some(&actor), 0, 40, 0, 0).await;
    sqlx::query("UPDATE send_queue SET sent = TRUE WHERE id = $1")
        .bind(fresh_sent)
        .execute(&pool)
        .await
        .unwrap();
    // An UNDELIVERED row from eight days ago: pending work, and it must survive —
    // here an unsent row is something still waiting (a dormant instance, a retry
    // schedule), not garbage.
    // Not due, from the moment it exists: an undelivered row that IS due is simply
    // delivered (measuring: the full suite's drains run in parallel with the test, so
    // a row that was briefly due got delivered and then swept as a delivered row of
    // that age — correct behaviour, and not the rule under test).
    let old_unsent = queue_row(&pool, &peer.inbox, &activity("Create", "old_unsent"), Some(&actor), 3, 40, 8 * 86_400, 86_400).await;

    drain().await;

    assert_eq!(
        row_exists(&pool, old_sent).await,
        0,
        "a delivered row past retention must be removed"
    );
    assert_eq!(
        row_exists(&pool, fresh_sent).await,
        1,
        "a recently delivered row must be kept"
    );
    assert_eq!(
        row_exists(&pool, old_unsent).await,
        1,
        "an undelivered row is pending work and must not be swept by age"
    );
}

// ---------------------------------------------------------------------------
// 11. The real pipeline: a post, a remote follower, and a signed delivery
// ---------------------------------------------------------------------------

async fn register(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{username}@test.com"),
            "password": "pass123456"
        }))
        .send()
        .await
        .expect("register failed");
    assert!(resp.status().is_success(), "register failed: {}", resp.status());
    let body: Value = resp.json().await.unwrap();
    (
        username,
        body["token"].as_str().expect("no token").to_string(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_post_reaches_a_remote_follower_signed_as_the_community() {
    let pool = pool().await;
    let peer = Peer::start(41).await;
    let client = reqwest::Client::new();
    let (_username, token) = register(&client, "t0out_fan").await;

    let community_name = unique("t0out_fan_c");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "name": &community_name,
            "title": "Fan-out test community",
            "description": "for the outbound delivery test"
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
    let community_id = resp.json::<Value>().await.unwrap()["id"].as_i64().unwrap();

    // A remote follower: a user row whose inbox is this test's peer, and a
    // membership of the community. This is the row the fan-out resolves.
    let follower = unique("t0out_remote");
    let user_id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO "user" (user_name, ap_public_url, ap_inbox_url, ap_id)
        VALUES ($1, $2, $3, $4)
        RETURNING id
        "#,
    )
    .bind(&follower)
    .bind(format!("https://{}/u/{}", peer.domain, follower))
    .bind(&peer.inbox)
    .bind(format!("https://{}/u/{}", peer.domain, follower))
    .fetch_one(&pool)
    .await
    .expect("insert the remote follower");
    sqlx::query("INSERT INTO community_member (user_id, community_id, role, joined) VALUES ($1, $2, 1, NOW())")
        .bind(user_id)
        .bind(community_id)
        .execute(&pool)
        .await
        .expect("make the remote user a member");

    // Post. The server must enqueue a delivery to that follower.
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "title": unique("t0out_post"),
            "body": "outbound delivery",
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

    let queued: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, actor_url FROM send_queue WHERE payload->>'url' = $1 AND sent = FALSE",
    )
    .bind(&peer.inbox)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        !queued.is_empty(),
        "a post must enqueue a delivery to the community's remote follower"
    );
    let community_actor = format!("https://localhost/c/{community_name}");
    for (id, actor_url) in &queued {
        assert_eq!(
            actor_url.as_deref(),
            Some(community_actor.as_str()),
            "row {id} must be signed as the community — the activity's own actor \
             (app/shared/tasks/notes.py:218)"
        );
    }

    drain().await;

    let received = (0..peer.count())
        .find(|i| peer.header(*i, "signature").is_some())
        .expect("the follower's inbox must receive the post's delivery, signed");
    let delivered = peer.body(received);
    assert_eq!(
        delivered["type"], "Announce",
        "a post in a local community is announced by the community \
         (app/shared/tasks/notes.py:203-218)"
    );
    assert_eq!(
        delivered["actor"], community_actor,
        "the announcing actor is the community"
    );
    assert_eq!(
        delivered["object"]["type"], "Create",
        "the announced object is the author's Create"
    );
    let key_id = verify_signature(&peer.request(received), &client)
        .await
        .expect("the fan-out delivery must carry a signature a peer can verify");
    assert_eq!(
        key_id,
        format!("{community_actor}#main-key"),
        "an Announce by the community must be signed with the community's key"
    );
}

// ---------------------------------------------------------------------------
// 12. A local vote never leaves the instance
// ---------------------------------------------------------------------------

/// Create a community, then a post in it, as `token` — and return the post id.
async fn community_post(client: &reqwest::Client, token: &str, suffix: &str) -> i64 {
    let community_name = unique(suffix);
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "name": &community_name,
            "title": format!("{suffix} community"),
            "description": "fixture"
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
    let community_id = resp.json::<Value>().await.unwrap()["id"].as_i64().unwrap();

    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "title": unique(suffix),
            "body": "fixture post",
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
    resp.json::<Value>().await.unwrap()["id"].as_i64().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_local_vote_is_not_queued_for_delivery_to_ourselves() {
    let pool = pool().await;
    let client = reqwest::Client::new();
    let (author, author_token) = register(&client, "t0out_vote_a").await;
    let (_voter, voter_token) = register(&client, "t0out_vote_b").await;

    let post_id = community_post(&client, &author_token, "t0out_vote_c").await;

    // Everything created from here on is this vote's doing, so the queue can be read
    // without arguing about what earlier runs left behind.
    let mark: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM send_queue")
        .fetch_one(&pool)
        .await
        .unwrap();

    let resp = client
        .post(&format!("{}/api/votes/post", base_url()))
        .header("Authorization", format!("Bearer {voter_token}"))
        .json(&json!({ "post_id": post_id, "value": 1 }))
        .send()
        .await
        .expect("vote failed");
    assert!(
        resp.status().is_success(),
        "vote failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    // Scoped to THIS author's name: the full suite builds targets in parallel against
    // one database, so "the queue gained nothing at all" is not a claim a test can
    // make. "Nothing was addressed to the author of this post" is this test's own
    // business, and the name is unique to it.
    let queued: Vec<(i64, Option<String>, String)> = sqlx::query_as(
        "SELECT id, actor_url, COALESCE(payload->>'url', '') FROM send_queue \
         WHERE id > $1 AND COALESCE(payload->>'url', '') LIKE '%' || $2 || '%'",
    )
    .bind(mark)
    .bind(&author)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        queued.is_empty(),
        "a vote by a local user on a local user's post is applied in-process and must \
         queue nothing — before the self-target guard it queued a Like addressed to \
         the author's own inbox URL (`https://<our domain>/u/<name>/inbox`), which can \
         only fail and retry: {queued:?}"
    );

    // …and the vote itself is not lost: it is applied here.
    let score: Option<i64> = sqlx::query_scalar("SELECT score::BIGINT FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_optional(&pool)
        .await
        .unwrap();
    assert!(
        score.unwrap_or(0) > 0,
        "the vote must be applied locally (post.score) even though nothing is sent"
    );
}

// ---------------------------------------------------------------------------
// 13. Rows already aimed at ourselves are cleared, not retried
// ---------------------------------------------------------------------------

/// A row whose destination is this instance can never be delivered, and rows like it
/// are already in every queue that ran the version which created them. The drain
/// finishes them instead of posting to ourselves until the retry cap — and no peer
/// fixture can observe this, because the point is that nothing is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_row_aimed_at_this_instance_is_finished_not_posted() {
    let pool = pool().await;
    let actor = local_actor(&pool, "t0out_selfrow").await;
    // Built from the local actor's own published URL: the instance's configured
    // domain is not the host the tests talk to (`PIEFED_TEST_URL`), so a destination
    // written from the test URL is not a self-destination at all — the first version
    // of this test posted to the live server and got a 400 back.
    let self_inbox = format!("{actor}/inbox");
    let id = queue_row(
        &pool,
        &self_inbox,
        &activity("Create", "selfrow"),
        Some(&actor),
        0,
        40,
        0,
        0,
    )
    .await;

    drain().await;

    let (sent, retries, reason, _) = row_state(&pool, id).await;
    let reason = reason.unwrap_or_default();
    assert!(
        sent,
        "a row addressed to our own domain cannot succeed and must be finished, not \
         left to retry: {reason:?}"
    );
    assert!(
        reason.contains("this instance"),
        "the reason must name the cause: {reason:?}"
    );
    assert_eq!(retries, 0, "nothing was attempted, so no attempt may be counted");
}

// ---------------------------------------------------------------------------
// 15. A local change a peer has to hear about
// ---------------------------------------------------------------------------
//
// Until this pass the outbound half carried creations and votes only. A post or a reply that was
// edited or deleted, and a community edited or deleted, changed nothing anywhere else: every
// instance mirroring this one kept the old copy — and kept *serving* it, for a deletion, which is
// the part a reader notices. What these tests assert is the delivered activity, not the queue row:
// the queue is this instance's bookkeeping, and a row is not a peer.
//
// The ids asserted are the ones this instance publishes (`https://localhost/…`, the configured
// domain), not `PIEFED_TEST_URL` — the same distinction the pipeline test above makes.

/// A local author with a community and a post in it, plus a remote follower of the community whose
/// inbox is the test's peer.
struct Stage {
    community_id: i64,
    community_actor: String,
    post_id: i64,
    author: String,
    author_actor: String,
    token: String,
    follower_id: i64,
}

async fn stage(client: &reqwest::Client, pool: &PgPool, peer: &Peer, suffix: &str) -> Stage {
    let (author, token) = register(client, &format!("{suffix}au")).await;

    let community_name = unique(&format!("{suffix}c"));
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "name": &community_name,
            "title": "outbound changes",
            "description": "a local change a peer has to hear about"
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
    let community_id = resp.json::<Value>().await.unwrap()["id"].as_i64().unwrap();

    let follower = unique(&format!("{suffix}rf"));
    let follower_url = format!("https://{}/u/{follower}", peer.domain);
    let follower_id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO "user" (user_name, ap_public_url, ap_inbox_url, ap_id)
        VALUES ($1, $2, $3, $4)
        RETURNING id
        "#,
    )
    .bind(&follower)
    .bind(&follower_url)
    .bind(&peer.inbox)
    .bind(&follower_url)
    .fetch_one(pool)
    .await
    .expect("insert the remote follower");
    sqlx::query(
        "INSERT INTO community_member (user_id, community_id, role, joined) VALUES ($1, $2, 1, NOW())",
    )
    .bind(follower_id)
    .bind(community_id)
    .execute(pool)
    .await
    .expect("make the remote user a member");

    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "title": unique(&format!("{suffix}p")),
            "body": "before the change",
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
    let post_id = resp.json::<Value>().await.unwrap()["id"].as_i64().unwrap();

    Stage {
        community_id,
        community_actor: format!("https://localhost/c/{community_name}"),
        post_id,
        author: author.clone(),
        author_actor: format!("https://localhost/u/{author}"),
        token,
        follower_id,
    }
}

/// What the route queued for one inbox, as (signer, activity type). Read before any drain, so a
/// test can tell "the route never enqueued" from "the drain never delivered".
async fn queued_for(pool: &PgPool, inbox: &str) -> Vec<(Option<String>, Option<String>)> {
    sqlx::query_as(
        "SELECT actor_url, payload->'body'->>'type' FROM send_queue \
         WHERE payload->>'url' = $1 AND sent = FALSE",
    )
    .bind(inbox)
    .fetch_all(pool)
    .await
    .expect("read the queue")
}

/// The first request the peer received whose activity is of this type, after one drain, with its
/// index so the signature can be verified the way a peer verifies it.
async fn delivered(peer: &Peer, kind: &str) -> (usize, Value) {
    drain().await;
    match (0..peer.count()).find(|i| peer.body(*i)["type"] == kind) {
        Some(i) => (i, peer.body(i)),
        None => panic!(
            "no {kind} delivered; the peer received {} request(s)",
            peer.count()
        ),
    }
}

/// The remote follower becomes a follower of the author as well, so the reply paths — which fan out
/// to the author's followers, not the community's — have somebody to reach.
async fn follow_the_author(pool: &PgPool, s: &Stage) {
    let author_id: i64 = sqlx::query_scalar(r#"SELECT id FROM "user" WHERE user_name = $1"#)
        .bind(&s.author)
        .fetch_one(pool)
        .await
        .expect("find the author");
    sqlx::query("INSERT INTO user_follower (user_id, follower_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(author_id)
        .bind(s.follower_id)
        .execute(pool)
        .await
        .expect("make the remote user a follower of the author");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edited_post_reaches_the_communities_remote_followers() {
    let pool = pool().await;
    let peer = Peer::start(42).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_upd").await;

    // The stage's own Create is in the queue: drain it so the assertions below are about the edit,
    // and so "one edit, one delivery" is a statement about the edit rather than about the total.
    drain().await;

    let resp = client
        .post(&format!("{}/api/posts/{}", base_url(), s.post_id))
        .header("Authorization", format!("Bearer {}", s.token))
        .json(&json!({"title": "edited after delivery", "body": "after the change"}))
        .send()
        .await
        .expect("edit failed");
    assert!(
        resp.status().is_success(),
        "edit failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let queued = queued_for(&pool, &peer.inbox).await;
    assert_eq!(queued.len(), 1, "one edit, one delivery: {queued:?}");
    assert_eq!(queued[0].1.as_deref(), Some("Update"));
    assert_eq!(
        queued[0].0.as_deref(),
        Some(s.author_actor.as_str()),
        "an edited post is the author's activity — the community announced the original"
    );

    let (i, update) = delivered(&peer, "Update").await;
    assert_eq!(update["object"]["type"], "Page");
    assert_eq!(
        update["object"]["id"],
        format!("https://localhost/post/{}", s.post_id),
        "the Update must name the id the Create carried, or a peer keeps the old copy and gains a \
         second one"
    );
    assert!(
        update["object"].to_string().contains("after the change"),
        "the delivered document carries the edited text: {update}"
    );
    let key_id = verify_signature(&peer.request(i), &client)
        .await
        .expect("the Update must be signed so a peer can verify it");
    assert_eq!(
        key_id,
        format!("{}#main-key", s.author_actor),
        "and signed as the post's author"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_post_reaches_the_communities_remote_followers() {
    let pool = pool().await;
    let peer = Peer::start(43).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_del").await;

    // Drain the stage's own Create, so "one deletion, one delivery" is a statement about the
    // deletion rather than about the total left in the queue.
    drain().await;

    let resp = client
        .delete(&format!("{}/api/posts/{}", base_url(), s.post_id))
        .header("Authorization", format!("Bearer {}", s.token))
        .send()
        .await
        .expect("delete failed");
    assert!(
        resp.status().is_success(),
        "delete failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let queued = queued_for(&pool, &peer.inbox).await;
    assert_eq!(queued.len(), 1, "one deletion, one delivery: {queued:?}");
    assert_eq!(queued[0].1.as_deref(), Some("Delete"));

    let (i, delete) = delivered(&peer, "Delete").await;
    assert_eq!(
        delete["object"],
        format!("https://localhost/post/{}", s.post_id),
        "the Delete names the id the peer holds, not an internal one"
    );
    assert_eq!(
        delete["actor"], s.author_actor,
        "the author removes their own post"
    );
    verify_signature(&peer.request(i), &client)
        .await
        .expect("the Delete must be signed too");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edited_reply_reaches_the_authors_remote_followers() {
    let pool = pool().await;
    let peer = Peer::start(44).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_rep").await;
    follow_the_author(&pool, &s).await;

    let resp = client
        .post(&format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {}", s.token))
        .json(&json!({"post_id": s.post_id, "body": "a reply before the edit"}))
        .send()
        .await
        .expect("comment failed");
    assert!(resp.status().is_success(), "comment failed: {}", resp.status());
    let reply_id = resp.json::<Value>().await.unwrap()["id"].as_i64().unwrap();

    // The create went out too; drain it away so the assertions below are about the edit alone.
    drain().await;

    let resp = client
        .post(&format!("{}/api/comments/{}", base_url(), reply_id))
        .header("Authorization", format!("Bearer {}", s.token))
        .json(&json!({"body": "a reply after the edit"}))
        .send()
        .await
        .expect("edit failed");
    assert!(
        resp.status().is_success(),
        "edit failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let (i, update) = delivered(&peer, "Update").await;
    assert_eq!(
        update["object"]["id"],
        format!("https://localhost/comment/{reply_id}"),
        "the Note keeps the id its Create carried"
    );
    assert!(
        update["object"].to_string().contains("after the edit"),
        "the delivered Note carries the edited text: {update}"
    );
    let key_id = verify_signature(&peer.request(i), &client)
        .await
        .expect("the Update must be signed");
    assert_eq!(key_id, format!("{}#main-key", s.author_actor));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_reply_reaches_the_authors_remote_followers() {
    let pool = pool().await;
    let peer = Peer::start(45).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_repdel").await;
    follow_the_author(&pool, &s).await;

    let resp = client
        .post(&format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {}", s.token))
        .json(&json!({"post_id": s.post_id, "body": "a reply to remove"}))
        .send()
        .await
        .expect("comment failed");
    assert!(resp.status().is_success(), "comment failed: {}", resp.status());
    let reply_id = resp.json::<Value>().await.unwrap()["id"].as_i64().unwrap();
    drain().await;

    let resp = client
        .delete(&format!("{}/api/comments/{}", base_url(), reply_id))
        .header("Authorization", format!("Bearer {}", s.token))
        .send()
        .await
        .expect("delete failed");
    assert!(resp.status().is_success(), "delete failed: {}", resp.status());

    let (_, delete) = delivered(&peer, "Delete").await;
    assert_eq!(
        delete["object"],
        format!("https://localhost/comment/{reply_id}"),
        "the Note's own id, so a peer removes the reply it holds"
    );
    assert_eq!(delete["actor"], s.author_actor);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edited_community_reaches_its_remote_followers_signed_as_itself() {
    let pool = pool().await;
    let peer = Peer::start(46).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_cedit").await;

    let resp = client
        .post(&format!("{}/api/communities/{}", base_url(), s.community_id))
        .header("Authorization", format!("Bearer {}", s.token))
        .json(&json!({"title": "renamed after the mirror"}))
        .send()
        .await
        .expect("community edit failed");
    assert!(
        resp.status().is_success(),
        "community edit failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let (i, update) = delivered(&peer, "Update").await;
    assert_eq!(update["object"]["type"], "Group");
    assert_eq!(
        update["object"]["id"], s.community_actor,
        "the Group document keeps the id its followers hold it under"
    );
    assert_eq!(update["object"]["name"], "renamed after the mirror");
    let key_id = verify_signature(&peer.request(i), &client)
        .await
        .expect("an edited community must be signed");
    assert_eq!(
        key_id,
        format!("{}#main-key", s.community_actor),
        "and signed as the community itself — the actor a peer follows"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_community_tells_its_remote_followers() {
    let pool = pool().await;
    let peer = Peer::start(47).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_cdel").await;

    let resp = client
        .delete(&format!("{}/api/communities/{}", base_url(), s.community_id))
        .header("Authorization", format!("Bearer {}", s.token))
        .send()
        .await
        .expect("community delete failed");
    assert!(
        resp.status().is_success(),
        "community delete failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let (_, delete) = delivered(&peer, "Delete").await;
    assert_eq!(
        delete["object"], s.community_actor,
        "the Delete names the community by the id its followers hold"
    );
    assert_eq!(delete["actor"], s.community_actor);
}

// ---------------------------------------------------------------------------
// 16. A lock a moderator applies here
// ---------------------------------------------------------------------------
//
// Upstream has no outbound `Lock` at all — its `Lock` handling is inbound Lemmy interop — so the
// question this pass had to answer was what a *local* lock should send. The answer is an `Update`
// of the document the peer already holds: this port's Page publishes `commentsEnabled` and its
// Note publishes `repliesEnabled`, so the state was already in the document and only the delivery
// was missing. What these tests assert is that the peer learns the new state — and, for a reply,
// that it learns about *every* Note the local effect closed, because the port closes a branch.

/// Post a reply through the API and return its id. `parent` makes it a child of that reply.
async fn post_comment(
    client: &reqwest::Client,
    s: &Stage,
    parent: Option<i64>,
    body_text: &str,
) -> i64 {
    let mut payload = json!({"post_id": s.post_id, "body": body_text});
    if let Some(parent_id) = parent {
        payload["parent_id"] = json!(parent_id);
    }
    let resp = client
        .post(&format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {}", s.token))
        .json(&payload)
        .send()
        .await
        .expect("comment failed");
    assert!(
        resp.status().is_success(),
        "comment failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    resp.json::<Value>().await.unwrap()["id"].as_i64().unwrap()
}

/// Every request the peer received whose activity is of this type.
async fn delivered_all(peer: &Peer, kind: &str) -> Vec<Value> {
    drain().await;
    (0..peer.count())
        .map(|i| peer.body(i))
        .filter(|body| body["type"] == kind)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_locked_post_reaches_the_communities_remote_followers() {
    let pool = pool().await;
    let peer = Peer::start(48).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_lock").await;
    drain().await;

    let resp = client
        .post(&format!("{}/api/posts/{}/lock/lock", base_url(), s.post_id))
        .header("Authorization", format!("Bearer {}", s.token))
        .send()
        .await
        .expect("lock failed");
    assert!(
        resp.status().is_success(),
        "lock failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let (i, update) = delivered(&peer, "Update").await;
    assert_eq!(
        update["object"]["id"],
        format!("https://localhost/post/{}", s.post_id),
        "the Page keeps the id the Create carried"
    );
    assert_eq!(
        update["object"]["commentsEnabled"], false,
        "a peer replacing the Page must see the lock: {update}"
    );
    let key_id = verify_signature(&peer.request(i), &client)
        .await
        .expect("the Update must be signed");
    assert_eq!(key_id, format!("{}#main-key", s.author_actor));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unlocked_post_carries_the_open_state_back() {
    let pool = pool().await;
    let peer = Peer::start(49).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_unlock").await;

    for mode in ["lock", "unlock"] {
        let resp = client
            .post(&format!("{}/api/posts/{}/lock/{mode}", base_url(), s.post_id))
            .header("Authorization", format!("Bearer {}", s.token))
            .send()
            .await
            .expect("the lock route failed");
        assert!(resp.status().is_success(), "{mode} failed: {}", resp.status());
        drain().await;
    }

    // The second announcement is the one that matters: an implementation that reported the state
    // it wrote would pass the lock case alone, and this is the case that separates them.
    let updates = delivered_all(&peer, "Update").await;
    assert_eq!(updates.len(), 2, "one announcement per change: {updates:?}");
    assert_eq!(updates[0]["object"]["commentsEnabled"], false);
    assert_eq!(
        updates[1]["object"]["commentsEnabled"], true,
        "unlocking tells the peer the replies are open again: {}",
        updates[1]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_locked_reply_announces_the_whole_branch_it_closed() {
    let pool = pool().await;
    let peer = Peer::start(50).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_rlock").await;

    let parent_id = post_comment(&client, &s, None, "the branch's top").await;
    let child_id = post_comment(&client, &s, Some(parent_id), "a reply under it").await;
    // A reply's `Create` fans out to its *author's* followers, not the community's (Round 64's
    // rule, and the reason a reply edit reaches a different set than a post edit). The peer has to
    // hold the Notes before it can be told they closed.
    follow_the_author(&pool, &s).await;
    drain().await;

    let resp = client
        .post(&format!("{}/api/comments/{}/lock/lock", base_url(), parent_id))
        .header("Authorization", format!("Bearer {}", s.token))
        .send()
        .await
        .expect("lock failed");
    assert!(
        resp.status().is_success(),
        "lock failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let updates = delivered_all(&peer, "Update").await;
    for (what, id) in [
        ("the reply the moderator locked", parent_id),
        ("the reply under it, which the branch rule closed too", child_id),
    ] {
        let note = updates
            .iter()
            .find(|body| body["object"]["id"] == format!("https://localhost/comment/{id}"))
            .unwrap_or_else(|| {
                panic!(
                    "no Update carried {what} ({id}); the peer received {} Update(s): {updates:?}",
                    updates.len()
                )
            });
        assert_eq!(
            note["object"]["type"], "Note",
            "{what} arrives as the Note the Create carried"
        );
        assert_eq!(
            note["object"]["repliesEnabled"], false,
            "{what} arrives closed — otherwise \"locked\" means one thing here and another on \
             every mirror"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_alpha_lock_surface_announces_it_too() {
    let pool = pool().await;
    let peer = Peer::start(51).await;
    let client = reqwest::Client::new();
    let s = stage(&client, &pool, &peer, "t0out_alock").await;
    drain().await;

    // The alpha surface toggles rather than taking a mode, and the stage's post starts open, so
    // this click closes it. It is a separate door onto the same action: until this pass it wrote
    // the column itself, logged nothing and told nobody.
    let resp = client
        .post(&format!("{}/api/alpha/post/lock", base_url()))
        .header("Authorization", format!("Bearer {}", s.token))
        .json(&json!({"post_id": s.post_id}))
        .send()
        .await
        .expect("alpha lock failed");
    assert!(
        resp.status().is_success(),
        "alpha lock failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let updates = delivered_all(&peer, "Update").await;
    assert_eq!(
        updates.len(),
        1,
        "the alpha door announces as the community door does: {updates:?}"
    );
    assert_eq!(updates[0]["object"]["commentsEnabled"], false);
}
