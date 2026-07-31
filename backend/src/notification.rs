use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};
use serde_json::Value as JsonValue;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ──────────────────────────── Request / Response types ─────────────────────

#[derive(Debug, Deserialize)]
pub struct NotificationListParams {
    /// Page number (1-based). Defaults to 1.
    pub page: Option<i64>,
    /// Items per page. Defaults to 50, max 100.
    pub per_page: Option<i64>,
    /// If true, only return unread notifications.
    pub unread_only: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct NotificationListResponse {
    pub notifications: Vec<NotificationResponse>,
    pub total: i64,
    pub unread_count: i64,
}

#[derive(Debug, Serialize)]
pub struct NotificationResponse {
    pub id: i64,
    pub title: Option<String>,
    pub url: Option<String>,
    pub read: bool,
    pub user_id: i64,
    pub author_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub notif_type: Option<i32>,
    pub subtype: Option<i32>,
    pub targets: Option<JsonValue>,
}

#[derive(Debug, Deserialize)]
pub struct NotificationPrefRequest {
    /// Notification type to toggle (integer code).
    pub notif_type: i32,
    /// Whether to enable this notification type.
    pub enabled: bool,
}

#[derive(Debug, Serialize)]
pub struct UnreadCountResponse {
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
}

// ──────────────────────── Internal helpers ─────────────────────────────────

/// Default items per page.
const DEFAULT_PER_PAGE: i64 = 50;
/// Maximum items per page.
const MAX_PER_PAGE: i64 = 100;

/// Clamp the per_page value to a sane range.
fn clamp_per_page(val: Option<i64>) -> i64 {
    match val {
        Some(v) if v > 0 => v.min(MAX_PER_PAGE),
        _ => DEFAULT_PER_PAGE,
    }
}

/// Return the offset for a given page number (1-based).
fn page_offset(page: i64, per_page: i64) -> i64 {
    ((page - 1).max(0)) * per_page
}

// ──────────────────────── Public route handlers ────────────────────────────

/// GET /api/notifications — List notifications for the authenticated user.
///
/// Query parameters:
///   * page      — 1-based page number (default 1)
///   * per_page  — items per page (default 50, max 100)
///   * unread_only — if true, only unread notifications are returned
///
/// Returns the paginated list along with total and unread counts.
pub async fn list_notifications(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<NotificationListParams>,
) -> AppResult<Json<NotificationListResponse>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = clamp_per_page(params.per_page);
    let offset = page_offset(page, per_page);
    let unread_only = params.unread_only.unwrap_or(false);

    // Count total matching rows
    let total: (i64,) = if unread_only {
        sqlx::query_as(
            "SELECT COUNT(*) FROM notification WHERE user_id = $1 AND read = FALSE",
        )
        .bind(auth.user_id)
        .fetch_one(&pool)
        .await?
    } else {
        sqlx::query_as(
            "SELECT COUNT(*) FROM notification WHERE user_id = $1",
        )
        .bind(auth.user_id)
        .fetch_one(&pool)
        .await?
    };

    // Count unread (always returned, even when filtering)
    let unread: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM notification WHERE user_id = $1 AND read = FALSE",
    )
    .bind(auth.user_id)
    .fetch_one(&pool)
    .await?;

    // Fetch page of notifications
    let rows: Vec<(i64, Option<String>, Option<String>, bool, i64, Option<i64>, DateTime<Utc>, Option<i32>, Option<i32>, Option<JsonValue>)> =
        if unread_only {
            sqlx::query_as(
                r#"
                SELECT id, title, url, read, user_id, author_id, created_at,
                       notif_type, subtype, targets
                FROM notification
                WHERE user_id = $1 AND read = FALSE
                ORDER BY created_at DESC
                LIMIT $2 OFFSET $3
                "#,
            )
            .bind(auth.user_id)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&pool)
            .await?
        } else {
            sqlx::query_as(
                r#"
                SELECT id, title, url, read, user_id, author_id, created_at,
                       notif_type, subtype, targets
                FROM notification
                WHERE user_id = $1
                ORDER BY created_at DESC
                LIMIT $2 OFFSET $3
                "#,
            )
            .bind(auth.user_id)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&pool)
            .await?
        };

    let notifications: Vec<NotificationResponse> = rows
        .into_iter()
        .map(|r| NotificationResponse {
            id: r.0,
            title: r.1,
            url: r.2,
            read: r.3,
            user_id: r.4,
            author_id: r.5,
            created_at: r.6,
            notif_type: r.7,
            subtype: r.8,
            targets: r.9,
        })
        .collect();

    Ok(Json(NotificationListResponse {
        notifications,
        total: total.0,
        unread_count: unread.0,
    }))
}

/// POST /api/notifications/:id/read — Mark a single notification as read.
///
/// Only updates notifications belonging to the authenticated user.
pub async fn mark_read(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(notif_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    let result = sqlx::query(
        r#"
        UPDATE notification
        SET read = TRUE
        WHERE id = $1 AND user_id = $2
        "#,
    )
    .bind(notif_id)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "Notification not found or not owned by you".into(),
        ));
    }

    Ok(Json(SuccessResponse { success: true }))
}

/// POST /api/notifications/read-all — Mark all unread notifications as read
/// for the authenticated user.
pub async fn mark_all_read(
    auth: AuthUser,
    State(pool): State<PgPool>,
) -> AppResult<Json<SuccessResponse>> {
    sqlx::query(
        r#"
        UPDATE notification
        SET read = TRUE
        WHERE user_id = $1 AND read = FALSE
        "#,
    )
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    Ok(Json(SuccessResponse { success: true }))
}

/// GET /api/notifications/unread-count — Return the count of unread
/// notifications for the authenticated user.
pub async fn unread_count(
    auth: AuthUser,
    State(pool): State<PgPool>,
) -> AppResult<Json<UnreadCountResponse>> {
    let row: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM notification WHERE user_id = $1 AND read = FALSE",
    )
    .bind(auth.user_id)
    .fetch_one(&pool)
    .await?;

    Ok(Json(UnreadCountResponse { count: row.0 }))
}

/// POST /api/notifications/preferences — Toggle a notification subscription.
///
/// Body: { notif_type: i32, enabled: bool }
///
/// When `enabled` is true, inserts a subscription row (if not already present)
/// for the given notification type. When false, deletes any existing
/// subscription row.
///
/// Uses the `notification_subscription` table. Only the `user_id` and
/// `notif_type` columns are populated for global preferences; community /
/// post / topic / feed columns are left NULL.
pub async fn update_preferences(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<NotificationPrefRequest>,
) -> AppResult<Json<SuccessResponse>> {
    if req.enabled {
        // Upsert: insert only if the subscription doesn't exist yet
        sqlx::query(
            r#"
            INSERT INTO notification_subscription (user_id, notif_type)
            VALUES ($1, $2)
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(auth.user_id)
        .bind(req.notif_type)
        .execute(&pool)
        .await?;
    } else {
        // Remove all subscriptions of this type for the user
        // (matches rows where community_id, post_id, topic_id, feed_id are NULL —
        //  i.e. global preferences only)
        sqlx::query(
            r#"
            DELETE FROM notification_subscription
            WHERE user_id = $1
              AND notif_type = $2
              AND community_id IS NULL
              AND post_id IS NULL
              AND topic_id IS NULL
              AND feed_id IS NULL
            "#,
        )
        .bind(auth.user_id)
        .bind(req.notif_type)
        .execute(&pool)
        .await?;
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ────────────────────────────── Tests ──────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clamp_per_page_defaults() {
        assert_eq!(clamp_per_page(None), 50);
        assert_eq!(clamp_per_page(Some(0)), 50);
        assert_eq!(clamp_per_page(Some(-5)), 50);
    }

    #[test]
    fn test_clamp_per_page_clamps() {
        assert_eq!(clamp_per_page(Some(25)), 25);
        assert_eq!(clamp_per_page(Some(50)), 50);
        assert_eq!(clamp_per_page(Some(200)), 100); // capped
    }

    #[test]
    fn test_page_offset() {
        assert_eq!(page_offset(1, 50), 0);
        assert_eq!(page_offset(2, 50), 50);
        assert_eq!(page_offset(3, 25), 50);
    }

    #[test]
    fn test_notification_response_serialize() {
        let resp = NotificationResponse {
            id: 1,
            title: Some("New reply".into()),
            url: Some("/post/42".into()),
            read: false,
            user_id: 10,
            author_id: Some(20),
            created_at: Utc::now(),
            notif_type: Some(0),
            subtype: Some(1),
            targets: None,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"id\":1"));
        assert!(json.contains("\"read\":false"));
    }

    #[test]
    fn test_pref_request_deserialize() {
        let json = r#"{"notif_type": 2, "enabled": true}"#;
        let req: NotificationPrefRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.notif_type, 2);
        assert!(req.enabled);
    }

    #[test]
    fn test_list_params_default() {
        let params = NotificationListParams {
            page: None,
            per_page: None,
            unread_only: None,
        };
        assert_eq!(params.page, None);
        assert_eq!(params.unread_only, None);
    }
}
