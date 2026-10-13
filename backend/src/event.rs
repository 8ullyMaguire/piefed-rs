use axum::{extract::{Query, State}, Json};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

#[derive(Debug, Deserialize)]
pub struct CreateEventRequest {
    pub community_id: i64,
    pub title: String,
    pub body: Option<String>,
    pub event_start: DateTime<Utc>,
    pub event_end: Option<DateTime<Utc>>,
    pub location: Option<String>,
    pub location_url: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct EventResponse {
    pub id: i64,
    pub post_id: i64,
    pub community_id: i64,
    pub community_name: String,
    pub user_id: i64,
    pub title: String,
    pub body: Option<String>,
    pub body_html: Option<String>,
    pub event_start: DateTime<Utc>,
    pub event_end: Option<DateTime<Utc>>,
    pub location: Option<String>,
    pub location_url: Option<String>,
    pub repeat: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct EventRow {
    id: i64,
    post_id: i64,
    community_id: i64,
    community_name: String,
    user_id: i64,
    title: String,
    body: Option<String>,
    body_html: Option<String>,
    event_start: DateTime<Utc>,
    event_end: Option<DateTime<Utc>>,
    location: Option<String>,
    location_url: Option<String>,
    repeat: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct EventListResponse {
    pub events: Vec<EventResponse>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

/// GET /api/events — List community events.
pub async fn list(
    State(pool): State<PgPool>,
    Query(params): Query<HashMap<String, String>>,
) -> AppResult<Json<EventListResponse>> {
    let community_id: Option<i64> = params
        .get("community_id")
        .and_then(|s| s.parse().ok());
    let upcoming_only: bool = params
        .get("upcoming_only")
        .map(|s| s == "true" || s == "1")
        .unwrap_or(true);
    let page: i64 = params
        .get("page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .max(1);
    let per_page: i64 = params
        .get("per_page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(25)
        .min(100);
    let offset = (page - 1) * per_page;

    // Build dynamic query with optional filters
    let mut where_clauses = vec![];
    let mut param_idx = 1u32;

    if let Some(_cid) = community_id {
        where_clauses.push(format!("e.community_id = ${}", param_idx));
        param_idx += 1;
    }
    if upcoming_only {
        where_clauses.push(format!("e.event_start >= NOW()"));
    }

    let where_str = if where_clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", where_clauses.join(" AND "))
    };

    // Count query
    let count_query = format!(
        "SELECT COUNT(*) FROM event e {}",
        where_str
    );

    let total: i64 = if let Some(cid) = community_id {
        sqlx::query_scalar(&count_query)
            .bind(cid)
            .fetch_one(&pool)
            .await?
    } else {
        sqlx::query_scalar(&count_query)
            .fetch_one(&pool)
            .await?
    };

    // Data query
    let data_query = format!(
        "SELECT e.id, e.post_id, e.community_id, c.name as community_name, e.user_id, \
         e.title, e.body, e.body_html, e.event_start, e.event_end, e.location, \
         e.location_url, e.repeat, e.created_at \
         FROM event e \
         INNER JOIN community c ON e.community_id = c.id \
         {} \
         ORDER BY e.event_start ASC \
         LIMIT ${} OFFSET ${}",
        where_str,
        param_idx,
        param_idx + 1
    );

    let events = if let Some(cid) = community_id {
        sqlx::query_as::<_, EventRow>(&data_query)
            .bind(cid)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&pool)
            .await?
    } else {
        sqlx::query_as::<_, EventRow>(&data_query)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&pool)
            .await?
    };

    Ok(Json(EventListResponse {
        events: events
            .into_iter()
            .map(|e| EventResponse {
                id: e.id,
                post_id: e.post_id,
                community_id: e.community_id,
                community_name: e.community_name,
                user_id: e.user_id,
                title: e.title,
                body: e.body,
                body_html: e.body_html,
                event_start: e.event_start,
                event_end: e.event_end,
                location: e.location,
                location_url: e.location_url,
                repeat: e.repeat,
                created_at: e.created_at,
            })
            .collect(),
        total,
        page,
        per_page,
    }))
}

/// POST /api/events — Create a community event.
/// Creates a post (type=6) and an event record.
pub async fn create(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<CreateEventRequest>,
) -> AppResult<Json<EventResponse>> {
    // Validate community exists
    let _community_name: String =
        sqlx::query_scalar("SELECT name FROM community WHERE id = $1")
            .bind(req.community_id)
            .fetch_one(&pool)
            .await
            .map_err(|_| AppError::NotFound("Community not found".into()))?;

    // Validate user is a member of the community
    let is_member: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community_member WHERE user_id = $1 AND community_id = $2)",
    )
    .bind(auth.user_id)
    .bind(req.community_id)
    .fetch_one(&pool)
    .await?;

    if !is_member {
        return Err(AppError::Forbidden("Forbidden".to_string()));
    }


    // Validate event_start is in the future
    if req.event_start <= Utc::now() {
        return Err(AppError::Validation(
            "event_start must be in the future".into(),
        ));
    }

    if let Some(end) = req.event_end {
        if end <= req.event_start {
            return Err(AppError::Validation(
                "event_end must be after event_start".into(),
            ));
        }
    }

    // Create the post (type=6 is for events)
    let post_id: i64 = sqlx::query_scalar(
        "INSERT INTO post (user_id, community_id, title, body, type, status) \
         VALUES ($1, $2, $3, $4, 6, 1) \
         RETURNING id",
    )
    .bind(auth.user_id)
    .bind(req.community_id)
    .bind(&req.title)
    .bind(&req.body)
    .fetch_one(&pool)
    .await?;

    // Create the event
    let event = sqlx::query_as::<_, EventRow>(
        "INSERT INTO event (post_id, community_id, user_id, title, body, body_html, \
         event_start, event_end, location, location_url) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         RETURNING id, post_id, community_id, \
         (SELECT name FROM community WHERE id = $2) as community_name, \
         user_id, title, body, body_html, event_start, event_end, location, \
         location_url, repeat, created_at",
    )
    .bind(post_id)
    .bind(req.community_id)
    .bind(auth.user_id)
    .bind(&req.title)
    .bind(&req.body)
    .bind(crate::markdown::to_html_opt(req.body.as_deref()))
    .bind(req.event_start)
    .bind(req.event_end)
    .bind(&req.location)
    .bind(&req.location_url)
    .fetch_one(&pool)
    .await?;

    // Increment community post count
    sqlx::query(
        "UPDATE community SET post_count = post_count + 1, last_active = NOW() WHERE id = $1",
    )
    .bind(req.community_id)
    .execute(&pool)
    .await?;

    // Increment user post count
    sqlx::query("UPDATE \"user\" SET post_count = post_count + 1 WHERE id = $1")
        .bind(auth.user_id)
        .execute(&pool)
        .await?;

    Ok(Json(EventResponse {
        id: event.id,
        post_id: event.post_id,
        community_id: event.community_id,
        community_name: event.community_name,
        user_id: event.user_id,
        title: event.title,
        body: event.body,
        body_html: event.body_html,
        event_start: event.event_start,
        event_end: event.event_end,
        location: event.location,
        location_url: event.location_url,
        repeat: event.repeat,
        created_at: event.created_at,
    }))
}
