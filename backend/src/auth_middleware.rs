use axum::{
    extract::{FromRef, FromRequestParts},
    http::request::Parts,
};
use chrono::Utc;
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use openssl::hash::{hash, MessageDigest};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::error::AppError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub sub: i64, // user_id (BIGINT)
    pub username: String,
    pub exp: usize, // expiration timestamp
    pub iat: usize, // issued at timestamp
    /// Estate role claims (`role:operator`, `role:moderator:<site>`, …).
    ///
    /// The issuer is the only place a role can come from: a consumer that keeps its own list disagrees with this one,
    /// and the list that grants is never the one that gets updated. Empty means "no claim", which every reader of this
    /// token must treat as a plain user rather than as a default grant.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub role: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: i64,
    pub username: String,
}

impl AuthUser {
    pub fn from_claims(claims: &Claims) -> Self {
        Self {
            user_id: claims.sub,
            username: claims.username.clone(),
        }
    }
}

// Secret key from env, with fallback for development
fn jwt_secret() -> String {
    std::env::var("JWT_SECRET").unwrap_or_else(|_| {
        tracing::warn!("JWT_SECRET not set, using dev fallback — DO NOT USE IN PRODUCTION");
        "dev-secret-change-me-in-production".to_string()
    })
}

/// SHA-256 hex digest of a raw token string. Used to identify tokens in the
/// `revoked_token` table without storing the raw JWT.
pub fn token_hash(token: &str) -> String {
    let digest = hash(MessageDigest::sha256(), token.as_bytes()).expect("sha256 digest of token");
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Check whether a token (by its hash) has been revoked.
pub async fn is_token_revoked(pool: &PgPool, token: &str) -> Result<bool, AppError> {
    let hash = token_hash(token);
    let revoked: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM revoked_token WHERE token_hash = $1)")
            .bind(&hash)
            .fetch_one(pool)
            .await?;
    Ok(revoked)
}

/// Revoke a token by inserting its hash into `revoked_token`.
pub async fn revoke_token(pool: &PgPool, user_id: i64, token: &str) -> Result<(), AppError> {
    let hash = token_hash(token);
    sqlx::query(
        "INSERT INTO revoked_token (token_hash, user_id, revoked_at) VALUES ($1, $2, NOW())
         ON CONFLICT DO NOTHING",
    )
    .bind(&hash)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub fn create_token(user_id: i64, username: &str) -> Result<String, AppError> {
    create_token_with_roles(user_id, username, Vec::new())
}

/// The same token, carrying the estate's role claims.
///
/// `role` is `role:<name>`; a role the instance does not recognise is still written through verbatim, because deciding
/// what a role *means* belongs to the consuming service, not to the issuer. Callers that have no pool to look roles up
/// keep using `create_token`, and their token is a reader's token — which is the safe direction.
pub fn create_token_with_roles(
    user_id: i64,
    username: &str,
    role: Vec<String>,
) -> Result<String, AppError> {
    let secret = jwt_secret();
    let now = Utc::now();
    let expires = now + chrono::Duration::hours(24);

    let claims = Claims {
        sub: user_id,
        username: username.to_string(),
        iat: now.timestamp() as usize,
        exp: expires.timestamp() as usize,
        role,
    };

    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to create token: {}", e)))
}

pub fn verify_token(token: &str) -> Result<Claims, AppError> {
    let secret = jwt_secret();
    let token_data = decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &Validation::default(),
    )
    .map_err(|_| AppError::InvalidToken)?;

    Ok(token_data.claims)
}

/// Extract the raw Bearer token from the Authorization header, if present.
fn bearer_token(parts: &Parts) -> Option<String> {
    if let Some(auth_header) = parts.headers.get("authorization") {
        if let Ok(auth_str) = auth_header.to_str() {
            if let Some(token) = auth_str.strip_prefix("Bearer ") {
                return Some(token.to_string());
            }
        }
    }
    None
}

// Axum extractor — gets AuthUser from request.
// Validates the JWT and rejects tokens that have been revoked via logout.
impl<S> FromRequestParts<S> for AuthUser
where
    S: Send + Sync,
    PgPool: FromRef<S>,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        // pyfedi v1.9.8 authorise_api_user: every failure is an ApiAuthError
        // (HTTP 401 {"code":401,"message":<name>,"status":"Unauthorized"}).
        let token = bearer_token(parts).ok_or_else(|| AppError::api_auth("incorrect_login"))?;
        let claims = verify_token(&token)
            .map_err(|_| AppError::api_auth("incorrect_login - problem decoding bearer token"))?;
        let pool: PgPool = PgPool::from_ref(state);
        if is_token_revoked(&pool, &token).await? {
            return Err(AppError::api_auth("incorrect_login"));
        }
        let user_state: Option<(bool, bool, bool, Option<String>)> = sqlx::query_as(
            "SELECT COALESCE(verified, FALSE), banned, deleted, ap_id \
             FROM \"user\" WHERE id = $1",
        )
        .bind(claims.sub)
        .fetch_optional(&pool)
        .await?;
        let Some((verified, banned, deleted, ap_id)) = user_state else {
            return Err(AppError::api_auth("incorrect_login"));
        };
        if deleted {
            return Err(AppError::api_auth("deleted"));
        }
        if banned {
            return Err(AppError::api_auth("site_ban"));
        }
        if !verified {
            return Err(AppError::api_auth("email_not_verified"));
        }
        if ap_id.is_some() {
            return Err(AppError::api_auth("incorrect_login"));
        }
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM user_registration \
             WHERE user_name = $1 AND approved = FALSE)",
        )
        .bind(&claims.username)
        .fetch_one(&pool)
        .await?;
        if waiting {
            return Err(AppError::api_auth("registration_application_is_pending"));
        }
        Ok(AuthUser::from_claims(&claims))
    }
}

// Optional auth — returns None if no token or revoked token, Some if valid.
// Never fails: used on public routes where auth is optional.
pub struct OptionalAuthUser(pub Option<AuthUser>);

impl<S> FromRequestParts<S> for OptionalAuthUser
where
    S: Send + Sync,
    PgPool: FromRef<S>,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        match AuthUser::from_request_parts(parts, state).await {
            Ok(user) => Ok(OptionalAuthUser(Some(user))),
            // No usable credential means anonymous on an optional route. A
            // token that is present but fails state checks is also treated as
            // absent here (the route did not require auth); required-auth
            // routes use AuthUser and surface the 401 message.
            Err(AppError::Api { code: 401, .. })
            | Err(AppError::Unauthorized)
            | Err(AppError::InvalidToken) => Ok(OptionalAuthUser(None)),
            Err(e) => Err(e),
        }
    }
}
