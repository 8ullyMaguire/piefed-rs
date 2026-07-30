use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct SchedulePostRequest {
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub community_id: String,
    pub scheduled_at: DateTime<Utc>,
    pub author_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ScheduledPostResponse {
    pub id: String,
    pub title: String,
    pub community_id: String,
    pub scheduled_at: DateTime<Utc>,
    pub status: String,
}

#[derive(Debug, sqlx::FromRow)]
struct ScheduledPostRow {
    id: String,
    title: String,
    community_id: String,
    scheduled_at: DateTime<Utc>,
    status: String,
}

pub async fn schedule(
    State(pool): State<PgPool>,
    Json(req): Json<SchedulePostRequest>,
) -> Result<Json<ScheduledPostResponse>, (axum::http::StatusCode, String)> {
    let author_id = req.author_id.clone().unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());

    let post = sqlx::query_as::<_, ScheduledPostRow>(
        r#"
        INSERT INTO scheduled_posts (title, body, url, community_id, author_id, scheduled_at)
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id, title, community_id, scheduled_at, 'pending' as status
        "#
    )
    .bind(&req.title)
    .bind(&req.body)
    .bind(&req.url)
    .bind(&req.community_id)
    .bind(&author_id)
    .bind(req.scheduled_at)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(ScheduledPostResponse {
        id: post.id,
        title: post.title,
        community_id: post.community_id,
        scheduled_at: post.scheduled_at,
        status: post.status,
    }))
}

pub async fn list_scheduled(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<ScheduledPostResponse>>, (axum::http::StatusCode, String)> {
    let author_id = "00000000-0000-0000-0000-000000000001".to_string();

    let posts = sqlx::query_as::<_, ScheduledPostRow>(
        r#"
        SELECT id, title, community_id, scheduled_at, status
        FROM scheduled_posts
        WHERE author_id = $1 AND status = 'pending'
        ORDER BY scheduled_at ASC
        "#
    )
    .bind(&author_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(posts.into_iter().map(|p| ScheduledPostResponse {
        id: p.id,
        title: p.title,
        community_id: p.community_id,
        scheduled_at: p.scheduled_at,
        status: p.status,
    }).collect()))
}

pub async fn cancel_scheduled(
    State(pool): State<PgPool>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    sqlx::query(
        r#"UPDATE scheduled_posts SET status = 'cancelled' WHERE id = $1"#
    )
    .bind(&id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok", "cancelled": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_schedule_request() {
        let json = r#"{
            "title": "Scheduled Post",
            "body": "This will be posted later",
            "community_id": "community-1",
            "scheduled_at": "2024-12-25T10:00:00Z"
        }"#;
        let req: SchedulePostRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title, "Scheduled Post");
    }
}
