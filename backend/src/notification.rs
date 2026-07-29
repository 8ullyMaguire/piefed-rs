use axum::{extract::State, Json};
use serde::Serialize;
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize)]
pub struct NotificationResponse {
    pub id: String,
    pub notification_type: String,
    pub message: String,
    pub read: bool,
    pub link: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct NotificationRow {
    id: String,
    notification_type: String,
    message: String,
    read: bool,
    link: Option<String>,
    created_at: DateTime<Utc>,
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<NotificationResponse>>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    let notifications = sqlx::query_as::<_, NotificationRow>(
        r#"
        SELECT id, notification_type, message, read, link, created_at
        FROM notifications
        WHERE user_id = $1
        ORDER BY created_at DESC
        LIMIT 50
        "#
    )
    .bind(&user_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(notifications.into_iter().map(|n| NotificationResponse {
        id: n.id,
        notification_type: n.notification_type,
        message: n.message,
        read: n.read,
        link: n.link,
        created_at: n.created_at,
    }).collect()))
}

pub async fn mark_read(
    State(pool): State<PgPool>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    sqlx::query(
        r#"
        UPDATE notifications
        SET read = true
        WHERE id = $1
        "#
    )
    .bind(&id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok"})))
}

pub async fn mark_all_read(
    State(pool): State<PgPool>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    sqlx::query(
        r#"
        UPDATE notifications
        SET read = true
        WHERE user_id = $1 AND read = false
        "#
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok"})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_notification_response_serialize() {
        let resp = NotificationResponse {
            id: "1".to_string(),
            notification_type: "reply".to_string(),
            message: "Someone replied to your post".to_string(),
            read: false,
            link: Some("/post/123".to_string()),
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains(""notification_type":"reply""));
    }
}
