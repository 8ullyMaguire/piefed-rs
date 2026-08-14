use axum::{extract::State, Json};
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::auth_middleware::{create_token, AuthUser};
use crate::error::{AppError, AppResult};

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub user_id: i64,
    pub username: String,
    pub token: String,
}

#[derive(Debug, sqlx::FromRow)]
pub struct UserRow {
    pub id: i64,
    pub username: String,
}

#[derive(Debug, sqlx::FromRow)]
pub struct LoginUserRow {
    pub id: i64,
    pub username: String,
    pub password_hash: String,
    pub banned: bool,
}

fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Password hash error: {}", e)))?;
    Ok(hash.to_string())
}

fn verify_password(password: &str, hash: &str) -> Result<bool, AppError> {
    let parsed_hash = PasswordHash::new(hash)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Invalid hash: {}", e)))?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed_hash)
        .is_ok())
}

pub async fn register(
    State(pool): State<PgPool>,
    Json(req): Json<RegisterRequest>,
) -> AppResult<Json<AuthResponse>> {
    // Validate input
    if req.username.len() < 3 || req.username.len() > 255 {
        return Err(AppError::Validation("Username must be 3-255 characters".into()));
    }
    if req.password.len() < 8 {
        return Err(AppError::Validation("Password must be at least 8 characters".into()));
    }
    if !req.email.contains('@') {
        return Err(AppError::Validation("Invalid email address".into()));
    }
    
    let password_hash = hash_password(&req.password)?;
    
    let user = sqlx::query_as::<_, UserRow>(
        r#"
        INSERT INTO "user" (user_name, email, password_hash, created, last_seen)
        VALUES ($1, $2, $3, NOW(), NOW())
        RETURNING id, user_name as username
        "#
    )
    .bind(&req.username)
    .bind(&req.email)
    .bind(&password_hash)
    .fetch_one(&pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db_err) => {
            if db_err.code().as_deref() == Some("23505") {
                AppError::Conflict("Username or email already exists".into())
            } else {
                AppError::Database(e)
            }
        }
        _ => AppError::Database(e),
    })?;
    
    let token = create_token(user.id, &user.username)?;

    // ── ActivityPub: provision a keypair + AP identity for the new user ──
    crate::activitypub::provision_local_actor(&pool, "user", user.id).await?;

    Ok(Json(AuthResponse {
        user_id: user.id,
        username: user.username,
        token,
    }))
}

pub async fn login(
    State(pool): State<PgPool>,
    Json(req): Json<LoginRequest>,
) -> AppResult<Json<AuthResponse>> {
    let user = sqlx::query_as::<_, LoginUserRow>(
        r#"
        SELECT id, user_name as username, password_hash, banned
        FROM "user"
        WHERE user_name = $1
        "#
    )
    .bind(&req.username)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::Unauthorized)?;
    
    if user.banned {
        return Err(AppError::Forbidden("Forbidden".to_string()));
    }
    
    let valid = verify_password(&req.password, &user.password_hash)?;
    if !valid {
        return Err(AppError::Unauthorized);
    }

    let token = create_token(user.id, &user.username)?;

    // ── ActivityPub: provision a keypair + AP identity for the user ──
    crate::activitypub::provision_local_actor(&pool, "user", user.id).await?;

    Ok(Json(AuthResponse {
        user_id: user.id,
        username: user.username,
        token,
    }))
}

// Get current user profile (requires auth)
pub async fn me(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
) -> AppResult<Json<serde_json::Value>> {
    let user = sqlx::query_as::<_, UserRow>(
        r#"SELECT id, user_name as username FROM "user" WHERE id = $1"#
    )
    .bind(auth_user.user_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("User not found".into()))?;
    
    Ok(Json(serde_json::json!({
        "user_id": user.id,
        "username": user.username,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hash_and_verify_password() {
        let password = "test_password_123";
        let hash = hash_password(password).unwrap();
        assert!(verify_password(password, &hash).unwrap());
        assert!(!verify_password("wrong_password", &hash).unwrap());
    }

    #[test]
    fn test_password_too_short() {
        assert!(hash_password("short").is_ok()); // hash succeeds, validation is at API level
    }
}
