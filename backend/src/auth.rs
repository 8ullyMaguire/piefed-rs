use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{extract::{Path, State}, http::HeaderMap, response::Redirect, Json};
use chrono::Utc;
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::auth_middleware::{create_token, create_token_with_roles, revoke_token, AuthUser};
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
    /// The port's stand-in for upstream's `trusted_device` cookie: a token handed out by
    /// `login_totp` when the user ticked "trust this device"
    /// (`app/auth/util.py:476`).
    #[serde(default)]
    pub trusted_device: Option<String>,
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

#[derive(Debug, Deserialize)]
pub struct EmailRequest {
    pub email: String,
}

#[derive(Debug, Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub new_password: String,
}

#[derive(Debug, Deserialize)]
pub struct VerifyEmailRequest {
    pub token: String,
}

#[derive(Debug, Serialize)]
pub struct ResetTokenResponse {
    pub message: String,
    pub token: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct MessageResponse {
    pub message: String,
}

pub(crate) fn hash_password(password: &str) -> Result<String, AppError> {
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

pub(crate) fn jwt_secret() -> String {
    std::env::var("JWT_SECRET").unwrap_or_else(|_| "dev-secret-change-me-in-production".to_string())
}

pub async fn register(
    State(pool): State<PgPool>,
    Json(req): Json<RegisterRequest>,
) -> AppResult<Json<AuthResponse>> {
    // Validate input
    if req.username.len() < 3 || req.username.len() > 255 {
        return Err(AppError::Validation(
            "Username must be 3-255 characters".into(),
        ));
    }
    if req.password.len() < 8 {
        return Err(AppError::Validation(
            "Password must be at least 8 characters".into(),
        ));
    }
    if !req.email.contains('@') {
        return Err(AppError::Validation("Invalid email address".into()));
    }

    let password_hash = hash_password(&req.password)?;

    // Stamp the instance the new account belongs to. Upstream stamps it on
    // every local user (`user.instance_id`, app/shared/post.py:208 relies on
    // it for the author of a post), and the port's own post/reply stamps copy
    // the author's instance -- so a local user with no instance_id is a user
    // whose posts claim to come from nowhere.
    let local_instance = crate::post::stamp_local_instance(&mut *pool.acquire().await?).await?;

    let user = sqlx::query_as::<_, UserRow>(
        r#"
        INSERT INTO "user" (user_name, email, password_hash, instance_id, verified, created, last_seen)
        VALUES ($1, $2, $3, $4, TRUE, NOW(), NOW())
        RETURNING id, user_name as username
        "#,
    )
    .bind(&req.username)
    .bind(&req.email)
    .bind(&password_hash)
    .bind(local_instance)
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
) -> AppResult<Json<serde_json::Value>> {
    let user = sqlx::query_as::<_, LoginUserRow>(
        r#"
        SELECT id, user_name as username, password_hash, banned
        FROM "user"
        WHERE user_name = $1
        "#,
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

    // Two-factor, checked before any token is minted (`app/auth/util.py:406-410`):
    // a password is the first factor, and the second one is asked for by a challenge
    // token that no other route accepts. A trusted device skips it, exactly as
    // upstream's cookie does.
    if crate::totp::has_totp(&pool, user.id).await? {
        let trusted = match req.trusted_device.as_deref() {
            Some(token) => crate::totp::check_trusted_device(&pool, user.id, token).await?,
            None => false,
        };
        if !trusted {
            return Ok(Json(serde_json::json!({
                "totp_required": true,
                "totp_token": crate::totp::challenge_token(user.id)?,
            })));
        }
    }

    let roles = roles_of(&pool, user.id).await?;
    let token = create_token_with_roles(user.id, &user.username, roles)?;

    // ── ActivityPub: provision a keypair + AP identity for the user ──
    crate::activitypub::provision_local_actor(&pool, "user", user.id).await?;

    Ok(Json(serde_json::json!({
        "user_id": user.id,
        "username": user.username,
        "token": token,
    })))
}


/// The role claims this user's token should carry.
///
/// The substrate has exactly one privilege ladder and it is already declared: `post::is_admin_or_staff`, which carries
/// upstream's rule (user 1 is an admin unconditionally, otherwise the `Admin`/`Staff` role). This function does not
/// re-derive it — a second admin query is a second answer to "who may do this", and the suite fails the first time one
/// appears (see `tests/moderator_check_tests.rs`). It only translates that one answer into the claim consumers read.
///
/// A user who is not an admin gets **no** claim, not a default one: absence means "plain user", and every consumer must
/// treat a token with no claims as a reader's token.
async fn roles_of(pool: &PgPool, user_id: i64) -> Result<Vec<String>, AppError> {
    if crate::post::is_admin_or_staff(pool, user_id).await? {
        Ok(vec!["role:operator".to_string()])
    } else {
        Ok(Vec::new())
    }
}

// Get current user profile (requires auth)
pub async fn me(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
) -> AppResult<Json<serde_json::Value>> {
    let user = sqlx::query_as::<_, UserRow>(
        r#"SELECT id, user_name as username FROM "user" WHERE id = $1"#,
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

/// POST /api/auth/logout — revoke the presented Bearer token.
/// The token is added to `revoked_token`; AuthUser rejects it on subsequent requests.
pub async fn logout(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    headers: HeaderMap,
) -> AppResult<Json<MessageResponse>> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or(AppError::Unauthorized)?;

    revoke_token(&pool, auth_user.user_id, token).await?;

    Ok(Json(MessageResponse {
        message: "Logged out".into(),
    }))
}

/// POST /api/auth/reset-password-request — generate a signed reset token for the user
/// with the given email. Always returns a generic success message (no user enumeration),
/// but includes the token in the response when the user exists (dev/email-less port).
pub async fn reset_password_request(
    State(pool): State<PgPool>,
    Json(req): Json<EmailRequest>,
) -> AppResult<Json<ResetTokenResponse>> {
    let email = req.email.trim().to_lowercase();
    if !email.contains('@') {
        return Err(AppError::Validation("Invalid email address".into()));
    }

    let user = sqlx::query_as::<_, UserRow>(
        r#"SELECT id, user_name as username FROM "user" WHERE LOWER(email) = $1 AND deleted = FALSE"#,
    )
    .bind(&email)
    .fetch_optional(&pool)
    .await?;

    let Some(user) = user else {
        return Ok(Json(ResetTokenResponse {
            message: "If an account with that email exists, a reset link has been sent".into(),
            token: None,
        }));
    };

    let secret = jwt_secret();
    let now = Utc::now().timestamp() as usize;
    let expires = now + 600; // 10 minutes

    let claims = serde_json::json!({
        "reset_password": user.id,
        "exp": expires,
        "iat": now,
    });

    let token = encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to create reset token: {}", e)))?;

    Ok(Json(ResetTokenResponse {
        message: "If an account with that email exists, a reset link has been sent".into(),
        token: Some(token),
    }))
}

/// POST /api/auth/reset-password — validate the reset token and set a new password.
pub async fn reset_password(
    State(pool): State<PgPool>,
    Json(req): Json<ResetPasswordRequest>,
) -> AppResult<Json<MessageResponse>> {
    if req.new_password.len() < 8 {
        return Err(AppError::Validation(
            "Password must be at least 8 characters".into(),
        ));
    }

    let secret = jwt_secret();
    let data = decode::<serde_json::Value>(
        &req.token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &Validation::default(),
    )
    .map_err(|_| AppError::BadRequest("Invalid or expired reset token".into()))?;

    let user_id = data.claims.get("reset_password").and_then(|v| v.as_i64());
    let Some(user_id) = user_id else {
        return Err(AppError::BadRequest(
            "Invalid or expired reset token".into(),
        ));
    };

    // Confirm the user still exists
    let exists = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM "user" WHERE id = $1 AND deleted = FALSE)"#,
    )
    .bind(user_id)
    .fetch_one(&pool)
    .await?;
    if !exists {
        return Err(AppError::BadRequest(
            "Invalid or expired reset token".into(),
        ));
    }

    let password_hash = hash_password(&req.new_password)?;
    sqlx::query(r#"UPDATE "user" SET password_hash = $1 WHERE id = $2"#)
        .bind(&password_hash)
        .bind(user_id)
        .execute(&pool)
        .await?;

    Ok(Json(MessageResponse {
        message: "Password has been reset".into(),
    }))
}

/// POST /api/auth/verify-email-request — set a verification token on the user's
/// account (mimics sending a verification email; token returned for dev/testing).
pub async fn verify_email_request(
    State(pool): State<PgPool>,
    Json(req): Json<EmailRequest>,
) -> AppResult<Json<ResetTokenResponse>> {
    let email = req.email.trim().to_lowercase();
    if !email.contains('@') {
        return Err(AppError::Validation("Invalid email address".into()));
    }

    let user = sqlx::query_as::<_, UserRow>(
        r#"SELECT id, user_name as username FROM "user" WHERE LOWER(email) = $1 AND deleted = FALSE"#,
    )
    .bind(&email)
    .fetch_optional(&pool)
    .await?;

    let Some(user) = user else {
        return Ok(Json(ResetTokenResponse {
            message: "If an account with that email exists, a verification link has been sent"
                .into(),
            token: None,
        }));
    };

    let token = uuid::Uuid::new_v4().to_string();
    sqlx::query(r#"UPDATE "user" SET verification_token = $1 WHERE id = $2"#)
        .bind(&token)
        .bind(user.id)
        .execute(&pool)
        .await?;
    let _ = crate::email::send_verification_email(&pool, user.id).await;

    Ok(Json(ResetTokenResponse {
        message: "If an account with that email exists, a verification link has been sent".into(),
        token: Some(token),
    }))
}

/// POST /api/auth/verify-email — validate the verification token and mark the
/// user's email as verified.
pub async fn verify_email(
    State(pool): State<PgPool>,
    Json(req): Json<VerifyEmailRequest>,
) -> AppResult<Json<MessageResponse>> {
    let token = req.token.trim();
    if token.is_empty() {
        return Err(AppError::BadRequest(
            "Verification token is required".into(),
        ));
    }

    let user = sqlx::query_as::<_, UserRow>(
        r#"SELECT id, user_name as username FROM "user" WHERE verification_token = $1"#,
    )
    .bind(token)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::BadRequest("Invalid verification token".into()))?;

    sqlx::query(r#"UPDATE "user" SET verified = TRUE, verification_token = NULL WHERE id = $1"#)
        .bind(user.id)
        .execute(&pool)
        .await?;

    Ok(Json(MessageResponse {
        message: "Email verified".into(),
    }))
}

/// GET /verify_email/{token} — the link in the verification email
/// (`app/auth/routes.py:187`). Invalid tokens and banned accounts land on the
/// index; an already-verified account lands on login; a live token verifies
/// once and rotates the token so a replayed URL cannot verify again.
pub async fn verify_email_link(
    State(pool): State<PgPool>,
    Path(token): Path<String>,
) -> Redirect {
    if token.is_empty() {
        return Redirect::to("/");
    }
    let row: Option<(i64, bool, bool)> = sqlx::query_as(
        r#"SELECT id, COALESCE(banned, FALSE), COALESCE(verified, FALSE)
           FROM "user" WHERE verification_token = $1"#,
    )
    .bind(&token)
    .fetch_optional(&pool)
    .await
    .unwrap_or(None);
    let Some((user_id, banned, verified)) = row else {
        return Redirect::to("/");
    };
    if banned {
        return Redirect::to("/");
    }
    if verified {
        return Redirect::to("/login");
    }
    let next_token = uuid::Uuid::new_v4().simple().to_string();
    let _ = sqlx::query(
        r#"UPDATE "user" SET verified = TRUE, verification_token = $1 WHERE id = $2"#,
    )
    .bind(&next_token)
    .bind(user_id)
    .execute(&pool)
    .await;
    Redirect::to("/login")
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
