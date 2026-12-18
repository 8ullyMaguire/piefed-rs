//! Outbound ActivityPub delivery queue.
//!
//! Local activity handlers (post create, comment create, votes, follows) call
//! [`enqueue_activity`], which stores the activity's body, the target inbox and
//! the actor that will sign it. [`drain_send_queue`] then signs each request
//! **at send time** and posts it, applying upstream's retry policy.
//!
//! # Why the row does not store a signature
//!
//! pyfedi keeps the actor's key on the queue row and signs inside
//! `post_request` — at *send* time (`app/activitypub/signature.py:104-115`).
//! This port used to sign at enqueue and store the finished headers, which
//! cannot work: every receiver enforces a window on the signed `Date` (this
//! port's own verifier refuses anything more than an hour old; so does
//! Mastodon), and a row waits exactly when delivery is failing. A request
//! enqueued and drained an hour later carried a signature no peer would accept,
//! and the drain re-sent it forever.
//!
//! Keys are looked up from `ap_key` by the actor being signed as, so no private
//! key is stored in a queue table (upstream's row holds the PEM in plain text).
//!
//! # Retry policy (pyfedi's, ported)
//!
//! * `max_retries` 40 per row (`app/models.py:4251`).
//! * Only **429 and >= 500** are re-queued, with
//!   `backoff = min(60 * 2**retries, 15360)` seconds — upstream passes the
//!   incremented attempt count in, so the first failure waits 120 s
//!   (`app/cli.py:990` → `app/activitypub/signature.py:159-160`).
//! * **410 and 418** mean the instance is gone for good: it is marked
//!   `gone_forever` and every queued activity for that domain is dropped
//!   (`signature.py:128-132`). A dormant instance's rows are left alone
//!   (`app/cli.py:986-993`).
//! * Any other status is permanent and dropped — upstream does not re-queue it.
//! * Sent rows are removed after a week (`app/shared/tasks/maintenance.py:61`).
//!
//! One deliberate divergence, argued where it lives: a **transport error**
//! (connection refused, DNS, timeout) is retried here, where upstream maps the
//! exception to a 404 and drops the activity, relying on the celery task it
//! dispatched to notice. There is no task-level retry in this build.
//!
//! # What the drain will not do
//!
//! * **It does not post to this instance** ([`is_self_target`]). An activity
//!   about a local object is already applied here; upstream never sends one to
//!   itself either (for a local community it announces to the communities'
//!   *following instances* — `app/shared/tasks/notes.py:203-229`). Rows already
//!   queued at our own domain are finished on sight rather than retried.
//! * **It signs the bytes it sends.** The signature covers `Content-Type`, so
//!   the request must carry exactly the value that was signed: a client that
//!   sets its own content type (reqwest's `.json()`) makes every delivery
//!   unverifiable at the receiving end while looking healthy here. Serialise
//!   once, sign those bytes, send those bytes.
//! * **A drain that did nothing says so.** [`DrainOutcome::skipped`] separates
//!   "another drain held the lock" from "the queue was empty"; both used to be
//!   all-zero counters, which is the same payload for two different facts.

use axum::{extract::State, Json};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{AppError, AppResult};
use crate::http_signature;

/// pyfedi's per-row attempt cap (`app/models.py:4251`).
pub const DEFAULT_MAX_RETRIES: i32 = 40;
/// pyfedi's backoff cap: `min(60 * 2**retries, 15360)` — four hours.
pub const MAX_BACKOFF_SECONDS: i64 = 15360;
/// Upstream keeps queue rows for a week (`app/shared/tasks/maintenance.py:61`).
pub const SENT_RETENTION_DAYS: i32 = 7;

/// One drain at a time. Upstream takes a redis lock for the same reason
/// (`app/cli.py:967-968`): the interval task and `GET /admin/drain-send-queue`
/// can otherwise run together and deliver the same activity twice. This guards
/// one process — which is how this build runs — and a second process would need
/// the database-level lock upstream's redis lock stands in for.
static DRAIN_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// What a drain needs from a queue row. Deliberately not the whole table: a
/// field nobody reads is a field nobody checks.
#[derive(Debug, sqlx::FromRow)]
pub struct SendQueueRow {
    pub id: i64,
    pub payload: Option<Value>,
    pub retries: i32,
    pub max_retries: i32,
    pub actor_url: Option<String>,
    pub destination_domain: Option<String>,
}

/// What one drain did. `attempted` counts requests actually sent; the rest
/// classify their fate, so a drain that delivered nothing can still say why.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DrainOutcome {
    /// True when this call did nothing because another drain held the lock. Without
    /// it, "skipped" and "the queue was empty" are the same payload — `attempted: 0`
    /// — and a caller cannot tell a maintenance tick that ran from one that was
    /// elbowed aside (measured: a test's drain returned all-zero and the row it
    /// queued was never attempted, which read as a delivery bug).
    pub skipped: bool,
    pub attempted: i64,
    pub sent: i64,
    pub retried: i64,
    pub dropped: i64,
    pub deferred: i64,
}

/// pyfedi's exponential backoff. Upstream passes the *incremented* attempt
/// count into `send_post_request`, so the first failure waits 120 s, not 60
/// (`app/cli.py:990` → `app/activitypub/signature.py:159`).
pub fn backoff_seconds(retries_after_increment: i32) -> i64 {
    let shift = retries_after_increment.clamp(1, 20) as u32;
    (60i64.saturating_mul(1i64 << shift)).min(MAX_BACKOFF_SECONDS)
}

/// The bare domain of a URL — no scheme, no port, lowercased — which is the form
/// `instance.domain` stores and therefore the form a lookup must use. A
/// published URL carries a port when the instance is not proxied, and comparing
/// that against `domain` matches nothing.
pub fn domain_of(url: &str) -> String {
    let after_scheme = match url.split_once("://") {
        Some((_, rest)) => rest,
        None => url,
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    host_port.split(':').next().unwrap_or("").to_lowercase()
}

/// Whether a destination is this instance itself.
///
/// An activity about a local object must not be federated to ourselves. Upstream
/// never posts to itself: for a local community it announces to the communities'
/// *following instances*, and for a remote one it posts to the remote inbox
/// (`app/shared/tasks/notes.py:203-229`). This port enqueued to local actors' own
/// published inbox URLs, so every local vote and every local community member
/// became a request to `https://<our domain>/u/<name>/inbox` — which, on a host
/// whose public URL is not reachable from itself (or is simply wrong), fails and
/// retries forever.
///
/// The comparison uses `stored_domain()` — the lookup key, no port — because that is
/// the form the actor URLs are built from.
pub fn is_self_target(url: &str) -> bool {
    let domain = domain_of(url);
    !domain.is_empty() && domain == crate::config::stored_domain().to_lowercase()
}

/// Enqueue an outbound activity for delivery.
///
/// `actor_url` is the actor whose key will sign it — the activity's own
/// `actor`. An empty string enqueues an unsigned request, which a real peer
/// refuses (this port's own inbox answers 400 "No signature header present"),
/// so it exists only for fixtures.
pub async fn enqueue_activity(
    pool: &PgPool,
    url: &str,
    activity: &Value,
    actor_url: &str,
) -> AppResult<i64> {
    // A host that does not federate has nothing to deliver: refusing the
    // documents (see `federation`) while still posting activities to a peer
    // would publish its URLs outbound — the same leak with the arrow reversed.
    // One choke point, because every enqueue in the crate comes through here;
    // the id is `0`, which callers treat as "nothing queued" (they log it).
    if !crate::federation::declared() {
        return Ok(0);
    }
    let payload = json!({
        "url": url,
        "body": activity,
    });
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .map(activity_id_to_bigint);

    let row: (i64,) = sqlx::query_as(
        r#"
        INSERT INTO send_queue (activity_id, payload, created_at, sent,
                                destination_domain, actor_url, retries, max_retries,
                                send_after)
        VALUES ($1, $2, NOW(), FALSE, $3, NULLIF($4, ''), 0, $5, NOW())
        RETURNING id
        "#,
    )
    .bind(activity_id)
    .bind(&payload)
    .bind(domain_of(url))
    .bind(actor_url)
    .bind(DEFAULT_MAX_RETRIES)
    .fetch_one(pool)
    .await?;

    Ok(row.0)
}

/// Stable numeric hash of an activity id URL (fits in BIGINT).
/// Used because the schema's `send_queue.activity_id` column is BIGINT.
pub fn activity_id_to_bigint(activity_id: &str) -> i64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in activity_id.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    // XOR with the length to reduce collisions for short ids
    h ^= activity_id.len() as u64;
    h as i64
}

/// reqwest's `Display` is `error sending request for url (…)` — the same sentence
/// for a refused connection, a DNS failure and a reset mid-response. The cause is in
/// the source chain, so log that too; without it a delivery failure is unactionable.
fn describe_error(e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(e);
    while let Some(cause) = source {
        text.push_str(" <- ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// Mark a row finished for good. `reason` records *why* it was dropped; a
/// successful send passes `None`.
async fn finish(pool: &PgPool, id: i64, reason: Option<&str>) -> AppResult<()> {
    sqlx::query(
        "UPDATE send_queue SET sent = TRUE, retry_reason = $2, last_attempt_at = NOW() WHERE id = $1",
    )
    .bind(id)
    .bind(reason)
    .execute(pool)
    .await?;
    Ok(())
}

/// Leave a row unsent, due again after upstream's backoff.
async fn defer_retry(pool: &PgPool, row: &SendQueueRow, reason: &str) -> AppResult<i64> {
    let next = row.retries + 1;
    let delay = backoff_seconds(next);
    sqlx::query(
        r#"
        UPDATE send_queue
           SET retries = $2, retry_reason = $3, last_attempt_at = NOW(),
               send_after = NOW() + make_interval(secs => $4)
         WHERE id = $1
        "#,
    )
    .bind(row.id)
    .bind(next)
    .bind(reason)
    .bind(delay as f64)
    .execute(pool)
    .await?;
    Ok(delay)
}

/// Drop every unsent activity queued for one domain (upstream's 410/418 rule).
async fn drop_domain_queue(pool: &PgPool, domain: &str, reason: &str) -> AppResult<i64> {
    let affected = sqlx::query(
        r#"
        UPDATE send_queue
           SET sent = TRUE, retry_reason = $2, last_attempt_at = NOW()
         WHERE sent = FALSE AND destination_domain = $1
        "#,
    )
    .bind(domain)
    .bind(reason)
    .execute(pool)
    .await?
    .rows_affected() as i64;
    Ok(affected)
}

/// What this instance knows about a destination (`Instance.online()` upstream,
/// `app/models.py:123-124`).
#[derive(Debug, PartialEq, Eq)]
enum InstanceState {
    Online,
    Dormant,
    GoneForever,
    Unknown,
}

async fn instance_state(pool: &PgPool, domain: &str) -> AppResult<InstanceState> {
    let row: Option<(bool, bool)> = sqlx::query_as(
        "SELECT COALESCE(dormant, FALSE), COALESCE(gone_forever, FALSE) \
         FROM instance WHERE domain = $1",
    )
    .bind(domain)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        None => InstanceState::Unknown,
        Some((_, true)) => InstanceState::GoneForever,
        Some((true, false)) => InstanceState::Dormant,
        Some((false, false)) => InstanceState::Online,
    })
}

/// Sign a request as `actor_url`, using the key `ap_key` holds for it.
/// `Err(reason)` is a row that cannot be signed at all — a missing key never
/// heals itself, so it is recorded as a drop rather than retried forever.
async fn sign_for_actor(
    pool: &PgPool,
    actor_url: &str,
    url: &str,
    body_bytes: &[u8],
) -> AppResult<Result<HashMap<String, String>, String>> {
    let key: Option<String> =
        sqlx::query_scalar("SELECT private_key FROM ap_key WHERE actor_url = $1")
            .bind(actor_url)
            .fetch_optional(pool)
            .await?;
    let Some(key) = key.filter(|k| !k.is_empty()) else {
        return Ok(Err(format!("no signing key in ap_key for actor {actor_url}")));
    };
    match http_signature::sign_request(
        "POST",
        url,
        Some(body_bytes),
        &key,
        &format!("{}#main-key", actor_url),
    ) {
        Ok(headers) => Ok(Ok(headers)),
        Err(e) => Ok(Err(format!("cannot sign as {actor_url}: {e}"))),
    }
}

/// Drain the queue: deliver every unsent row whose `send_after` has passed.
pub async fn drain_send_queue(pool: &PgPool) -> AppResult<DrainOutcome> {
    if DRAIN_IN_FLIGHT
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        tracing::info!("send_queue: a drain is already running; skipping this one");
        return Ok(DrainOutcome {
            skipped: true,
            ..Default::default()
        });
    }
    let outcome = drain_locked(pool).await;
    DRAIN_IN_FLIGHT.store(false, Ordering::SeqCst);
    outcome
}

async fn drain_locked(pool: &PgPool) -> AppResult<DrainOutcome> {
    let rows = sqlx::query_as::<_, SendQueueRow>(
        r#"
        SELECT id, payload, retries, max_retries, actor_url, destination_domain
        FROM send_queue
        WHERE sent = FALSE AND send_after <= NOW()
        ORDER BY id
        LIMIT 500
        "#,
    )
    .fetch_all(pool)
    .await?;

    // Upstream 930d1ae3's batch: read the instance state tables into sorted
    // lists once per drain instead of per queued row. online_domains is exactly
    // `dormant = false AND gone_forever = false`; anything absent from it that
    // exists in gone_forever_domains is dropped, and drowsy/unknown domains are
    // left for the next drain (unknown stays sendable here for the port's
    // absence-tolerant enqueue paths, as before).
    let online_domains: std::collections::HashSet<String> = sqlx::query_scalar(
        r#"SELECT domain FROM instance
           WHERE COALESCE(dormant, FALSE) = FALSE AND COALESCE(gone_forever, FALSE) = FALSE
           ORDER BY domain"#,
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();
    let gone_domains: std::collections::HashSet<String> = sqlx::query_scalar(
        r#"SELECT domain FROM instance WHERE COALESCE(gone_forever, FALSE) = TRUE ORDER BY domain"#,
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();
    let known_domains: std::collections::HashSet<String> = sqlx::query_scalar(
        "SELECT domain FROM instance ORDER BY domain",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| AppError::Internal(anyhow::anyhow!("HTTP client: {}", e)))?;

    let mut out = DrainOutcome::default();
    for row in rows {
        let url = row
            .payload
            .as_ref()
            .and_then(|p| p.get("url"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let Some(body) = row.payload.as_ref().and_then(|p| p.get("body")).cloned() else {
            finish(pool, row.id, Some("no payload")).await?;
            out.dropped += 1;
            continue;
        };
        if url.is_empty() {
            finish(pool, row.id, Some("empty target url")).await?;
            out.dropped += 1;
            continue;
        }

        let domain = row
            .destination_domain
            .clone()
            .unwrap_or_else(|| domain_of(&url));

        // Rows aimed at this instance are the residue of the self-delivery bug:
        // no handler would create them now, and they can never succeed. Finish them
        // rather than retrying a request to ourselves until the retry cap.
        if is_self_target(&url) {
            finish(pool, row.id, Some("destination is this instance")).await?;
            out.dropped += 1;
            continue;
        }

        // Upstream's instance gate (`app/cli.py:986-993`), batched. A domain
        // with no instance row is *unknown* here rather than gone-for-ever:
        // upstream can treat absence as permanent because its actor fetch
        // creates the row first, while this port's enqueue paths do not
        // guarantee it, and dropping on absence would lose activities with no
        // error anywhere.
        if gone_domains.contains(&domain) {
            finish(pool, row.id, Some("destination instance is marked gone forever")).await?;
            out.dropped += 1;
            continue;
        }
        if known_domains.contains(&domain) && !online_domains.contains(&domain) {
            // Dormant: left unsent and not attempted — upstream waits for it to wake.
            out.deferred += 1;
            continue;
        }

        if row.retries > row.max_retries {
            let reason = format!(
                "gave up after {} attempts (max_retries {})",
                row.retries, row.max_retries
            );
            finish(pool, row.id, Some(&reason)).await?;
            out.dropped += 1;
            continue;
        }

        let body_bytes = serde_json::to_vec(&body)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Serialize activity: {}", e)))?;
        let headers = match row.actor_url.as_deref().filter(|a| !a.is_empty()) {
            Some(actor) => match sign_for_actor(pool, actor, &url, &body_bytes).await? {
                Ok(h) => h,
                Err(reason) => {
                    finish(pool, row.id, Some(&reason)).await?;
                    out.dropped += 1;
                    continue;
                }
            },
            None => HashMap::new(),
        };

        // The bytes that are signed are the bytes that are sent: serialise once,
        // sign those bytes, send those bytes.
        //
        // `.json(&body)` cannot be used here, and using it is what this queue did
        // first: it sets its own `content-type: application/json` while the
        // signature covers `application/activity+json`, so the signature named a
        // header value the request did not carry — measured, a peer's verifier
        // rejected every single delivery (`the signature did not verify against
        // the key … publishes`) and the request went out with two content-type
        // headers. Nothing had ever verifies an outbound signature before, so a
        // queue that delivered nothing that could be accepted looked healthy.
        let mut request = client.post(&url).body(body_bytes);
        for (name, value) in &headers {
            request = request.header(name.as_str(), value.as_str());
        }

        out.attempted += 1;
        match request.send().await {
            Ok(resp) => {
                let status = resp.status();
                let code = status.as_u16();
                if status.is_success() || code == 202 {
                    finish(pool, row.id, None).await?;
                    out.sent += 1;
                } else if code == 410 || code == 418 {
                    sqlx::query("UPDATE instance SET gone_forever = TRUE WHERE domain = $1")
                        .bind(&domain)
                        .execute(pool)
                        .await?;
                    let dropped = drop_domain_queue(
                        pool,
                        &domain,
                        &format!("destination answered {}: never send again", code),
                    )
                    .await?;
                    out.dropped += dropped;
                    tracing::warn!(
                        "send_queue: {domain} answered {code}; marked gone_forever, dropped {dropped} queued activities"
                    );
                } else if code == 429 || code >= 500 {
                    let reason = format!("{code} from {url}");
                    let delay = defer_retry(pool, &row, &reason).await?;
                    out.retried += 1;
                    tracing::warn!("send_queue row {} -> {url}: {code}, retrying in {delay}s", row.id);
                } else {
                    let reason = format!("{code} from {url} (not retryable)");
                    finish(pool, row.id, Some(&reason)).await?;
                    out.dropped += 1;
                    tracing::warn!("send_queue row {} -> {url}: {code}, dropped", row.id);
                }
            }
            Err(e) => {
                let reason = format!("transport error: {}", describe_error(&e));
                let delay = defer_retry(pool, &row, &reason).await?;
                out.retried += 1;
                tracing::warn!(
                    "send_queue row {} -> {url}: {}, retrying in {delay}s",
                    row.id,
                    describe_error(&e)
                );
            }
        }
    }

    Ok(out)
}

/// Remove delivered rows once they are a week old (upstream's retention).
///
/// Only `sent` rows: upstream deletes by age alone because it removes a row as
/// soon as it is processed, but here an unsent row is *pending work*, and
/// deleting it by age would discard an activity that is still waiting for a
/// dormant instance to come back.
pub async fn cleanup_sent_rows(pool: &PgPool) -> AppResult<i64> {
    let affected = sqlx::query(
        "DELETE FROM send_queue WHERE sent = TRUE \
         AND created_at < NOW() - make_interval(days => $1)",
    )
    .bind(SENT_RETENTION_DAYS)
    .execute(pool)
    .await?
    .rows_affected() as i64;
    Ok(affected)
}

/// Count unsent rows in the send queue.
pub async fn unsent_count(pool: &PgPool) -> AppResult<i64> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM send_queue WHERE sent = FALSE")
        .fetch_one(pool)
        .await?;
    Ok(count)
}

/// Count unsent rows that are due now, i.e. what the next drain will attempt.
pub async fn due_count(pool: &PgPool) -> AppResult<i64> {
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM send_queue WHERE sent = FALSE AND send_after <= NOW()",
    )
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// GET /admin/drain-send-queue — drain and report what happened.
pub async fn drain_route(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let outcome = drain_send_queue(&pool).await?;
    // The interval tick does both, so the endpoint does both — otherwise the
    // retention rule is unreachable from any HTTP surface and untestable.
    let cleaned = cleanup_sent_rows(&pool).await?;
    let remaining = unsent_count(&pool).await?;
    Ok(Json(json!({
        "skipped": outcome.skipped,
        "sent": outcome.sent,
        "attempted": outcome.attempted,
        "retried": outcome.retried,
        "dropped": outcome.dropped,
        "deferred": outcome.deferred,
        "cleaned": cleaned,
        "remaining": remaining
    })))
}

/// GET /admin/send-queue — inspect the queue.
pub async fn queue_status_route(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let remaining = unsent_count(&pool).await?;
    let due = due_count(&pool).await?;
    Ok(Json(json!({
        "unsent": remaining,
        "due": due
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_activity_id_hash_is_stable() {
        let id = "https://example.com/activities/create/abc123";
        let a = activity_id_to_bigint(id);
        let b = activity_id_to_bigint(id);
        assert_eq!(a, b);
        let other = activity_id_to_bigint("https://example.com/activities/create/abc124");
        assert_ne!(a, other);
        // Fits in BIGINT
        assert!(a >= i64::MIN && a <= i64::MAX);
    }

    #[test]
    fn test_activity_id_hash_deterministic() {
        assert_eq!(
            activity_id_to_bigint("https://a/x"),
            activity_id_to_bigint("https://a/x")
        );
    }

    /// The form `instance.domain` stores: no port, no scheme, lowercased.
    #[test]
    fn test_domain_of_strips_port_and_scheme() {
        assert_eq!(domain_of("https://mastodon.social/inbox"), "mastodon.social");
        assert_eq!(domain_of("http://localhost:8099/inbox"), "localhost");
        assert_eq!(domain_of("https://Example.COM:443/u/x/inbox"), "example.com");
        assert_eq!(domain_of("https://user:pw@host.example/inbox"), "host.example");
        assert_eq!(domain_of(""), "");
    }

    /// Upstream passes the incremented attempt count in, so the first failure
    /// waits 120 s and the sequence is 120, 240, 480 … capped at four hours
    /// (`app/cli.py:990` → `app/activitypub/signature.py:159-160`).
    #[test]
    fn test_backoff_matches_upstream_sequence() {
        assert_eq!(backoff_seconds(1), 120);
        assert_eq!(backoff_seconds(2), 240);
        assert_eq!(backoff_seconds(3), 480);
        assert_eq!(backoff_seconds(4), 960);
        assert_eq!(backoff_seconds(5), 1920);
        assert_eq!(backoff_seconds(6), 3840);
        assert_eq!(backoff_seconds(7), 7680);
        assert_eq!(backoff_seconds(8), MAX_BACKOFF_SECONDS);
        // …and it stays capped rather than overflowing.
        assert_eq!(backoff_seconds(9), MAX_BACKOFF_SECONDS);
        assert_eq!(backoff_seconds(40), MAX_BACKOFF_SECONDS);
        assert_eq!(backoff_seconds(i32::MAX), MAX_BACKOFF_SECONDS);
    }
}
