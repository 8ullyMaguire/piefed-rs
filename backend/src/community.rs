use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct CreateCommunityRequest {
    pub name: String,
    pub title: String,
    pub description: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CommunityResponse {
    pub id: String,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct CommunityRow {
    id: String,
    name: String,
    title: String,
    description: Option<String>,
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<CommunityResponse>>, (axum::http::StatusCode, String)> {
    let communities = sqlx::query_as::<_, CommunityRow>(
        r#"
        SELECT id, name, title, description
        FROM communities
        ORDER BY created_at DESC
        LIMIT 50
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(communities.into_iter().map(|c| CommunityResponse {
        id: c.id,
        name: c.name,
        title: c.title,
        description: c.description,
    }).collect()))
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreateCommunityRequest>,
) -> Result<Json<CommunityResponse>, (axum::http::StatusCode, String)> {
    let community = sqlx::query_as::<_, CommunityRow>(
        r#"
        INSERT INTO communities (name, title, description)
        VALUES ($1, $2, $3)
        RETURNING id, name, title, description
        "#
    )
    .bind(&req.name)
    .bind(&req.title)
    .bind(&req.description)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::CONFLICT, e.to_string()))?;

    Ok(Json(CommunityResponse {
        id: community.id,
        name: community.name,
        title: community.title,
        description: community.description,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_request_deserialize() {
        let json = r#"{"name": "test", "title": "Test Community", "description": "A test"}"#;
        let req: CreateCommunityRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.name, "test");
        assert_eq!(req.title, "Test Community");
        assert_eq!(req.description, Some("A test".to_string()));
    }

    #[test]
    fn test_create_request_without_description() {
        let json = r#"{"name": "test", "title": "Test Community"}"#;
        let req: CreateCommunityRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.name, "test");
        assert_eq!(req.description, None);
    }
}
