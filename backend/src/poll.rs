use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct CreatePollRequest {
    pub post_id: String,
    pub question: String,
    pub options: Vec<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct VotePollRequest {
    pub poll_id: String,
    pub option_index: i32,
}

#[derive(Debug, Serialize)]
pub struct PollResponse {
    pub id: String,
    pub post_id: String,
    pub question: String,
    pub options: Vec<PollOption>,
    pub total_votes: i64,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct PollOption {
    pub text: String,
    pub votes: i64,
    pub percentage: f64,
}

#[derive(Debug, sqlx::FromRow)]
struct PollRow {
    id: String,
    post_id: String,
    question: String,
    expires_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct PollOptionRow {
    text: String,
    votes: i64,
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreatePollRequest>,
) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    let poll = sqlx::query_as::<_, PollRow>(
        r#"
        INSERT INTO polls (post_id, question, expires_at)
        VALUES ($1, $2, $3)
        RETURNING id, post_id, question, expires_at, created_at
        "#
    )
    .bind(&req.post_id)
    .bind(&req.question)
    .bind(req.expires_at)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Insert options
    for option_text in &req.options {
        sqlx::query(
            r#"
            INSERT INTO poll_options (poll_id, text)
            VALUES ($1, $2)
            "#
        )
        .bind(&poll.id)
        .bind(option_text)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    let options = req.options.iter().map(|text| PollOption {
        text: text.clone(),
        votes: 0,
        percentage: 0.0,
    }).collect();

    Ok(Json(PollResponse {
        id: poll.id,
        post_id: poll.post_id,
        question: poll.question,
        options,
        total_votes: 0,
        expires_at: poll.expires_at,
        created_at: poll.created_at,
    }))
}

pub async fn vote(
    State(pool): State<PgPool>,
    Json(req): Json<VotePollRequest>,
) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    // Get poll_id from option
    let poll_id = sqlx::query_scalar::<_, String>(
        r#"
        SELECT poll_id FROM poll_options
        WHERE id = (SELECT poll_id FROM poll_options WHERE poll_id = $1 LIMIT 1)
        "#
    )
    .bind(&req.poll_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Poll not found".to_string()))?;

    // Upsert vote
    sqlx::query(
        r#"
        INSERT INTO poll_votes (poll_id, user_id, option_index)
        VALUES ($1, $2, $3)
        ON CONFLICT (poll_id, user_id)
        DO UPDATE SET option_index = $3
        "#
    )
    .bind(&poll_id)
    .bind(&user_id)
    .bind(req.option_index)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Return updated poll
    get_poll(pool, poll_id).await
}

async fn get_poll(pool: PgPool, poll_id: String) -> Result<Json<PollResponse>, (axum::http::StatusCode, String)> {
    let poll = sqlx::query_as::<_, PollRow>(
        r#"
        SELECT id, post_id, question, expires_at, created_at
        FROM polls WHERE id = $1
        "#
    )
    .bind(&poll_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let options = sqlx::query_as::<_, PollOptionRow>(
        r#"
        SELECT po.text, COUNT(pv.option_index) as votes
        FROM poll_options po
        LEFT JOIN poll_votes pv ON po.poll_id = pv.poll_id AND po.text = (
            SELECT text FROM poll_options WHERE poll_id = pv.poll_id AND id = pv.option_index
        )
        WHERE po.poll_id = $1
        GROUP BY po.text
        "#
    )
    .bind(&poll_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let total_votes: i64 = options.iter().map(|o| o.votes).sum();
    let options = options.into_iter().map(|o| PollOption {
        text: o.text,
        votes: o.votes,
        percentage: if total_votes > 0 { (o.votes as f64 / total_votes as f64) * 100.0 } else { 0.0 },
    }).collect();

    Ok(Json(PollResponse {
        id: poll.id,
        post_id: poll.post_id,
        question: poll.question,
        options,
        total_votes,
        expires_at: poll.expires_at,
        created_at: poll.created_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_poll_request_deserialize() {
        let json = r#"{
            "post_id": "test-id",
            "question": "What's your favorite language?",
            "options": ["Rust", "Go", "Python"]
        }"#;
        let req: CreatePollRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.question, "What's your favorite language?");
        assert_eq!(req.options.len(), 3);
    }
}
