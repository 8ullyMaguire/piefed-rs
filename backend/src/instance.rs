use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct BlockInstanceRequest {
    pub domain: String,
    pub reason: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct InstanceBlockResponse {
    pub domain: String,
    pub blocked: bool,
}

pub async fn block(
    State(pool): State<PgPool>,
    Json(req): Json<BlockInstanceRequest>,
) -> Result<Json<InstanceBlockResponse>, (axum::http::StatusCode, String)> {
    // In production, check admin permissions
    sqlx::query(
        r#"
        INSERT INTO instance_blocks (domain, reason)
        VALUES ($1, $2)
        ON CONFLICT (domain) DO UPDATE SET reason = EXCLUDED.reason
        "#
    )
    .bind(&req.domain)
    .bind(&req.reason)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(InstanceBlockResponse {
        domain: req.domain,
        blocked: true,
    }))
}

pub async fn unblock(
    State(pool): State<PgPool>,
    axum::extract::Path(domain): axum::extract::Path<String>,
) -> Result<Json<InstanceBlockResponse>, (axum::http::StatusCode, String)> {
    sqlx::query(
        r#"
        DELETE FROM instance_blocks
        WHERE domain = $1
        "#
    )
    .bind(&domain)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(InstanceBlockResponse {
        domain,
        blocked: false,
    }))
}

pub async fn list_blocks(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<String>>, (axum::http::StatusCode, String)> {
    let blocks = sqlx::query_scalar::<_, String>(
        r#"
        SELECT domain
        FROM instance_blocks
        ORDER BY created_at DESC
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(blocks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_block_request_deserialize() {
        let json = r#"{"domain": "evil.example.com", "reason": "Spam"}"#;
        let req: BlockInstanceRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.domain, "evil.example.com");
        assert_eq!(req.reason, Some("Spam".to_string()));
    }
}
