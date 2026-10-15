use axum::{
    extract::{Path, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

#[derive(Debug, Deserialize)]
pub struct SchedulePostRequest {
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub community_id: i64,
    pub scheduled_for: DateTime<Utc>,
    pub repeat: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ScheduledPostResponse {
    pub id: i64,
    pub user_id: i64,
    pub community_id: i64,
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub scheduled_for: DateTime<Utc>,
    pub repeat: Option<String>,
    pub stop_repeating: Option<DateTime<Utc>>,
    pub posted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ScheduledPostRow {
    id: i64,
    user_id: i64,
    community_id: i64,
    title: String,
    body: Option<String>,
    url: Option<String>,
    scheduled_for: DateTime<Utc>,
    repeat: Option<String>,
    stop_repeating: Option<DateTime<Utc>>,
    posted_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

/// POST /api/posts/schedule — Schedule a future post.
pub async fn schedule(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<SchedulePostRequest>,
) -> AppResult<Json<ScheduledPostResponse>> {
    if req.title.trim().is_empty() {
        return Err(AppError::Validation("Title must not be empty".into()));
    }

    // Validate community exists
    let community_exists: Option<i64> =
        sqlx::query_scalar("SELECT id FROM community WHERE id = $1")
            .bind(req.community_id)
            .fetch_optional(&pool)
            .await?;
    if community_exists.is_none() {
        return Err(AppError::NotFound("Community not found".into()));
    }

    // Validate scheduled_for is in the future
    if req.scheduled_for <= Utc::now() {
        return Err(AppError::Validation(
            "scheduled_for must be in the future".into(),
        ));
    }

    // Validate repeat value if provided
    if let Some(ref repeat) = req.repeat {
        let valid_repeats = ["daily", "weekly", "biweekly", "monthly", "yearly"];
        if !valid_repeats.contains(&repeat.as_str()) {
            return Err(AppError::Validation(format!(
                "repeat must be one of: {}",
                valid_repeats.join(", ")
            )));
        }
    }

    let row = sqlx::query_as::<_, ScheduledPostRow>(
        "INSERT INTO scheduled_post (user_id, community_id, title, body, url, scheduled_for, repeat, type, notify_author) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 2, TRUE) \
         RETURNING id, user_id, community_id, title, body, url, scheduled_for, repeat, stop_repeating, posted_at, created_at",
    )
    .bind(auth.user_id)
    .bind(req.community_id)
    .bind(&req.title)
    .bind(&req.body)
    .bind(&req.url)
    .bind(req.scheduled_for)
    .bind(&req.repeat)
    .fetch_one(&pool)
    .await?;

    Ok(Json(ScheduledPostResponse {
        id: row.id,
        user_id: row.user_id,
        community_id: row.community_id,
        title: row.title,
        body: row.body,
        url: row.url,
        scheduled_for: row.scheduled_for,
        repeat: row.repeat,
        stop_repeating: row.stop_repeating,
        posted_at: row.posted_at,
        created_at: row.created_at,
    }))
}

/// GET /api/posts/scheduled — List the authenticated user's scheduled posts.
pub async fn list_scheduled(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<Vec<ScheduledPostResponse>>> {
    let rows = sqlx::query_as::<_, ScheduledPostRow>(
        "SELECT id, user_id, community_id, title, body, url, scheduled_for, \
         repeat, stop_repeating, posted_at, created_at \
         FROM scheduled_post \
         WHERE user_id = $1 AND posted_at IS NULL \
         ORDER BY scheduled_for ASC",
    )
    .bind(auth.user_id)
    .fetch_all(&pool)
    .await?;

    Ok(Json(
        rows.into_iter()
            .map(|r| ScheduledPostResponse {
                id: r.id,
                user_id: r.user_id,
                community_id: r.community_id,
                title: r.title,
                body: r.body,
                url: r.url,
                scheduled_for: r.scheduled_for,
                repeat: r.repeat,
                stop_repeating: r.stop_repeating,
                posted_at: r.posted_at,
                created_at: r.created_at,
            })
            .collect(),
    ))
}

/// POST /api/posts/scheduled/:id/cancel — Cancel a scheduled post.
pub async fn cancel_scheduled(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<Json<serde_json::Value>> {
    // Verify the scheduled post exists and belongs to the user
    let owner: Option<i64> = sqlx::query_scalar("SELECT user_id FROM scheduled_post WHERE id = $1")
        .bind(id)
        .fetch_optional(&pool)
        .await?;

    match owner {
        None => return Err(AppError::NotFound("Scheduled post not found".into())),
        Some(uid) if uid != auth.user_id => {
            return Err(AppError::Forbidden("Forbidden".to_string()))
        }
        Some(_) => {}
    }

    // Delete the scheduled post
    let affected = sqlx::query("DELETE FROM scheduled_post WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(auth.user_id)
        .execute(&pool)
        .await?
        .rows_affected();

    if affected == 0 {
        return Err(AppError::NotFound("Scheduled post not found".into()));
    }

    Ok(Json(serde_json::json!({
        "status": "ok",
        "cancelled": true
    })))
}
