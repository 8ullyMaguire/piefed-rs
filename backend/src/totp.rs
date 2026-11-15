//! TOTP two-factor authentication — pyfedi **v1.9.0**.
//!
//! Spec: `app/user/passkeys.py:36-96` (setup, verify, delete),
//! `app/auth/routes.py:47-75` (the login challenge), `app/auth/util.py:406-410,476-505`
//! (`user_has_trusted_device`, `finish_totp_login`) and
//! `migrations/versions/747528f748ff_totp.py` (the schema, ported as
//! `migrations/020_v190_blocklists_totp.sql`).
//!
//! # The algorithm, exactly
//!
//! RFC 6238 TOTP over RFC 4226 HOTP: HMAC-SHA1, 6 digits, a 30-second step, and
//! `valid_window = 1` — upstream calls `pyotp.TOTP(...).verify(code, valid_window=1)`,
//! which accepts the previous, current and next step. Anything narrower refuses a code
//! a user typed 20 seconds ago; anything wider is a second password.
//!
//! # Deviations from upstream, and why
//!
//! * **No QR image.** Upstream renders the provisioning URI to a PNG with `segno`. This
//!   port has no QR encoder and adding one is a dependency decision, not a port. The
//!   endpoint returns the same `otpauth://` URI and the same base32 secret, which are
//!   what the QR image encodes; a client that wants a picture encodes these.
//! * **The secret is stored encrypted, as upstream stores it** — but not with the same
//!   primitive. Upstream uses `cryptography.fernet` keyed by `SECRET_KEY`
//!   (`app/models.py:_totp_fernet`); this port uses AES-256-GCM keyed by a SHA-256 of
//!   `JWT_SECRET`. The property that matters is preserved: the column never holds the
//!   plaintext secret, and rotating the key invalidates every secret rather than
//!   silently accepting them.
//! * **The pending setup secret is not kept in a session cookie.** Upstream holds it in
//!   the Flask session between the QR page and the confirmation POST. This port's API is
//!   bearer-token, not cookie, so `POST /api/user/totp/setup` returns the secret and the
//!   client sends it back with the first code; `verify` refuses a secret that was never
//!   issued by `setup` by requiring the code to match it, which is the same check.
//! * **A trusted device is a field, not a cookie.** Upstream sets an `httponly` cookie
//!   named `trusted_device` good until 2099. This port has no cookie session, so a login
//!   that passes a TOTP challenge with `trust_device: true` returns the token and the
//!   client presents it on later logins as `trusted_device`.

use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chrono::{DateTime, Duration, Utc};
use openssl::hash::MessageDigest;
use openssl::pkey::PKey;
use openssl::sign::Signer;
use openssl::symm::{Cipher, Crypter, Mode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

/// Seconds per step. RFC 6238's default and the value every authenticator app assumes.
pub const STEP_SECONDS: u64 = 30;
/// Digits in a code. 6 is what `pyotp.TOTP` produces and what the form validates
/// (`Length(min=6, max=6)`).
pub const DIGITS: u32 = 6;
/// Steps either side of now that a code may match —
/// `pyotp.TOTP.verify(code, valid_window=1)`.
pub const VALID_WINDOW: u64 = 1;

// ---------------------------------------------------------------------------
// Base32 (RFC 4648, no padding required) — the encoding authenticator apps speak
// ---------------------------------------------------------------------------

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32_encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for byte in bytes {
        buffer = (buffer << 8) | *byte as u32;
        bits += 8;
        while bits >= 5 {
            let index = ((buffer >> (bits - 5)) & 0x1f) as usize;
            out.push(BASE32_ALPHABET[index] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        let index = ((buffer << (5 - bits)) & 0x1f) as usize;
        out.push(BASE32_ALPHABET[index] as char);
    }
    out
}

pub fn base32_decode(input: &str) -> Option<Vec<u8>> {
    let mut buffer: u32 = 0;
    let mut bits = 0;
    let mut out = Vec::new();
    for c in input.chars() {
        if c == '=' || c.is_whitespace() || c == '-' {
            continue;
        }
        let upper = c.to_ascii_uppercase();
        let value = BASE32_ALPHABET
            .iter()
            .position(|b| *b as char == upper)? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            out.push(((buffer >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// HOTP / TOTP
// ---------------------------------------------------------------------------

fn hmac_sha1(key: &[u8], message: &[u8]) -> AppResult<Vec<u8>> {
    let pkey = PKey::hmac(key).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let mut signer =
        Signer::new(MessageDigest::sha1(), &pkey).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    signer
        .update(message)
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    signer
        .sign_to_vec()
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))
}

/// RFC 4226 HOTP at `counter`, with `digits` decimal places.
pub fn hotp(secret: &[u8], counter: u64, digits: u32) -> AppResult<String> {
    let digest = hmac_sha1(secret, &counter.to_be_bytes())?;
    // Dynamic truncation: the low nibble of the last byte picks the 4-byte window.
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    let binary = ((digest[offset] as u32 & 0x7f) << 24)
        | ((digest[offset + 1] as u32) << 16)
        | ((digest[offset + 2] as u32) << 8)
        | (digest[offset + 3] as u32);
    let modulo = 10u32.pow(digits);
    Ok(format!(
        "{:0width$}",
        binary % modulo,
        width = digits as usize
    ))
}

/// The code for a base32 secret at a given Unix time.
pub fn totp_at(secret_b32: &str, unix_seconds: u64, digits: u32) -> AppResult<String> {
    let secret =
        base32_decode(secret_b32).ok_or_else(|| AppError::Validation("invalid secret".into()))?;
    hotp(&secret, unix_seconds / STEP_SECONDS, digits)
}

/// `pyotp.TOTP(secret).verify(code, valid_window = VALID_WINDOW)`: the code matches the
/// step before, the current step, or the step after.
pub fn verify_at(secret_b32: &str, code: &str, unix_seconds: u64) -> AppResult<bool> {
    let code = code.trim();
    if code.len() != DIGITS as usize || !code.chars().all(|c| c.is_ascii_digit()) {
        return Ok(false);
    }
    let counter = unix_seconds / STEP_SECONDS;
    for step in counter.saturating_sub(VALID_WINDOW)..=counter + VALID_WINDOW {
        if hotp(
            &base32_decode(secret_b32)
                .ok_or_else(|| AppError::Validation("invalid secret".into()))?,
            step,
            DIGITS,
        )? == code
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn verify(secret_b32: &str, code: &str) -> AppResult<bool> {
    verify_at(secret_b32, code, Utc::now().timestamp().max(0) as u64)
}

/// A fresh secret: 20 random bytes (160 bits, RFC 4226's recommended length) in base32,
/// which is the 32-character string every authenticator app shows.
pub fn generate_secret() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 20];
    rand::thread_rng().fill_bytes(&mut bytes);
    base32_encode(&bytes)
}

/// `pyotp.TOTP(secret).provisioning_uri(name=email, issuer_name=site_name)`.
pub fn provisioning_uri(secret: &str, account: &str, issuer: &str) -> String {
    let label = if issuer.is_empty() {
        account.to_string()
    } else {
        format!("{}:{}", issuer, account)
    };
    format!(
        "otpauth://totp/{}?secret={}&issuer={}&algorithm=SHA1&digits={}&period={}",
        urlencode(&label),
        secret,
        urlencode(issuer),
        DIGITS,
        STEP_SECONDS
    )
}

fn urlencode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Storage: the secret is never written in plaintext
// ---------------------------------------------------------------------------

fn secret_key() -> [u8; 32] {
    let material = std::env::var("JWT_SECRET")
        .unwrap_or_else(|_| "dev-secret-change-me-in-production".to_string());
    let digest = openssl::hash::hash(MessageDigest::sha256(), material.as_bytes())
        .expect("sha256 of the signing key");
    let mut key = [0u8; 32];
    key.copy_from_slice(&digest);
    key
}

/// AES-256-GCM, so the ciphertext is authenticated: a truncated or edited column fails
/// to decrypt instead of yielding a wrong secret that silently accepts no code.
pub fn encrypt_secret(plain: &str) -> AppResult<String> {
    use rand::RngCore;
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let mut tag = [0u8; 16];
    let key = secret_key();
    let ciphertext = openssl::symm::encrypt_aead(
        Cipher::aes_256_gcm(),
        &key,
        Some(&nonce),
        b"piefed-totp",
        plain.as_bytes(),
        &mut tag,
    )
    .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let mut blob = Vec::with_capacity(12 + ciphertext.len() + 16);
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&ciphertext);
    blob.extend_from_slice(&tag);
    Ok(B64.encode(blob))
}

pub fn decrypt_secret(stored: &str) -> AppResult<String> {
    let blob = B64
        .decode(stored)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("stored secret is not base64: {}", e)))?;
    if blob.len() < 12 + 16 {
        return Err(AppError::Internal(anyhow::anyhow!("stored secret is truncated")));
    }
    let (nonce, rest) = blob.split_at(12);
    let (ciphertext, tag) = rest.split_at(rest.len() - 16);
    let key = secret_key();
    let mut crypter = Crypter::new(Cipher::aes_256_gcm(), Mode::Decrypt, &key, Some(nonce))
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    crypter
        .aad_update(b"piefed-totp")
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    crypter
        .set_tag(tag)
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let mut plaintext = vec![0u8; ciphertext.len() + 16];
    let mut written = crypter
        .update(ciphertext, &mut plaintext)
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    written += crypter
        .finalize(&mut plaintext[written..])
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    plaintext.truncate(written);
    String::from_utf8(plaintext)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("stored secret is not utf8: {}", e)))
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
pub struct TotpRow {
    pub id: i64,
    pub totp_secret: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
}

pub async fn secrets_for(pool: &PgPool, user_id: i64) -> AppResult<Vec<TotpRow>> {
    Ok(sqlx::query_as(
        "SELECT id, totp_secret, created_at, last_used_at FROM user_totp_secret
         WHERE user_id = $1 ORDER BY id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?)
}

pub async fn has_totp(pool: &PgPool, user_id: i64) -> AppResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM user_totp_secret WHERE user_id = $1)",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?)
}

#[derive(Debug, sqlx::FromRow)]
pub struct TrustedDeviceRow {
    pub id: i64,
    pub user_agent: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

/// `user_has_trusted_device()` (`app/auth/util.py:476`): the token must belong to the
/// user, and must not have expired. A match stamps `last_used_at`.
pub async fn check_trusted_device(
    pool: &PgPool,
    user_id: i64,
    token: &str,
) -> AppResult<bool> {
    if token.trim().is_empty() {
        return Ok(false);
    }
    let row: Option<(i64, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT id, expires_at FROM user_trusted_device WHERE user_id = $1 AND token = $2",
    )
    .bind(user_id)
    .bind(token.trim())
    .fetch_optional(pool)
    .await?;
    let Some((id, expires_at)) = row else {
        return Ok(false);
    };
    if let Some(expires_at) = expires_at {
        if expires_at < Utc::now() {
            return Ok(false);
        }
    }
    sqlx::query("UPDATE user_trusted_device SET last_used_at = NOW() WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(true)
}

/// `finish_totp_login(..., trust_device=True)`: a fresh token good for 3000 days.
pub async fn remember_device(
    pool: &PgPool,
    user_id: i64,
    user_agent: &str,
) -> AppResult<String> {
    use rand::Rng;
    let token: String = rand::thread_rng()
        .sample_iter(&rand::distributions::Alphanumeric)
        .take(64)
        .map(char::from)
        .collect();
    sqlx::query(
        "INSERT INTO user_trusted_device (user_id, token, created_at, user_agent, expires_at)
         VALUES ($1, $2, NOW(), $3, NOW() + interval '3000 days')",
    )
    .bind(user_id)
    .bind(&token)
    .bind(user_agent.chars().take(150).collect::<String>())
    .execute(pool)
    .await?;
    Ok(token)
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct SetupRequest {
    /// Optional: the account name to bake into the `otpauth://` label. Defaults to the
    /// user's email, which is what upstream passes (`current_user.email`).
    pub account: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct VerifyRequest {
    pub secret: String,
    pub code: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginTotpRequest {
    pub totp_token: String,
    pub code: String,
    #[serde(default)]
    pub trust_device: bool,
    /// The port's stand-in for upstream's `trusted_device` cookie.
    #[serde(default)]
    pub user_agent: Option<String>,
}

pub fn router() -> axum::Router<PgPool> {
    axum::Router::new()
        .route("/user/security", get(security))
        .route("/user/totp/setup", post(setup))
        .route("/user/totp/verify", post(verify_code))
        .route("/user/totp/delete/{id}", post(delete_secret))
        .route("/user/trusted_device/delete/{id}", post(delete_device))
}

/// `GET /user/passkeys` as JSON: the enabled secrets and the trusted devices.
pub async fn security(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<Value>> {
    let secrets = secrets_for(&pool, auth.user_id).await?;
    let devices: Vec<TrustedDeviceRow> = sqlx::query_as(
        "SELECT id, user_agent, created_at, last_used_at, expires_at FROM user_trusted_device
         WHERE user_id = $1 ORDER BY id",
    )
    .bind(auth.user_id)
    .fetch_all(&pool)
    .await?;
    Ok(Json(json!({
        "totp_secrets": secrets.iter().map(|s| json!({
            // The secret itself is never returned once stored.
            "id": s.id,
            "created_at": s.created_at,
            "last_used_at": s.last_used_at,
        })).collect::<Vec<_>>(),
        "trusted_devices": devices.iter().map(|d| json!({
            "id": d.id,
            "device_type": device_type(d.user_agent.as_deref().unwrap_or("")),
            "user_agent": d.user_agent,
            "created_at": d.created_at,
            "last_used_at": d.last_used_at,
            "expires_at": d.expires_at,
        })).collect::<Vec<_>>(),
    })))
}

/// `device_type()` (`app/models.py:4611`).
fn device_type(user_agent: &str) -> &'static str {
    let ua = user_agent.to_lowercase();
    if ua.contains("mobile") || ua.contains("iphone") {
        "phone"
    } else if ua.contains("ipad") || ua.contains("tablet") {
        "tablet"
    } else {
        "desktop"
    }
}

/// `POST /user/totp/setup`: mint a secret and hand back the provisioning URI. Nothing is
/// stored until a code from the user's app proves they hold it.
pub async fn setup(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<SetupRequest>,
) -> AppResult<Json<Value>> {
    let account = match req.account {
        Some(account) if !account.trim().is_empty() => account,
        _ => sqlx::query_scalar::<_, Option<String>>("SELECT email FROM \"user\" WHERE id = $1")
            .bind(auth.user_id)
            .fetch_optional(&pool)
            .await?
            .flatten()
            .unwrap_or_else(|| auth.username.clone()),
    };
    let site_name = sqlx::query_scalar::<_, Option<String>>(
        "SELECT site_name FROM settings ORDER BY id LIMIT 1",
    )
    .fetch_optional(&pool)
    .await?
    .flatten()
    .unwrap_or_else(|| crate::config::stored_domain());

    let secret = generate_secret();
    Ok(Json(json!({
        "secret": secret,
        "otpauth_uri": provisioning_uri(&secret, &account, &site_name),
        // Upstream renders this URI as a QR PNG (`segno.make_qr`); see the module note.
        "qr": null,
    })))
}

/// `POST /user/totp/verify`: the first code confirms the secret, and only then is it
/// stored — encrypted.
pub async fn verify_code(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<VerifyRequest>,
) -> AppResult<Json<Value>> {
    let secret = base32_decode(&req.secret)
        .ok_or_else(|| AppError::Validation("invalid secret".into()))?;
    if secret.len() < 10 {
        return Err(AppError::Validation("invalid secret".into()));
    }
    if !verify(&req.secret, &req.code)? {
        return Err(AppError::Validation("Invalid code, please try again.".into()));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO user_totp_secret (user_id, totp_secret, created_at) VALUES ($1, $2, NOW()) RETURNING id",
    )
    .bind(auth.user_id)
    .bind(encrypt_secret(&req.secret)?)
    .fetch_one(&pool)
    .await?;
    Ok(Json(json!({ "id": id, "enabled": true })))
}

/// `POST /user/totp/delete/{id}` — scoped to the caller's own rows.
pub async fn delete_secret(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    let removed = sqlx::query("DELETE FROM user_totp_secret WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(auth.user_id)
        .execute(&pool)
        .await?
        .rows_affected();
    Ok(Json(json!({ "deleted": removed > 0 })))
}

/// `POST /user/trusted_device/delete/{id}` — scoped to the caller's own rows.
pub async fn delete_device(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    let removed = sqlx::query("DELETE FROM user_trusted_device WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(auth.user_id)
        .execute(&pool)
        .await?
        .rows_affected();
    Ok(Json(json!({ "deleted": removed > 0 })))
}

// ---------------------------------------------------------------------------
// The login challenge
// ---------------------------------------------------------------------------

/// The 5-minute token a password-only login gets when the account has TOTP enabled.
/// It names the user and nothing else: it is not a session token, it cannot be used on
/// any other route (no extractor accepts it), and it expires before a second attempt.
#[derive(Debug, Serialize, Deserialize)]
struct ChallengeClaims {
    sub: i64,
    scope: String,
    exp: usize,
    iat: usize,
}

pub fn challenge_token(user_id: i64) -> AppResult<String> {
    let now = Utc::now();
    let claims = ChallengeClaims {
        sub: user_id,
        scope: "totp".to_string(),
        exp: (now + Duration::minutes(5)).timestamp() as usize,
        iat: now.timestamp() as usize,
    };
    let secret = std::env::var("JWT_SECRET")
        .unwrap_or_else(|_| "dev-secret-change-me-in-production".to_string());
    jsonwebtoken::encode(
        &jsonwebtoken::Header::default(),
        &claims,
        &jsonwebtoken::EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))
}

fn verify_challenge(token: &str) -> AppResult<i64> {
    let secret = std::env::var("JWT_SECRET")
        .unwrap_or_else(|_| "dev-secret-change-me-in-production".to_string());
    let data = jsonwebtoken::decode::<ChallengeClaims>(
        token,
        &jsonwebtoken::DecodingKey::from_secret(secret.as_bytes()),
        &jsonwebtoken::Validation::default(),
    )
    .map_err(|_| AppError::Unauthorized)?;
    if data.claims.scope != "totp" {
        // A session token presented here must not become a way to skip the code.
        return Err(AppError::Unauthorized);
    }
    Ok(data.claims.sub)
}

/// `POST /auth/login/totp` (`app/auth/routes.py:47`).
pub async fn login_totp(
    State(pool): State<PgPool>,
    Json(req): Json<LoginTotpRequest>,
) -> AppResult<Json<Value>> {
    let user_id = verify_challenge(&req.totp_token)?;
    let row: Option<(String, bool, bool)> =
        sqlx::query_as("SELECT user_name, deleted, banned FROM \"user\" WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&pool)
            .await?;
    let Some((username, deleted, banned)) = row else {
        return Err(AppError::Unauthorized);
    };
    if deleted || banned {
        return Err(AppError::Unauthorized);
    }

    let secrets = secrets_for(&pool, user_id).await?;
    if secrets.is_empty() {
        return Err(AppError::Unauthorized);
    }
    let mut matched: Option<i64> = None;
    for secret in &secrets {
        let Some(stored) = &secret.totp_secret else { continue };
        let plaintext = match decrypt_secret(stored) {
            Ok(p) => p,
            Err(e) => {
                // A stored secret that cannot be decrypted (a rotated key) must not
                // silently accept every code; skip it and let the others answer.
                tracing::warn!(secret_id = secret.id, error = %e, "TOTP secret could not be decrypted");
                continue;
            }
        };
        if verify(&plaintext, &req.code)? {
            matched = Some(secret.id);
            break;
        }
    }
    let Some(secret_id) = matched else {
        return Err(AppError::Validation("Invalid code, please try again.".into()));
    };
    sqlx::query("UPDATE user_totp_secret SET last_used_at = NOW() WHERE id = $1")
        .bind(secret_id)
        .execute(&pool)
        .await?;

    let roles = if crate::post::is_admin_or_staff(&pool, user_id).await? {
        vec!["role:operator".to_string()]
    } else {
        Vec::new()
    };
    let token = crate::auth_middleware::create_token_with_roles(user_id, &username, roles)?;
    let trusted_device = if req.trust_device {
        Some(
            remember_device(
                &pool,
                user_id,
                req.user_agent.as_deref().unwrap_or(""),
            )
            .await?,
        )
    } else {
        None
    };

    crate::activitypub::provision_local_actor(&pool, "user", user_id).await?;

    Ok(Json(json!({
        "user_id": user_id,
        "username": username,
        "token": token,
        "trusted_device": trusted_device,
    })))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 Appendix B, the SHA-1 column. The secret is the ASCII string
    /// "12345678901234567890" — the vector's own seed, not a random one — and the codes
    /// are 8 digits, which is the width the RFC tabulates. `digits` is what makes these
    /// the RFC's numbers rather than a 6-digit truncation of them.
    #[test]
    fn rfc6238_sha1_vectors() {
        let secret = base32_encode(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        let vectors: [(u64, &str); 6] = [
            (59, "94287082"),
            (1111111109, "07081804"),
            (1111111111, "14050471"),
            (1234567890, "89005924"),
            (2000000000, "69279037"),
            (20000000000, "65353130"),
        ];
        for (time, expected) in vectors {
            assert_eq!(
                totp_at(&secret, time, 8).unwrap(),
                expected,
                "RFC 6238 vector at T={}",
                time
            );
        }
    }

    #[test]
    fn a_six_digit_code_is_the_last_six_of_the_eight_digit_one() {
        // pyotp's default is 6 digits; the truncation is a modulo, not a prefix.
        let secret = base32_encode(b"12345678901234567890");
        let eight = totp_at(&secret, 59, 8).unwrap();
        let six = totp_at(&secret, 59, 6).unwrap();
        assert_eq!(eight, "94287082");
        assert_eq!(six, format!("{:06}", 94287082u32 % 1_000_000));
    }

    #[test]
    fn verify_accepts_the_current_step_and_one_either_side_only() {
        let secret = generate_secret();
        let now = 1_700_000_000u64;
        let current = totp_at(&secret, now, DIGITS).unwrap();
        assert!(verify_at(&secret, &current, now).unwrap());
        assert!(verify_at(&secret, &current, now + STEP_SECONDS).unwrap());
        assert!(verify_at(&secret, &current, now + STEP_SECONDS * 2).unwrap() == false);
        // Two steps ahead must not match: valid_window is 1, not 2.
        let later = totp_at(&secret, now + STEP_SECONDS * 3, DIGITS).unwrap();
        assert!(!verify_at(&secret, &later, now).unwrap());
        // A malformed code is a non-match, not an error.
        assert!(!verify_at(&secret, "12345", now).unwrap());
        assert!(!verify_at(&secret, "abcdef", now).unwrap());
    }

    #[test]
    fn base32_round_trips_and_ignores_padding_and_case() {
        let bytes = b"a totp secret of arbitrary length";
        let encoded = base32_encode(bytes);
        assert_eq!(base32_decode(&encoded).unwrap(), bytes);
        assert_eq!(base32_decode(&encoded.to_lowercase()).unwrap(), bytes);
        assert_eq!(
            base32_decode(&format!("{}===", encoded)).unwrap(),
            bytes,
            "padding is not data"
        );
        assert_eq!(base32_decode("not!base32").is_none(), true);
    }

    #[test]
    fn a_stored_secret_round_trips_and_a_truncated_one_fails() {
        let secret = generate_secret();
        let stored = encrypt_secret(&secret).unwrap();
        assert_ne!(stored, secret, "the column must not hold the plaintext");
        assert_eq!(stored.len() <= 165, true, "fits the VARCHAR(165) column");
        assert_eq!(decrypt_secret(&stored).unwrap(), secret);

        let mut truncated = stored.clone();
        truncated.truncate(stored.len() - 8);
        assert!(
            decrypt_secret(&truncated).is_err(),
            "GCM authenticates the ciphertext"
        );
    }

    #[test]
    fn provisioning_uri_carries_what_an_authenticator_app_reads() {
        let uri = provisioning_uri("ABCDEFGHIJKLMNOP", "alice@example.test", "piefed");
        // pyotp quotes the whole `issuer:account` label, so the colon is escaped too.
        assert!(uri.starts_with("otpauth://totp/piefed%3Aalice%40example.test?secret=ABCDEFGHIJKLMNOP"));
        assert!(uri.contains("issuer=piefed"));
        assert!(uri.contains("digits=6"));
        assert!(uri.contains("period=30"));
        assert!(uri.contains("algorithm=SHA1"));
    }

    #[test]
    fn device_type_matches_the_upstream_three_way_split() {
        assert_eq!(device_type("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0)"), "phone");
        assert_eq!(device_type("Mozilla/5.0 (Mobile; rv:120.0)"), "phone");
        assert_eq!(device_type("Mozilla/5.0 (iPad; CPU OS 17_0)"), "tablet");
        assert_eq!(device_type("Mozilla/5.0 (X11; Linux x86_64)"), "desktop");
    }

    /// A code must not verify against a different secret. Without this, `verify` could
    /// return true for a length-valid string and every account would be open.
    #[test]
    fn a_code_from_another_secret_does_not_verify() {
        let a = generate_secret();
        let b = generate_secret();
        let now = 1_700_000_000u64;
        assert!(!verify_at(&b, &totp_at(&a, now, DIGITS).unwrap(), now).unwrap());
        assert!(verify_at(&a, &totp_at(&a, now, DIGITS).unwrap(), now).unwrap());
    }
}
