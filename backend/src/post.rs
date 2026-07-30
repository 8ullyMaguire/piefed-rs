use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct CreatePostRequest {
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub community_id: String,
    pub author_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PostResponse {
    pub id: String,
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub community_id: String,
    pub author_id: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct PostRow {
    id: String,
    title: String,
    body: Option<String>,
    url: Option<String>,
    community_id: String,
    author_id: String,
    created_at: DateTime<Utc>,
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<PostResponse>>, (axum::http::StatusCode, String)> {
    let posts = sqlx::query_as::<_, PostRow>(
        r#"
        SELECT id, title, body, url, community_id, author_id, created_at
        FROM posts
        ORDER BY created_at DESC
        LIMIT 50
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(posts.into_iter().map(|p| PostResponse {
        id: p.id,
        title: p.title,
        body: p.body,
        url: p.url,
        community_id: p.community_id,
        author_id: p.author_id,
        created_at: p.created_at,
    }).collect()))
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreatePostRequest>,
) -> Result<Json<PostResponse>, (axum::http::StatusCode, String)> {
    let author_id = req.author_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    let post = sqlx::query_as::<_, PostRow>(
        r#"
        INSERT INTO posts (title, body, url, community_id, author_id)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, title, body, url, community_id, author_id, created_at
        "#
    )
    .bind(&req.title)
    .bind(&req.body)
    .bind(&req.url)
    .bind(&req.community_id)
    .bind(&author_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(PostResponse {
        id: post.id,
        title: post.title,
        body: post.body,
        url: post.url,
        community_id: post.community_id,
        author_id: post.author_id,
        created_at: post.created_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_post_request_deserialize() {
        let json = r#"{"title": "Test Post", "body": "Hello", "community_id": "550e8400-e29b-41d4-a716-446655440000"}"#;
        let req: CreatePostRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title, "Test Post");
        assert_eq!(req.body, Some("Hello".to_string()));
    }

    #[test]
    fn test_create_post_request_minimal() {
        let json = r#"{"title": "Test Post", "community_id": "550e8400-e29b-41d4-a716-446655440000"}"#;
        let req: CreatePostRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title, "Test Post");
        assert_eq!(req.body, None);
        assert_eq!(req.url, None);
    }
}
