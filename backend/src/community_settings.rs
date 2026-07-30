use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct UpdateCommunityRequest {
    pub community_id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub sidebar: Option<String>,
    pub is_private: Option<bool>,
    pub is_nsfw: Option<bool>,
    pub posting_rules: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CommunitySettingsResponse {
    pub id: String,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub sidebar: Option<String>,
    pub is_private: Option<bool>,
    pub is_nsfw: Option<bool>,
    pub posting_rules: Option<String>,
    pub subscriber_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct CommunitySettingsRow {
    id: String,
    name: String,
    title: String,
    description: Option<String>,
    sidebar: Option<String>,
    is_private: Option<bool>,
    is_nsfw: Option<bool>,
    posting_rules: Option<String>,
    subscriber_count: i64,
}

async fn get_community_settings_by_id(
    pool: &PgPool,
    community_id: &str,
) -> Result<CommunitySettingsResponse, (axum::http::StatusCode, String)> {
    let settings = sqlx::query_as::<_, CommunitySettingsRow>(
        r#"
        SELECT c.id, c.name, c.title, c.description,
               cs.sidebar, cs.is_private, cs.is_nsfw, cs.posting_rules,
               (SELECT COUNT(*) FROM community_members WHERE community_id = c.id) as subscriber_count
        FROM communities c
        LEFT JOIN community_settings cs ON c.id = cs.community_id
        WHERE c.id = $1
        "#
    )
    .bind(community_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Community not found".to_string()))?;

    Ok(CommunitySettingsResponse {
        id: settings.id,
        name: settings.name,
        title: settings.title,
        description: settings.description,
        sidebar: settings.sidebar,
        is_private: settings.is_private,
        is_nsfw: settings.is_nsfw,
        posting_rules: settings.posting_rules,
        subscriber_count: settings.subscriber_count,
    })
}

pub async fn get_settings(
    State(pool): State<PgPool>,
    axum::extract::Path(community_id): axum::extract::Path<String>,
) -> Result<Json<CommunitySettingsResponse>, (axum::http::StatusCode, String)> {
    let settings = get_community_settings_by_id(&pool, &community_id).await?;
    Ok(Json(settings))
}

pub async fn update_settings(
    State(pool): State<PgPool>,
    Json(req): Json<UpdateCommunityRequest>,
) -> Result<Json<CommunitySettingsResponse>, (axum::http::StatusCode, String)> {
    sqlx::query(
        r#"
        INSERT INTO community_settings (community_id, title, description, sidebar, is_private, is_nsfw, posting_rules)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        ON CONFLICT (community_id) DO UPDATE SET
                    title = COALESCE(EXCLUDED.title, community_settings.title),
                    description = COALESCE(EXCLUDED.description, community_settings.description),
                    sidebar = COALESCE(EXCLUDED.sidebar, community_settings.sidebar),
                    is_private = COALESCE(EXCLUDED.is_private, community_settings.is_private),
                    is_nsfw = COALESCE(EXCLUDED.is_nsfw, community_settings.is_nsfw),
                    posting_rules = COALESCE(EXCLUDED.posting_rules, community_settings.posting_rules)
        "#
    )
    .bind(&req.community_id)
    .bind(&req.title)
    .bind(&req.description)
    .bind(&req.sidebar)
    .bind(req.is_private)
    .bind(req.is_nsfw)
    .bind(&req.posting_rules)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let settings = get_community_settings_by_id(&pool, &req.community_id).await?;
    Ok(Json(settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_update_request_deserialize() {
        let json = r#"{"community_id": "abc", "is_private": true, "is_nsfw": false}"#;
        let req: UpdateCommunityRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.community_id, "abc");
        assert_eq!(req.is_private, Some(true));
    }
}
