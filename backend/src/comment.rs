use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct CreateCommentRequest {
    pub post_id: String,
    pub body: String,
    pub parent_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CommentResponse {
    pub id: String,
    pub post_id: String,
    pub body: String,
    pub author_id: String,
    pub parent_id: Option<String>,
    pub score: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct CommentRow {
    id: String,
    post_id: String,
    body: String,
    author_id: String,
    parent_id: Option<String>,
    score: i64,
    created_at: DateTime<Utc>,
}

pub async fn list(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<CommentResponse>>, (axum::http::StatusCode, String)> {
    let post_id = params.get("post_id")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing post_id".to_string()))?;

    let comments = sqlx::query_as::<_, CommentRow>(
        r#"
        SELECT c.id, c.post_id, c.body, c.author_id, c.parent_id,
               COALESCE(SUM(v.value), 0) as score, c.created_at
        FROM comments c
        LEFT JOIN comment_votes v ON c.id = v.comment_id
        WHERE c.post_id = $1
        GROUP BY c.id
        ORDER BY c.created_at ASC
        "#
    )
    .bind(post_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(comments.into_iter().map(|c| CommentResponse {
        id: c.id,
        post_id: c.post_id,
        body: c.body,
        author_id: c.author_id,
        parent_id: c.parent_id,
        score: c.score,
        created_at: c.created_at,
    }).collect()))
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreateCommentRequest>,
) -> Result<Json<CommentResponse>, (axum::http::StatusCode, String)> {
    // In production, get author_id from session
    let author_id = "00000000-0000-0000-0000-000000000001".to_string();

    let comment = sqlx::query_as::<_, CommentRow>(
        r#"
        INSERT INTO comments (post_id, body, author_id, parent_id)
        VALUES ($1, $2, $3, $4)
        RETURNING id, post_id, body, author_id, parent_id, 0 as score, created_at
        "#
    )
    .bind(&req.post_id)
    .bind(&req.body)
    .bind(&author_id)
    .bind(&req.parent_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(CommentResponse {
        id: comment.id,
        post_id: comment.post_id,
        body: comment.body,
        author_id: comment.author_id,
        parent_id: comment.parent_id,
        score: comment.score,
        created_at: comment.created_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_comment_request_deserialize() {
        let json = r#"{"post_id": "test-id", "body": "Great post!"}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.body, "Great post!");
        assert_eq!(req.parent_id, None);
    }

    #[test]
    fn test_comment_request_with_parent() {
        let json = r#"{"post_id": "test-id", "body": "Reply", "parent_id": "parent-id"}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.parent_id, Some("parent-id".to_string()));
    }
}
