use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct CreateTagRequest {
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct TagResponse {
    pub id: String,
    pub name: String,
    pub post_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
pub struct TagRow {
    pub id: String,
    pub name: String,
    pub post_count: i64,
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<TagResponse>>, (axum::http::StatusCode, String)> {
    let tags = sqlx::query_as::<_, TagRow>(
        r#"
        SELECT t.id, t.name, COUNT(pt.post_id) as post_count
        FROM tags t
        LEFT JOIN post_tags pt ON t.id = pt.tag_id
        GROUP BY t.id
        ORDER BY post_count DESC
        LIMIT 100
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(tags.into_iter().map(|t| TagResponse {
        id: t.id,
        name: t.name,
        post_count: t.post_count,
    }).collect()))
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreateTagRequest>,
) -> Result<Json<TagResponse>, (axum::http::StatusCode, String)> {
    let tag = sqlx::query_as::<_, TagRow>(
        r#"
        INSERT INTO tags (name)
        VALUES ($1)
        RETURNING id, name, 0::bigint as post_count
        "#
    )
    .bind(&req.name)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::CONFLICT, e.to_string()))?;

    Ok(Json(TagResponse {
        id: tag.id,
        name: tag.name,
        post_count: 0,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tag_request_deserialize() {
        let json = r#"{"name": "rust"}"#;
        let req: CreateTagRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.name, "rust");
    }
}
