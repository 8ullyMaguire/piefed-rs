use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct ReactionRequest {
    pub target_type: String,
    pub target_id: String,
    pub emoji: String,
    pub user_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ReactionResponse {
    pub target_id: String,
    pub emoji: String,
    pub count: i64,
    pub user_reacted: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct ReactionRow {
    emoji: String,
    count: i64,
}

pub async fn react(
    State(pool): State<PgPool>,
    Json(req): Json<ReactionRequest>,
) -> Result<Json<ReactionResponse>, (axum::http::StatusCode, String)> {
    let user_id = req.user_id.unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());

    // Toggle reaction
    let exists = sqlx::query_scalar::<_, bool>(
        r#"
        SELECT EXISTS(
            SELECT 1 FROM reactions
            WHERE target_type = $1 AND target_id = $2 AND user_id = $3 AND emoji = $4
        )
        "#
    )
    .bind(&req.target_type)
    .bind(&req.target_id)
    .bind(&user_id)
    .bind(&req.emoji)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if exists {
        sqlx::query(
            r#"
            DELETE FROM reactions
            WHERE target_type = $1 AND target_id = $2 AND user_id = $3 AND emoji = $4
            "#
        )
        .bind(&req.target_type)
        .bind(&req.target_id)
        .bind(&user_id)
        .bind(&req.emoji)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    } else {
        sqlx::query(
            r#"
            INSERT INTO reactions (target_type, target_id, user_id, emoji)
            VALUES ($1, $2, $3, $4)
            "#
        )
        .bind(&req.target_type)
        .bind(&req.target_id)
        .bind(&user_id)
        .bind(&req.emoji)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    // Get updated count
    let count = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*) FROM reactions
        WHERE target_type = $1 AND target_id = $2 AND emoji = $3
        "#
    )
    .bind(&req.target_type)
    .bind(&req.target_id)
    .bind(&req.emoji)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(ReactionResponse {
        target_id: req.target_id,
        emoji: req.emoji,
        count,
        user_reacted: !exists,
    }))
}

pub async fn list(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<ReactionResponse>>, (axum::http::StatusCode, String)> {
    let target_type = params.get("target_type")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing target_type".to_string()))?;
    let target_id = params.get("target_id")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing target_id".to_string()))?;

    let reactions = sqlx::query_as::<_, ReactionRow>(
        r#"
        SELECT emoji, COUNT(*) as count
        FROM reactions
        WHERE target_type = $1 AND target_id = $2
        GROUP BY emoji
        "#
    )
    .bind(target_type)
    .bind(target_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(reactions.into_iter().map(|r| ReactionResponse {
        target_id: target_id.clone(),
        emoji: r.emoji,
        count: r.count,
        user_reacted: false,
    }).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_reaction_request_deserialize() {
        let json = r#"{"target_type": "post", "target_id": "123", "emoji": "👍"}"#;
        let req: ReactionRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.target_type, "post");
        assert_eq!(req.emoji, "👍");
    }
}
