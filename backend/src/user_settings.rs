use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct UpdateSettingsRequest {
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub theme: Option<String>,
    pub language: Option<String>,
    pub email_notifications: Option<bool>,
    pub user_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct UserSettingsResponse {
    pub user_id: String,
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub theme: Option<String>,
    pub language: String,
    pub email_notifications: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct SettingsRow {
    user_id: String,
    display_name: Option<String>,
    bio: Option<String>,
    theme: Option<String>,
    language: String,
    email_notifications: bool,
}

pub async fn get_settings(
    State(pool): State<PgPool>,
) -> Result<Json<UserSettingsResponse>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    let settings = sqlx::query_as::<_, SettingsRow>(
        r#"
        SELECT user_id, display_name, bio, theme, language, email_notifications
        FROM user_settings
        WHERE user_id = $1
        "#
    )
    .bind(&user_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Settings not found".to_string()))?;

    Ok(Json(UserSettingsResponse {
        user_id: settings.user_id,
        display_name: settings.display_name,
        bio: settings.bio,
        theme: settings.theme,
        language: settings.language,
        email_notifications: settings.email_notifications,
    }))
}

pub async fn update_settings(
    State(pool): State<PgPool>,
    Json(req): Json<UpdateSettingsRequest>,
) -> Result<Json<UserSettingsResponse>, (axum::http::StatusCode, String)> {
    let user_id = req.user_id.clone().unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());

    sqlx::query(
        r#"
        INSERT INTO user_settings (user_id, display_name, bio, theme, language, email_notifications)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (user_id)
        DO UPDATE SET
            display_name = COALESCE(EXCLUDED.display_name, user_settings.display_name),
            bio = COALESCE(EXCLUDED.bio, user_settings.bio),
            theme = COALESCE(EXCLUDED.theme, user_settings.theme),
            language = COALESCE(EXCLUDED.language, user_settings.language),
            email_notifications = COALESCE(EXCLUDED.email_notifications, user_settings.email_notifications)
        "#
    )
    .bind(&user_id)
    .bind(&req.display_name)
    .bind(&req.bio)
    .bind(&req.theme)
    .bind(&req.language)
    .bind(req.email_notifications)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    get_settings(State(pool)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_request_deserialize() {
        let json = r#"{"display_name": "Test User", "theme": "dark"}"#;
        let req: UpdateSettingsRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.display_name, Some("Test User".to_string()));
        assert_eq!(req.theme, Some("dark".to_string()));
    }
}
