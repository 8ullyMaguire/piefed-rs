use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct MovePostRequest {
    pub post_id: String,
    pub to_community_id: String,
    pub moderator_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct MovePostResponse {
    pub post_id: String,
    pub from_community_id: String,
    pub to_community_id: String,
    pub moved: bool,
}

pub async fn move_post(
    State(pool): State<PgPool>,
    Json(req): Json<MovePostRequest>,
) -> Result<Json<MovePostResponse>, (axum::http::StatusCode, String)> {
    // Get current community
    let from_community_id = sqlx::query_scalar::<_, String>(
        r#"SELECT community_id FROM posts WHERE id = $1"#
    )
    .bind(&req.post_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Post not found".to_string()))?;

    if from_community_id == req.to_community_id {
        return Err((axum::http::StatusCode::BAD_REQUEST, "Already in that community".to_string()));
    }

    // Move the post
    sqlx::query(
        r#"UPDATE posts SET community_id = $1, updated_at = NOW() WHERE id = $2"#
    )
    .bind(&req.to_community_id)
    .bind(&req.post_id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Log the move
    sqlx::query(
        r#"
        INSERT INTO mod_log (action, target_type, target_id, reason, moderator_id)
        VALUES ('move_post', 'post', $1, $2, $3)
        "#
    )
    .bind(&req.post_id)
    .bind(format!("Moved to community {}", req.to_community_id))
    .bind(&req.moderator_id.clone().unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string()))
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(MovePostResponse {
        post_id: req.post_id,
        from_community_id,
        to_community_id: req.to_community_id,
        moved: true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_move_request_deserialize() {
        let json = r#"{"post_id": "abc", "to_community_id": "def"}"#;
        let req: MovePostRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "abc");
        assert_eq!(req.to_community_id, "def");
    }
}
