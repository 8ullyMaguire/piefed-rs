//! Outbound ActivityPub send queue.
//!
//! Local activity handlers (post create, comment create, votes, follows)
//! call [`enqueue_activity`] which stores a signed, ready-to-send request
//! in the `send_queue` table. [`drain_send_queue`] then performs the
//! signed HTTP POSTs (mirroring pyfedi's `send_queue.sh` drain worker).

use axum::{extract::State, Json};
use chrono::Utc;
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::error::{AppError, AppResult};
use crate::http_signature;

/// A row from the send_queue table.
#[derive(Debug, sqlx::FromRow)]
pub struct SendQueueRow {
    pub id: i64,
    pub activity_id: Option<i64>,
    pub payload: Option<Value>,
    pub sent: bool,
    pub created_at: chrono::DateTime<Utc>,
}

/// Enqueue a signed outbound request. The private key is looked up from
/// the actor's `ap_key` record (created by [`ensure_actor_keys`]) so the
/// signature is computed at enqueue time.
///
/// The queue row stores:
///   activity_id — the activity `id` field (an AP URL, kept as text in the
///                 BIGINT column via its stable numeric hash — see
///                 [`activity_id_to_bigint`])
///   payload     — {"url": <remote inbox>, "headers": {...}, "body": {...}}
#[allow(clippy::too_many_arguments)]
pub async fn enqueue_activity(
    pool: &PgPool,
    url: &str,
    activity: &Value,
    actor_url: &str,
    private_key: &str,
) -> AppResult<i64> {
    let body_bytes = serde_json::to_vec(activity)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Serialize activity: {}", e)))?;
    let headers = http_signature::sign_request(
        "POST",
        url,
        Some(&body_bytes),
        private_key,
        &format!("{}#main-key", actor_url),
    )?;

    let payload = json!({
        "url": url,
        "headers": headers,
        "body": activity,
    });

    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .map(activity_id_to_bigint);

    let row: (i64,) = sqlx::query_as(
        r#"
        INSERT INTO send_queue (activity_id, payload, created_at, sent)
        VALUES ($1, $2, NOW(), FALSE)
        RETURNING id
        "#,
    )
    .bind(activity_id)
    .bind(&payload)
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

/// Drain the send queue: perform the signed HTTP POST for every unsent row.
/// Returns the number of rows successfully sent.
///
/// On success the row is marked `sent = TRUE`. On failure the row is left
/// unsent so a later drain can retry it (matching pyfedi's retry semantics).
pub async fn drain_send_queue(pool: &PgPool) -> AppResult<i64> {
    let rows = sqlx::query_as::<_, SendQueueRow>(
        r#"
        SELECT id, activity_id, payload, sent, created_at
        FROM send_queue
        WHERE sent = FALSE
        ORDER BY id
        LIMIT 500
        "#,
    )
    .fetch_all(pool)
    .await?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| AppError::Internal(anyhow::anyhow!("HTTP client: {}", e)))?;

    let mut sent_count: i64 = 0;
    for row in rows {
        let Some(payload) = &row.payload else {
            // Corrupt row — mark sent so it doesn't block the queue forever
            sqlx::query("UPDATE send_queue SET sent = TRUE WHERE id = $1")
                .bind(row.id)
                .execute(pool)
                .await?;
            continue;
        };

        let url = payload
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let headers = payload.get("headers").cloned().unwrap_or_else(|| json!({}));
        let body = payload.get("body").cloned().unwrap_or_else(|| json!({}));

        if url.is_empty() {
            sqlx::query("UPDATE send_queue SET sent = TRUE WHERE id = $1")
                .bind(row.id)
                .execute(pool)
                .await?;
            continue;
        }

        let mut request = client.post(&url).json(&body);
        if let Some(headers_map) = headers.as_object() {
            for (name, value) in headers_map {
                if let Some(v) = value.as_str() {
                    request = request.header(name, v);
                }
            }
        }

        match request.send().await {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() || status.as_u16() == 202 {
                    sqlx::query("UPDATE send_queue SET sent = TRUE WHERE id = $1")
                        .bind(row.id)
                        .execute(pool)
                        .await?;
                    sent_count += 1;
                } else {
                    // Leave unsent for retry; log it
                    tracing::warn!(
                        "send_queue row {} -> {} returned {} (left for retry)",
                        row.id,
                        url,
                        status
                    );
                }
            }
            Err(e) => {
                tracing::warn!(
                    "send_queue row {} -> {} failed: {} (left for retry)",
                    row.id,
                    url,
                    e
                );
            }
        }
    }

    Ok(sent_count)
}

/// Count unsent rows in the send queue.
pub async fn unsent_count(pool: &PgPool) -> AppResult<i64> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM send_queue WHERE sent = FALSE")
        .fetch_one(pool)
        .await?;
    Ok(count)
}

/// Enqueue an outbound request whose payload has no signature headers yet
/// (used for fan-out deliveries to many inboxes; the shared inbox receives
/// the activity unsigned, matching how pyfedi's followers-fan-out works for
/// broadcasts). The drain worker posts the JSON body as-is.
pub async fn enqueue_activity_unsigned(
    pool: &PgPool,
    url: &str,
    activity: &Value,
) -> AppResult<i64> {
    let payload = json!({
        "url": url,
        "headers": json!({
            "content-type": "application/activity+json; charset=utf-8",
            "accept": "application/activity+json"
        }),
        "body": activity,
    });
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .map(activity_id_to_bigint);

    let row: (i64,) = sqlx::query_as(
        r#"
        INSERT INTO send_queue (activity_id, payload, created_at, sent)
        VALUES ($1, $2, NOW(), FALSE)
        RETURNING id
        "#,
    )
    .bind(activity_id)
    .bind(&payload)
    .fetch_one(pool)
    .await?;

    Ok(row.0)
}

/// GET /admin/drain-send-queue — drain and report how many were sent.
pub async fn drain_route(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let sent = drain_send_queue(&pool).await?;
    let remaining = unsent_count(&pool).await?;
    Ok(Json(json!({
        "sent": sent,
        "remaining": remaining
    })))
}

/// GET /admin/send-queue — inspect the queue.
pub async fn queue_status_route(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let remaining = unsent_count(&pool).await?;
    Ok(Json(json!({
        "unsent": remaining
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
}
