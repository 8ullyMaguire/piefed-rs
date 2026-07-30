use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct ToggleFavoriteRequest {
    pub target_type: String,  // "post", "comment", "community"
    pub target_id: String,
    pub user_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct FavoriteResponse {
    pub target_type: String,
    pub target_id: String,
    pub favorited: bool,
}

pub async fn toggle_favorite(
    State(pool): State<PgPool>,
    Json(req): Json<ToggleFavoriteRequest>,
) -> Result<Json<FavoriteResponse>, (axum::http::StatusCode, String)> {
    let user_id = req.user_id.clone().unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());

    let exists = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM favorites WHERE user_id = $1 AND target_type = $2 AND target_id = $3)"#
    )
    .bind(&user_id)
    .bind(&req.target_type)
    .bind(&req.target_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if exists {
        sqlx::query(
            r#"DELETE FROM favorites WHERE user_id = $1 AND target_type = $2 AND target_id = $3"#
        )
        .bind(&user_id)
        .bind(&req.target_type)
        .bind(&req.target_id)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    } else {
        sqlx::query(
            r#"INSERT INTO favorites (user_id, target_type, target_id) VALUES ($1, $2, $3)"#
        )
        .bind(&user_id)
        .bind(&req.target_type)
        .bind(&req.target_id)
        .execute(&pool)
        .await
        .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    Ok(Json(FavoriteResponse {
        target_type: req.target_type,
        target_id: req.target_id,
        favorited: !exists,
    }))
}

pub async fn list_favorites(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<serde_json::Value>>, (axum::http::StatusCode, String)> {
    let user_id = params.get("user_id").cloned().unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());
    let target_type = params.get("type").map(|s| s.as_str()).unwrap_or("post");

    let favorites = sqlx::query(
        r#"SELECT target_id, created_at FROM favorites WHERE user_id = $1 AND target_type = $2 ORDER BY created_at DESC"#
    )
    .bind(&user_id)
    .bind(target_type)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let results: Vec<serde_json::Value> = favorites.iter().map(|row| {
        let target_id: String = row.get("target_id");
        let created_at: DateTime<Utc> = row.get("created_at");
        serde_json::json!({
            "target_type": target_type,
            "target_id": target_id,
            "created_at": created_at
        })
    }).collect();

    Ok(Json(results))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_toggle_request() {
        let json = r#"{"target_type": "post", "target_id": "abc"}"#;
        let req: ToggleFavoriteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.target_type, "post");
    }
}
