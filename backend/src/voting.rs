use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct VoteRequest {
    pub post_id: String,
    pub value: i32,  // 1 = upvote, -1 = downvote, 0 = remove vote
    pub user_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct VoteResponse {
    pub post_id: String,
    pub score: i64,
    pub user_vote: i32,
}

#[derive(Debug, sqlx::FromRow)]
#[allow(dead_code)]
struct VoteRow {
    post_id: String,
    score: i64,
}

pub async fn vote(
    State(pool): State<PgPool>,
    Json(req): Json<VoteRequest>,
) -> Result<Json<VoteResponse>, (axum::http::StatusCode, String)> {
    // In production, get user_id from session
    let user_id = req.user_id.unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());

    if req.value == 0 {
        // Remove vote
        sqlx::query(
            r#"
            DELETE FROM votes
            WHERE post_id = $1 AND user_id = $2
            "#
        )
        .bind(&req.post_id)
        .bind(&user_id)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    } else {
        // Upsert vote
        sqlx::query(
            r#"
            INSERT INTO votes (post_id, user_id, value)
            VALUES ($1, $2, $3)
            ON CONFLICT (post_id, user_id)
            DO UPDATE SET value = $3
            "#
        )
        .bind(&req.post_id)
        .bind(&user_id)
        .bind(req.value)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    // Get updated score
    let result = sqlx::query_as::<_, VoteRow>(
        r#"
        SELECT post_id, COALESCE(SUM(value), 0) as score
        FROM votes
        WHERE post_id = $1
        GROUP BY post_id
        "#
    )
    .bind(&req.post_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let (score, user_vote) = match result {
        Some(r) => (r.score, req.value),
        None => (0, 0),
    };

    Ok(Json(VoteResponse {
        post_id: req.post_id,
        score,
        user_vote,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vote_request_deserialize() {
        let json = r#"{"post_id": "test-id", "value": 1}"#;
        let req: VoteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "test-id");
        assert_eq!(req.value, 1);
    }

    #[test]
    fn test_vote_response_serialize() {
        let resp = VoteResponse {
            post_id: "test-id".to_string(),
            score: 10,
            user_vote: 1,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains(""score":10"));
    }
}
