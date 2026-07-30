use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct CreateEventRequest {
    pub title: String,
    pub body: Option<String>,
    pub community_id: String,
    pub event_start: DateTime<Utc>,
    pub event_end: Option<DateTime<Utc>>,
    pub location: Option<String>,
    pub author_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct EventResponse {
    pub id: String,
    pub title: String,
    pub body: Option<String>,
    pub community_id: String,
    pub author_id: String,
    pub event_start: DateTime<Utc>,
    pub event_end: Option<DateTime<Utc>>,
    pub location: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct EventRow {
    id: String,
    title: String,
    body: Option<String>,
    community_id: String,
    author_id: String,
    event_start: DateTime<Utc>,
    event_end: Option<DateTime<Utc>>,
    location: Option<String>,
    created_at: DateTime<Utc>,
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<EventResponse>>, (axum::http::StatusCode, String)> {
    let events = sqlx::query_as::<_, EventRow>(
        r#"
        SELECT id, title, body, community_id, author_id,
               event_start, event_end, location, created_at
        FROM events
        WHERE event_start > NOW()
        ORDER BY event_start ASC
        LIMIT 50
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(events.into_iter().map(|e| EventResponse {
        id: e.id,
        title: e.title,
        body: e.body,
        community_id: e.community_id,
        author_id: e.author_id,
        event_start: e.event_start,
        event_end: e.event_end,
        location: e.location,
        created_at: e.created_at,
    }).collect()))
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreateEventRequest>,
) -> Result<Json<EventResponse>, (axum::http::StatusCode, String)> {
    let author_id = req.author_id.unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());

    let event = sqlx::query_as::<_, EventRow>(
        r#"
        INSERT INTO events (title, body, community_id, author_id, event_start, event_end, location)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        RETURNING id, title, body, community_id, author_id, event_start, event_end, location, created_at
        "#
    )
    .bind(&req.title)
    .bind(&req.body)
    .bind(&req.community_id)
    .bind(&author_id)
    .bind(req.event_start)
    .bind(req.event_end)
    .bind(&req.location)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(EventResponse {
        id: event.id,
        title: event.title,
        body: event.body,
        community_id: event.community_id,
        author_id: event.author_id,
        event_start: event.event_start,
        event_end: event.event_end,
        location: event.location,
        created_at: event.created_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_event_request_deserialize() {
        let json = r#"{
            "title": "Rust Meetup",
            "body": "Monthly Rust meetup",
            "community_id": "test-id",
            "event_start": "2024-01-15T18:00:00Z",
            "location": "Online"
        }"#;
        let req: CreateEventRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title, "Rust Meetup");
        assert_eq!(req.location, Some("Online".to_string()));
    }
}
