//! OAuth / OIDC account connections (`app/auth/routes.py:245-486`,
//! `app/user/routes.py:781-823`, `app/auth/oauth_util.py:137-201`).
//!
//! Upstream renders `user/connect_oauth.html` and flashes messages. The SPA
//! port exposes the same state and disconnect semantics over JSON, plus the
//! OIDC authorization-code flow and the upstream route paths.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use url::Url;

use crate::auth_middleware::{create_token, AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};

fn env_trim(name: &str) -> String {
    std::env::var(name).unwrap_or_default().trim().to_string()
}

fn oidc_name() -> String {
    let name = env_trim("OIDC_NAME");
    if name.is_empty() {
        "OpenID".to_string()
    } else {
        name
    }
}

pub fn google_configured() -> bool {
    !env_trim("GOOGLE_OAUTH_CLIENT_ID").is_empty()
}
pub fn mastodon_configured() -> bool {
    !env_trim("MASTODON_OAUTH_CLIENT_ID").is_empty()
}
pub fn discord_configured() -> bool {
    !env_trim("DISCORD_OAUTH_CLIENT_ID").is_empty()
}
pub fn oidc_configured() -> bool {
    !env_trim("OIDC_CLIENT_ID").is_empty()
}

fn provider_message(provider: &str) -> String {
    let mut chars = provider.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn redirect_response(location: &str, headers: &mut HeaderMap) -> Response {
    headers.insert(header::LOCATION, location.parse().expect("location header"));
    (StatusCode::FOUND, headers.clone()).into_response()
}

/// `GET /auth/login` in the upstream app is the login page; the SPA owns
/// `/login`, so the web entry point forwards there.
pub async fn login_page() -> Response {
    redirect_response("/login", &mut HeaderMap::new())
}

pub async fn register_page() -> Response {
    redirect_response("/register", &mut HeaderMap::new())
}

/// `GET /auth/logout` — upstream clears the session and sets the
/// `low_bandwidth=0` cookie good until 2099, then redirects to `/`.
pub async fn logout_page() -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        "low_bandwidth=0; Expires=Wed, 30 Dec 2099 00:00:00 GMT; Path=/"
            .parse()
            .expect("cookie"),
    );
    redirect_response("/", &mut headers)
}

#[derive(Debug, Serialize)]
pub struct OAuthState {
    pub oauth_connections: Value,
    pub oauth_providers: Value,
    pub oidc_name: String,
}

async fn local_user_row(pool: &PgPool, user_id: i64) -> AppResult<Option<sqlx::postgres::PgRow>> {
    Ok(sqlx::query(
        "SELECT google_oauth_id, discord_oauth_id, mastodon_oauth_id, oidc_id \
         FROM \"user\" WHERE id = $1 AND deleted = FALSE AND banned = FALSE AND ap_id IS NULL",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?)
}

async fn oauth_state_for(pool: &PgPool, user_id: i64) -> AppResult<OAuthState> {
    let row = local_user_row(pool, user_id)
        .await?
        .ok_or_else(|| AppError::NotFound("Not found".into()))?;
    let connected = |col: &str| row.get::<Option<String>, _>(col).is_some();
    Ok(OAuthState {
        oauth_connections: json!({
            "google": connected("google_oauth_id"),
            "discord": connected("discord_oauth_id"),
            "mastodon": connected("mastodon_oauth_id"),
            "oidc": connected("oidc_id"),
        }),
        oauth_providers: json!({
            "google": google_configured(),
            "mastodon": mastodon_configured(),
            "discord": discord_configured(),
            "oidc": oidc_configured(),
        }),
        oidc_name: oidc_name(),
    })
}

/// `GET /api/user/connect_oauth` (the JSON form of upstream's
/// `/user/connect_oauth` page).
pub async fn connect_oauth_get(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<OAuthState>> {
    Ok(Json(oauth_state_for(&pool, auth.user_id).await?))
}

#[derive(Debug, Deserialize)]
pub struct DisconnectBody {
    pub provider: Option<String>,
    pub disconnect_provider: Option<String>,
}

/// `POST /api/user/connect_oauth` — disconnect a provider. Unknown providers
/// leave the row unchanged, exactly like upstream's `provider in
/// oauth_connections` guard.
pub async fn connect_oauth_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<DisconnectBody>,
) -> AppResult<Json<Value>> {
    // Upstream requires a local, non-deleted, non-banned account.
    if local_user_row(&pool, auth.user_id).await?.is_none() {
        return Err(AppError::NotFound("Not found".into()));
    }
    if let Some(provider) = body.disconnect_provider.or(body.provider) {
        let column = match provider.as_str() {
            "google" => Some("google_oauth_id"),
            "discord" => Some("discord_oauth_id"),
            "mastodon" => Some("mastodon_oauth_id"),
            "oidc" => Some("oidc_id"),
            _ => None,
        };
        if let Some(column) = column {
            sqlx::query(&format!(
                "UPDATE \"user\" SET {column} = NULL WHERE id = $1"
            ))
            .bind(auth.user_id)
            .execute(&pool)
            .await?;
            let message = format!(
                "Your {} account has been disconnected.",
                provider_message(&provider)
            );
            return Ok(Json(json!({"message": message})));
        }
    }
    Ok(Json(json!(oauth_state_for(&pool, auth.user_id).await?)))
}

// ---------------------------------------------------------------------------
// OIDC authorization-code flow
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct PendingState {
    connect: bool,
    created: Instant,
}

fn pending_states() -> &'static Mutex<HashMap<String, PendingState>> {
    static PENDING: OnceLock<Mutex<HashMap<String, PendingState>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn store_state(connect: bool) -> String {
    let state = uuid::Uuid::new_v4().to_string();
    let mut guard = pending_states().lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|_, v| v.created.elapsed() < Duration::from_secs(600));
    guard.insert(
        state.clone(),
        PendingState {
            connect,
            created: Instant::now(),
        },
    );
    state
}

fn take_state(state: &str) -> Option<PendingState> {
    let mut guard = pending_states().lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.remove(state)?;
    if entry.created.elapsed() > Duration::from_secs(600) {
        return None;
    }
    Some(entry)
}

async fn fetch_metadata() -> Result<Value, String> {
    let url = env_trim("OIDC_SERVER_METADATA_URL");
    if url.is_empty() {
        return Err("OIDC_SERVER_METADATA_URL is not configured".into());
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("OIDC metadata returned HTTP {}", resp.status()));
    }
    resp.json::<Value>().await.map_err(|e| e.to_string())
}

fn callback_uri() -> String {
    format!("{}/auth/oidc_authorize", crate::config::ap_base())
}

async fn build_authorize_redirect(connect: bool) -> Result<String, String> {
    if !oidc_configured() {
        return Err(format!(
            "No OAuth client has been registered with the name 'oidc'."
        ));
    }
    let metadata = fetch_metadata().await?;
    let auth_endpoint = metadata
        .get("authorization_endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| "OIDC metadata has no authorization_endpoint".to_string())?;
    let state = store_state(connect);
    let mut url = Url::parse(auth_endpoint).map_err(|e| e.to_string())?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &env_trim("OIDC_CLIENT_ID"))
        .append_pair("redirect_uri", &callback_uri())
        .append_pair("scope", "openid email profile")
        .append_pair("state", &state);
    Ok(url.to_string())
}

pub async fn oidc_login(maybe_auth: OptionalAuthUser) -> Response {
    if maybe_auth.0.is_some() {
        return start_redirect(true).await;
    }
    start_redirect(false).await
}

pub async fn oidc_connect(auth: AuthUser) -> Response {
    let _ = auth;
    start_redirect(true).await
}

async fn start_redirect(connect: bool) -> Response {
    match build_authorize_redirect(connect).await {
        Ok(location) => redirect_response(&location, &mut HeaderMap::new()),
        Err(e) => {
            tracing::error!(error = %e, "oidc authorize redirect failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"message": e})),
            )
                .into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct OidcCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

async fn oidc_token_and_claims(
    code: &str,
    state: Option<&str>,
) -> Result<(String, Option<String>, Value), String> {
    let metadata = fetch_metadata().await?;
    let token_endpoint = metadata
        .get("token_endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| "OIDC metadata has no token_endpoint".to_string())?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let redirect_uri = callback_uri();
    let client_id = env_trim("OIDC_CLIENT_ID");
    let client_secret = env_trim("OIDC_CLIENT_SECRET");
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri.as_str()),
        ("client_id", client_id.as_str()),
        ("client_secret", client_secret.as_str()),
    ];
    let resp = client
        .post(token_endpoint)
        .form(&form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("OIDC token endpoint returned HTTP {}", resp.status()));
    }
    let token: Value = resp.json().await.map_err(|e| e.to_string())?;
    let access_token = token
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| "OIDC token response has no access_token".to_string())?
        .to_string();

    // Claims normally come from the validated ID token; fall back to userinfo.
    let mut claims = Value::Null;
    if let Some(id_token) = token.get("id_token").and_then(Value::as_str) {
        if let Ok(decoded) = validate_id_token(id_token, &metadata).await {
            claims = decoded;
        }
    }
    if claims.get("sub").and_then(Value::as_str).is_none() {
        let userinfo_endpoint = metadata
            .get("userinfo_endpoint")
            .and_then(Value::as_str)
            .ok_or_else(|| "OIDC metadata has no userinfo_endpoint".to_string())?;
        let resp = client
            .get(userinfo_endpoint)
            .bearer_auth(&access_token)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("OIDC userinfo returned HTTP {}", resp.status()));
        }
        claims = resp.json().await.map_err(|e| e.to_string())?;
    }
    let sub = claims
        .get("sub")
        .and_then(Value::as_str)
        .ok_or_else(|| "OIDC provider did not return a sub claim".to_string())?
        .to_string();
    let _ = state;
    Ok((sub, token.get("id_token").and_then(Value::as_str).map(String::from), claims))
}

async fn validate_id_token(id_token: &str, metadata: &Value) -> Result<Value, String> {
    let header = jsonwebtoken::decode_header(id_token).map_err(|e| e.to_string())?;
    let jwks_uri = metadata
        .get("jwks_uri")
        .and_then(Value::as_str)
        .ok_or_else(|| "OIDC metadata has no jwks_uri".to_string())?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let jwks: Value = client
        .get(jwks_uri)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let keys = jwks
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| "jwks has no keys".to_string())?;
    let key = keys
        .iter()
        .find(|k| {
            header
                .kid
                .as_deref()
                .map(|kid| k.get("kid").and_then(Value::as_str) == Some(kid))
                .unwrap_or(true)
        })
        .ok_or_else(|| "no matching JWKS key".to_string())?;
    let n = key
        .get("n")
        .and_then(Value::as_str)
        .ok_or_else(|| "JWKS key has no n".to_string())?;
    let e = key
        .get("e")
        .and_then(Value::as_str)
        .ok_or_else(|| "JWKS key has no e".to_string())?;
    let decoding_key = jsonwebtoken::DecodingKey::from_rsa_components(n, e)
        .map_err(|e| e.to_string())?;
    let mut validation = jsonwebtoken::Validation::new(header.alg);
    validation.set_audience(&[env_trim("OIDC_CLIENT_ID")]);
    if let Some(issuer) = metadata.get("issuer").and_then(Value::as_str) {
        validation.set_issuer(&[issuer]);
    }
    let data = jsonwebtoken::decode::<Value>(id_token, &decoding_key, &validation)
        .map_err(|e| e.to_string())?;
    Ok(data.claims)
}

fn derived_username(claims: &Value, email: &str) -> String {
    for key in ["username", "preferred_username", "nickname", "name"] {
        if let Some(value) = claims.get(key).and_then(Value::as_str) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.chars().take(50).collect();
            }
        }
    }
    email
        .split('@')
        .next()
        .unwrap_or("user")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

/// `GET /auth/oidc_authorize` — finishes a login started at `/oidc_login`.
pub async fn oidc_authorize(
    State(pool): State<PgPool>,
    Query(q): Query<OidcCallbackQuery>,
) -> Response {
    let fail = |reason: &str| {
        tracing::warn!(reason, "OIDC login failed");
        redirect_response("/auth/login", &mut HeaderMap::new())
    };
    let Some(state) = q.state.as_deref() else {
        return fail("missing state");
    };
    let Some(pending) = take_state(state) else {
        return fail("invalid or expired state");
    };
    if pending.connect {
        return fail("login callback used for a connect request");
    }
    if q.error.is_some() {
        return fail("provider returned an error");
    }
    let Some(code) = q.code.as_deref() else {
        return fail("missing code");
    };
    let (sub, _id_token, claims) = match oidc_token_and_claims(code, Some(state)).await {
        Ok(v) => v,
        Err(e) => return fail(&e),
    };
    let email = claims
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if email.is_empty() {
        return fail("OIDC provider did not return an email address");
    }

    let existing = sqlx::query(
        "SELECT id, user_name, banned, deleted, verified FROM \"user\" WHERE oidc_id = $1",
    )
    .bind(&sub)
    .fetch_optional(&pool)
    .await;
    let existing = match existing {
        Ok(row) => row,
        Err(e) => {
            tracing::error!(error = %e, "OIDC user lookup failed");
            return fail("database error");
        }
    };
    let (user_id, user_name) = if let Some(row) = existing {
        let id: i64 = row.get("id");
        if row.get::<bool, _>("deleted") {
            return fail("This account has been deleted.");
        }
        if id != 1 && row.get::<bool, _>("banned") {
            return fail("You have been banned.");
        }
        (id, row.get::<String, _>("user_name"))
    } else {
        // Upstream creates the account through process_oauth_user_info.
        let username = derived_username(&claims, &email);
        if username.is_empty() {
            return fail("cannot derive a username");
        }
        let inserted = sqlx::query(
            "INSERT INTO \"user\" (user_name, email, verified, instance_id, oidc_id) \
             VALUES ($1, $2, TRUE, 1, $3) RETURNING id, user_name",
        )
        .bind(&username)
        .bind(&email)
        .bind(&sub)
        .fetch_optional(&pool)
        .await;
        match inserted {
            Ok(Some(row)) => (row.get("id"), row.get("user_name")),
            Ok(None) => return fail("account creation failed"),
            Err(e) => {
                tracing::error!(error = %e, "OIDC account creation failed");
                return fail("account creation failed");
            }
        }
    };
    if let Err(e) = crate::activitypub::provision_local_actor(&pool, "user", user_id).await {
        tracing::error!(error = %e, "OIDC actor provision failed");
        return fail("actor provisioning failed");
    }
    match create_token(user_id, &user_name) {
        Ok(jwt) => Json(json!({
            "jwt": jwt,
            "user_id": user_id,
            "username": user_name,
            "message": "Login successful.",
        }))
        .into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET /auth/oidc_connect_callback` — links the OIDC subject to the signed-in
/// user (login required, as upstream).
pub async fn oidc_connect_callback(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(q): Query<OidcCallbackQuery>,
) -> Response {
    let fail = |message: String| Json(json!({"error": message})).into_response();
    let Some(state) = q.state.as_deref() else {
        return fail("Failed to connect OIDC account: missing state".into());
    };
    let Some(pending) = take_state(state) else {
        return fail("Failed to connect OIDC account: invalid or expired state".into());
    };
    if !pending.connect {
        return fail("Failed to connect OIDC account: wrong request state".into());
    }
    if q.error.is_some() {
        return fail("Failed to connect OIDC account: provider returned an error".into());
    }
    let Some(code) = q.code.as_deref() else {
        return fail("Failed to connect OIDC account: missing code".into());
    };
    let sub = match oidc_token_and_claims(code, Some(state)).await {
        Ok((sub, _, _)) => sub,
        Err(e) => return fail(format!("Failed to connect OIDC account: {e}")),
    };
    let existing: Option<(i64,)> = match sqlx::query_as("SELECT id FROM \"user\" WHERE oidc_id = $1")
        .bind(&sub)
        .fetch_optional(&pool)
        .await
    {
        Ok(row) => row,
        Err(e) => return fail(format!("Failed to connect OIDC account: {e}")),
    };
    if let Some((other_id,)) = existing {
        if other_id != auth.user_id {
            return Json(json!({"error": "This account is already connected to another user."}))
                .into_response();
        }
    }
    if let Err(e) = sqlx::query("UPDATE \"user\" SET oidc_id = $1 WHERE id = $2")
        .bind(&sub)
        .bind(auth.user_id)
        .execute(&pool)
        .await
    {
        return fail(format!("Failed to connect OIDC account: {e}"));
    }
    Json(json!({"message": "Your account has been connected successfully."})).into_response()
}

// ---------------------------------------------------------------------------
// Discord (error strings are the user-visible contract)
// ---------------------------------------------------------------------------

pub async fn discord_login() -> Response {
    unconfigured_provider("discord")
}

pub async fn discord_connect() -> Response {
    unconfigured_provider("discord")
}

pub async fn discord_authorize() -> Response {
    provider_callback_error("discord")
}

pub async fn discord_connect_callback(_auth: AuthUser) -> Response {
    provider_callback_error("discord")
}

fn unconfigured_provider(provider: &str) -> Response {
    if provider == "discord" && discord_configured() {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(json!({"message": "Discord OAuth redirect is delegated to the SPA."})),
        )
            .into_response();
    }
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({
            "error": format!(
                "No OAuth client has been registered with the name '{provider}'."
            )
        })),
    )
        .into_response()
}

fn provider_callback_error(provider: &str) -> Response {
    let message = match provider {
        "discord" => "Failed to connect Discord account: missing OAuth code",
        "mastodon" => "Failed to connect Mastodon account: missing OAuth code",
        other => return format!("Failed to connect {other} account: missing OAuth code").into_response(),
    };
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": message, "message": message})),
    )
        .into_response()
}
