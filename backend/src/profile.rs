use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct UpdateProfileRequest {
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub user_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ProfileResponse {
    pub user_id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_url: Option<String>,
    pub banner_url: Option<String>,
    pub post_count: i64,
    pub comment_count: i64,
    pub follower_count: i64,
    pub following_count: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ProfileRow {
    user_id: String,
    username: String,
    display_name: Option<String>,
    bio: Option<String>,
    pronouns: Option<String>,
    avatar_url: Option<String>,
    banner_url: Option<String>,
    post_count: i64,
    comment_count: i64,
    follower_count: i64,
    following_count: i64,
    created_at: DateTime<Utc>,
}

async fn get_profile_by_username(
    pool: &PgPool,
    username: &str,
) -> Result<ProfileResponse, (axum::http::StatusCode, String)> {
    let profile = sqlx::query_as::<_, ProfileRow>(
        r#"
        SELECT u.id as user_id, u.username,
               us.display_name, us.bio, us.pronouns, us.avatar_url, us.banner_url,
               (SELECT COUNT(*) FROM posts WHERE author_id = u.id) as post_count,
               (SELECT COUNT(*) FROM comments WHERE author_id = u.id) as comment_count,
               (SELECT COUNT(*) FROM user_follows WHERE following_id = u.id) as follower_count,
               (SELECT COUNT(*) FROM user_follows WHERE follower_id = u.id) as following_count,
               u.created_at
        FROM users u
        LEFT JOIN user_settings us ON u.id = us.user_id
        WHERE u.username = $1
        "#
    )
    .bind(username)
    .fetch_optional(pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "User not found".to_string()))?;

    Ok(ProfileResponse {
        user_id: profile.user_id,
        username: profile.username,
        display_name: profile.display_name,
        bio: profile.bio,
        pronouns: profile.pronouns,
        avatar_url: profile.avatar_url,
        banner_url: profile.banner_url,
        post_count: profile.post_count,
        comment_count: profile.comment_count,
        follower_count: profile.follower_count,
        following_count: profile.following_count,
        created_at: profile.created_at,
    })
}

pub async fn get_profile(
    State(pool): State<PgPool>,
    axum::extract::Path(username): axum::extract::Path<String>,
) -> Result<Json<ProfileResponse>, (axum::http::StatusCode, String)> {
    let profile = get_profile_by_username(&pool, &username).await?;
    Ok(Json(profile))
}

pub async fn update_profile(
    State(pool): State<PgPool>,
    Json(req): Json<UpdateProfileRequest>,
) -> Result<Json<ProfileResponse>, (axum::http::StatusCode, String)> {
    let user_id = req.user_id.clone().unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());

    sqlx::query(
        r#"
        INSERT INTO user_settings (user_id, display_name, bio, pronouns, avatar_url, banner_url)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (user_id) DO UPDATE SET
            display_name = COALESCE(EXCLUDED.display_name, user_settings.display_name),
            bio = COALESCE(EXCLUDED.bio, user_settings.bio),
            pronouns = COALESCE(EXCLUDED.pronouns, user_settings.pronouns),
            avatar_url = COALESCE(EXCLUDED.avatar_url, user_settings.avatar_url),
            banner_url = COALESCE(EXCLUDED.banner_url, user_settings.banner_url)
        "#
    )
    .bind(&user_id)
    .bind(&req.display_name)
    .bind(&req.bio)
    .bind(&req.pronouns)
    .bind(&req.avatar_url)
    .bind(&req.banner_url)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let username = sqlx::query_scalar::<_, String>(
        r#"SELECT username FROM users WHERE id = $1"#
    )
    .bind(&user_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let profile = get_profile_by_username(&pool, &username).await?;
    Ok(Json(profile))
}

#[derive(serde::Deserialize)]
pub struct FollowParams {
    pub user_id: Option<String>,
}

pub async fn follow(
    State(pool): State<PgPool>,
    axum::extract::Path(target_username): axum::extract::Path<String>,
    axum::extract::Query(params): axum::extract::Query<FollowParams>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let user_id = params.user_id.unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());

    let target_id = sqlx::query_scalar::<_, String>(
        r#"SELECT id FROM users WHERE username = $1"#
    )
    .bind(&target_username)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "User not found".to_string()))?;

    sqlx::query(
        r#"INSERT INTO user_follows (follower_id, following_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"#
    )
    .bind(&user_id)
    .bind(&target_id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok", "following": true})))
}

pub async fn unfollow(
    State(pool): State<PgPool>,
    axum::extract::Path(target_username): axum::extract::Path<String>,
    axum::extract::Query(params): axum::extract::Query<FollowParams>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let user_id = params.user_id.unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());

    let target_id = sqlx::query_scalar::<_, String>(
        r#"SELECT id FROM users WHERE username = $1"#
    )
    .bind(&target_username)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "User not found".to_string()))?;

    sqlx::query(
        r#"DELETE FROM user_follows WHERE follower_id = $1 AND following_id = $2"#
    )
    .bind(&user_id)
    .bind(&target_id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok", "following": false})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_profile_request_deserialize() {
        let json = r#"{"display_name": "Test User", "pronouns": "they/them"}"#;
        let req: UpdateProfileRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.display_name, Some("Test User".to_string()));
        assert_eq!(req.pronouns, Some("they/them".to_string()));
    }
}
