//! Tier 2 (v3): Lemmy `/api/v3` + Mastodon `/api/v1` + ban-check compat
//! endpoints, mirroring pyfedi's `app/activitypub/routes.py` handlers:
//!
//! - GET  /api/v1/instance                  (Mastodon instance info)
//! - GET  /api/v1/instance/domain_blocks    (Mastodon blocked-domain list)
//! - GET  /api/v3/site                      (Lemmy site info)
//! - GET  /api/v3/federated_instances       (Lemmy federated instances)
//! - POST /api/is_ip_banned                 (form: `ip_addresses` = csv, max 10)
//! - POST /api/is_email_banned              (form: `emails` = csv, max 10)
//!
//! Response shapes follow pyfedi exactly (see app/activitypub/routes.py +
//! app/activitypub/util.py#lemmy_site_data). The main agent wires
//! `lemmy_compat::router()` into the app — routes are absolute paths
//! (`/api/...`), matching the existing `/api` prefix convention used by the
//! other module routers.

use axum::{extract::State, Form, Json};
use chrono::{DateTime, Utc};
use openssl::hash::{hash, MessageDigest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::error::{AppError, AppResult};

/// Version reported to Lemmy clients. pyfedi's `lemmy_site_data` uses
/// `current_app.config['VERSION']` (e.g. "1.8.0-dev"); the port reports its
/// own version so Lemmy apps accept the server as Lemmy-compatible.
const LEMMY_COMPAT_VERSION: &str = "1.8.0-dev";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn base_url() -> String {
    crate::activitypub::base_url()
}

/// SHA-256 hex digest (pyfedi's `sha256_digest`).
pub(crate) fn sha256_hex(input: &str) -> String {
    let digest = hash(MessageDigest::sha256(), input.as_bytes()).expect("sha256 digest of input");
    digest.iter().map(|b| format!("{:02x}", b)).collect()
}

async fn settings_row(pool: &PgPool) -> AppResult<Option<SettingsRow>> {
    Ok(sqlx::query_as::<_, SettingsRow>(
        r#"
        SELECT id, site_name, site_description, logo_id, icon_id,
               email_verification, registration_mode, application_question,
               captcha_enabled, allowlist_mode, private_instance
        FROM settings
        ORDER BY id
        LIMIT 1
        "#,
    )
    .fetch_optional(pool)
    .await?)
}

#[derive(Debug, sqlx::FromRow)]
struct SettingsRow {
    id: i64,
    site_name: Option<String>,
    site_description: Option<String>,
    logo_id: Option<i64>,
    icon_id: Option<i64>,
    email_verification: Option<bool>,
    registration_mode: Option<String>,
    application_question: Option<String>,
    captcha_enabled: Option<bool>,
    allowlist_mode: Option<bool>,
    private_instance: Option<bool>,
}

// ---------------------------------------------------------------------------
// GET /api/v1/instance — Mastodon instance info (pyfedi api_v1_instance)
// ---------------------------------------------------------------------------

/// Counts used by both the Mastodon and Lemmy endpoints
/// (pyfedi users_total / local_posts / local_comments / active_*).
///
/// "Local" means `ap_id IS NULL`, which is what the rest of the backend uses
/// (`activitypub.rs` resolves local users and communities that way) and what the
/// write paths actually produce.
///
/// These queries used to be written against `instance_id = 1`, which *no* write
/// path sets — every local post, comment and community has `instance_id` NULL —
/// so on the deployed instance the feed showed three posts above a header
/// reading "0 posts · 0 comments · 0 communities · 0 users". The user count also
/// required `verified = TRUE`, and registration never sets it (verification is
/// opt-in, and off on an open instance), so a running instance reported zero
/// users while `admin.rs`, `/api/alpha/site` and nodeinfo each counted the same
/// person as one.
///
/// A count query is a claim about the data; if it is written against a column
/// nobody writes, it is a claim that can never be true.
async fn instance_stats(pool: &PgPool) -> AppResult<(i64, i64, i64, i64, i64, i64, i64, i64)> {
    let users: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user"
           WHERE ap_id IS NULL AND banned = FALSE AND deleted = FALSE"#,
    )
    .fetch_one(pool)
    .await?;

    let local_posts: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM post WHERE ap_id IS NULL AND deleted = FALSE")
            .fetch_one(pool)
            .await?;

    let local_comments: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM post_reply WHERE ap_id IS NULL AND deleted = FALSE",
    )
    .fetch_one(pool)
    .await?;

    let local_communities: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM community WHERE ap_id IS NULL AND banned = FALSE")
            .fetch_one(pool)
            .await?;

    let active_day: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user"
           WHERE last_seen >= CURRENT_DATE - INTERVAL '1 day'
             AND ap_id IS NULL AND banned = FALSE AND deleted = FALSE"#,
    )
    .fetch_one(pool)
    .await?;

    let active_week: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user"
           WHERE last_seen >= CURRENT_DATE - INTERVAL '1 week'
             AND ap_id IS NULL AND banned = FALSE AND deleted = FALSE"#,
    )
    .fetch_one(pool)
    .await?;

    let active_month: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user"
           WHERE last_seen >= CURRENT_DATE - INTERVAL '1 month'
             AND ap_id IS NULL AND banned = FALSE AND deleted = FALSE"#,
    )
    .fetch_one(pool)
    .await?;

    let active_half_year: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user"
           WHERE last_seen >= CURRENT_DATE - INTERVAL '6 months'
             AND ap_id IS NULL AND banned = FALSE AND deleted = FALSE"#,
    )
    .fetch_one(pool)
    .await?;

    Ok((
        users,
        local_posts,
        local_comments,
        local_communities,
        active_day,
        active_week,
        active_month,
        active_half_year,
    ))
}

pub async fn mastodon_instance(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let (users, local_posts, local_comments, ..) = instance_stats(&pool).await?;
    let settings = settings_row(&pool).await?;
    let registration_mode = settings
        .as_ref()
        .and_then(|s| s.registration_mode.as_deref())
        .unwrap_or("open");

    Ok(Json(json!({
        "title": settings.as_ref().and_then(|s| s.site_name.clone()).unwrap_or_else(|| "PieFed".to_string()),
        "uri": base_url().trim_start_matches("https://").trim_start_matches("http://").to_string(),
        "stats": {
            "user_count": users,
            "status_count": local_posts + local_comments,
            "domain_count": 1
        },
        "registrations": registration_mode != "Closed",
        "approval_required": registration_mode == "RequireApplication"
    })))
}

// ---------------------------------------------------------------------------
// GET /api/v1/instance/domain_blocks — Mastodon blocked-domain list
// ---------------------------------------------------------------------------

pub async fn mastodon_domain_blocks(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let use_allowlist: bool = settings_row(&pool)
        .await?
        .as_ref()
        .and_then(|s| s.allowlist_mode)
        .unwrap_or(false);

    if use_allowlist {
        return Ok(Json(json!([])));
    }

    let blocks: Vec<BannedInstanceRow> = sqlx::query_as::<_, BannedInstanceRow>(
        r#"
        SELECT id, domain, reason, created_at
        FROM banned_instances
        ORDER BY id
        "#,
    )
    .fetch_all(&pool)
    .await?;

    let retval: Vec<Value> = blocks
        .iter()
        .map(|b| {
            json!({
                "domain": b.domain,
                "digest": sha256_hex(&b.domain),
                "severity": "suspend",
                "comment": b.reason.clone().unwrap_or_default()
            })
        })
        .collect();

    Ok(Json(json!(retval)))
}

#[derive(Debug, sqlx::FromRow)]
struct BannedInstanceRow {
    id: i64,
    domain: String,
    reason: Option<String>,
    created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, sqlx::FromRow)]
struct AllowedInstanceRow {
    id: i64,
    domain: String,
    created_at: Option<DateTime<Utc>>,
}

// ---------------------------------------------------------------------------
// GET /api/v3/site — Lemmy site info (pyfedi lemmy_site_data)
// ---------------------------------------------------------------------------

pub async fn lemmy_site(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let (
        users,
        local_posts,
        local_comments,
        local_communities,
        active_day,
        active_week,
        active_month,
        active_half_year,
    ) = instance_stats(&pool).await?;

    let settings = settings_row(&pool).await?;
    let s = settings.as_ref();

    let name = s
        .and_then(|s| s.site_name.clone())
        .unwrap_or_else(|| "PieFed".to_string());
    let description = s.and_then(|s| s.site_description.clone());
    let registration_mode = s
        .and_then(|s| s.registration_mode.clone())
        .unwrap_or_else(|| "Open".to_string());
    let application_question = s
        .and_then(|s| s.application_question.clone())
        .unwrap_or_default();
    let email_verification = s.and_then(|s| s.email_verification).unwrap_or(false);
    let captcha_enabled = s.and_then(|s| s.captcha_enabled).unwrap_or(false);
    let private_instance = s.and_then(|s| s.private_instance).unwrap_or(false);

    // actor_id / inbox / public_key — the site's ActivityPub identity.
    let base = base_url();
    let actor_id = format!("{}/", base);
    let inbox_url = format!("{}/inbox", base);
    // The site actor key (pyfedi Site.public_key). Prefer the site_actor
    // AP identity row; fall back to the community-actor keys of the local
    // instance (equivalent role in this port).
    let public_key: Option<String> = sqlx::query_scalar(
        r#"
        SELECT public_key FROM ap_key
        WHERE actor_url = $1
        "#,
    )
    .bind(&actor_id)
    .fetch_optional(&pool)
    .await?;

    // All languages for the site (pyfedi: every row in the language table).
    let languages: Vec<(i64, String, Option<String>)> =
        sqlx::query_as("SELECT id, code, name FROM language ORDER BY id")
            .fetch_all(&pool)
            .await?;
    let all_languages: Vec<Value> = languages
        .iter()
        .map(|(id, code, name)| json!({ "id": id, "code": code, "name": name }))
        .collect();
    // Hardcode English as the site language, for now (pyfedi does the same).
    let discussion_languages: Vec<i64> = languages
        .iter()
        .filter(|(_, code, _)| code == "und" || code == "en")
        .map(|(id, _, _)| *id)
        .collect();

    // Local custom emojis (pyfedi: Emoji.query.filter_by(instance_id=1); rows
    // synced from remote instances carry instance_id and are not local). The
    // port's legacy rows predate instance_id and are represented by NULL.
    let emojis: Vec<EmojiRow> = sqlx::query_as::<_, EmojiRow>(
        r#"
        SELECT id, COALESCE(token, ':' || COALESCE(shortcut, name) || ':') AS token,
               COALESCE(url, image_url, '') AS url,
               COALESCE(category, '') AS category,
               COALESCE(aliases, '') AS aliases
        FROM emoji
        WHERE instance_id IS NULL
        ORDER BY id
        "#,
    )
    .fetch_all(&pool)
    .await?;
    let emoji_patterns = crate::utils::emoji_filter_conditions(&pool).await?;
    let custom_emojis: Vec<Value> = emojis
        .iter()
        .filter(|e| crate::utils::emoji_allowed(&e.url, &emoji_patterns))
        .map(|e| {
            let shortcode = e.token.trim_matches(':').to_string();
            let keywords: Vec<Value> = e
                .aliases
                .split_whitespace()
                .map(|alias| json!({ "keyword": alias }))
                .collect();
            json!({
                "custom_emoji": {
                    "shortcode": shortcode,
                    "image_url": e.url,
                    "category": e.category
                },
                "keywords": keywords
            })
        })
        .collect();

    // Admins: local users with role 'admin' on the instance
    // (pyfedi Site.admins()). Rendered like pyfedi's lemmy_site_data.
    let admins: Vec<AdminRow> = sqlx::query_as::<_, AdminRow>(
        r#"
        SELECT u.id, u.user_name, u.banned, u.deleted, u.bot, u.created,
               u.ap_profile_id, u.ap_public_url, u.avatar_id
        FROM "user" u
        JOIN instance_role ir ON ir.user_id = u.id
        WHERE ir.role = 'admin' AND u.deleted = FALSE
        ORDER BY u.id
        "#,
    )
    .fetch_all(&pool)
    .await?;
    let admin_values: Vec<Value> = admins
        .iter()
        .map(|a| {
            let actor_url = a
                .ap_public_url
                .clone()
                .or_else(|| a.ap_profile_id.clone())
                .unwrap_or_else(|| format!("{}/u/{}", base, a.user_name));
            json!({
                "person": {
                    "id": a.id,
                    "name": a.user_name,
                    "display_name": a.user_name,
                    "avatar": "",
                    "banned": a.banned,
                    "published": fmt_dt(a.created.as_ref()),
                    "updated": fmt_dt(a.created.as_ref()),
                    "actor_id": actor_url,
                    "local": true,
                    "deleted": a.deleted,
                    "matrix_user_id": null,
                    "admin": true,
                    "bot_account": a.bot,
                    "instance_id": 1
                },
                "counts": {
                    "id": a.id,
                    "person_id": a.id,
                    "post_count": 0,
                    "post_score": 0,
                    "comment_count": 0,
                    "comment_score": 0
                },
                "is_admin": true
            })
        })
        .collect();

    Ok(Json(json!({
        "site_view": {
            "site": {
                "id": 1,
                "name": name,
                "sidebar": "",
                "published": fmt_now(),
                "updated": fmt_now(),
                "icon": format!("{}/static/images/piefed_logo_icon_t_75.png", base),
                "banner": "",
                "description": description,
                "actor_id": actor_id,
                "last_refreshed_at": fmt_now(),
                "inbox_url": inbox_url,
                "public_key": public_key,
                "instance_id": 1
            },
            "local_site": {
                "id": 1,
                "site_id": 1,
                "site_setup": true,
                "enable_downvotes": true,
                "enable_nsfw": true,
                "enable_nsfl": true,
                "community_creation_admin_only": false,
                "require_email_verification": email_verification,
                "application_question": application_question,
                "private_instance": private_instance,
                "default_theme": "browser",
                "default_post_listing_type": "All",
                "hide_modlog_mod_names": true,
                "application_email_admins": true,
                "actor_name_max_length": 20,
                "federation_enabled": true,
                "captcha_enabled": captcha_enabled,
                "captcha_difficulty": "medium",
                "published": fmt_now(),
                "updated": fmt_now(),
                "registration_mode": registration_mode,
                "reports_email_admins": true
            },
            "local_site_rate_limit": {
                "id": 1,
                "local_site_id": 1,
                "message": 999,
                "message_per_second": 60,
                "post": 50,
                "post_per_second": 600,
                "register": 20,
                "register_per_second": 3600,
                "image": 100,
                "image_per_second": 3600,
                "comment": 100,
                "comment_per_second": 600,
                "search": 999,
                "search_per_second": 600,
                "published": fmt_now()
            },
            "counts": {
                "id": 1,
                "site_id": 1,
                "users": users,
                "posts": local_posts,
                "comments": local_comments,
                "communities": local_communities,
                "users_active_day": active_day,
                "users_active_week": active_week,
                "users_active_month": active_month,
                "users_active_half_year": active_half_year
            }
        },
        "admins": admin_values,
        "version": LEMMY_COMPAT_VERSION,
        "all_languages": all_languages,
        "discussion_languages": discussion_languages,
        "taglines": [],
        "custom_emojis": custom_emojis
    })))
}

#[derive(Debug, sqlx::FromRow)]
struct EmojiRow {
    #[allow(dead_code)]
    id: i64,
    token: String,
    url: String,
    category: String,
    aliases: String,
}

#[derive(Debug, sqlx::FromRow)]
struct AdminRow {
    id: i64,
    user_name: String,
    banned: bool,
    deleted: bool,
    bot: bool,
    created: Option<DateTime<Utc>>,
    ap_profile_id: Option<String>,
    ap_public_url: Option<String>,
    avatar_id: Option<i64>,
}

fn fmt_dt(dt: Option<&DateTime<Utc>>) -> String {
    dt.map(|d| d.to_rfc3339())
        .unwrap_or_else(|| chrono::Utc::now().to_rfc3339())
}

fn fmt_now() -> String {
    chrono::Utc::now().to_rfc3339()
}

// ---------------------------------------------------------------------------
// GET /api/v3/federated_instances — Lemmy federated instance list
// ---------------------------------------------------------------------------

pub async fn lemmy_federated_instances(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let allowed: Vec<AllowedInstanceRow> = sqlx::query_as::<_, AllowedInstanceRow>(
        r#"
        SELECT id, domain, created_at
        FROM allowed_instances
        ORDER BY id
        "#,
    )
    .fetch_all(&pool)
    .await?;

    let blocked: Vec<BannedInstanceRow> = sqlx::query_as::<_, BannedInstanceRow>(
        r#"
        SELECT id, domain, reason, created_at
        FROM banned_instances
        ORDER BY id
        "#,
    )
    .fetch_all(&pool)
    .await?;

    // All known instances except local and gone_forever. "Local" is the
    // configured domain, not `id = 1`: the id is only 1 until something else
    // inserts a row first, and the local row is created at startup.
    let instances: Vec<InstanceRow> = sqlx::query_as::<_, InstanceRow>(
        r#"
        SELECT id, domain, software, version, created_at, updated_at
        FROM instance
        WHERE domain <> $1 AND gone_forever = FALSE
        ORDER BY domain
        "#,
    )
    .bind(crate::config::stored_domain())
    .fetch_all(&pool)
    .await?;

    let now = fmt_now();
    let allowed_vals: Vec<Value> = allowed
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "domain": a.domain,
                "published": now,
                "updated": now
            })
        })
        .collect();

    let blocked_vals: Vec<Value> = blocked
        .iter()
        .map(|b| {
            json!({
                "id": b.id,
                "domain": b.domain,
                "published": now,
                "updated": now
            })
        })
        .collect();

    let linked: Vec<Value> = instances
        .iter()
        .filter(|i| {
            !blocked
                .iter()
                .any(|b| b.domain.eq_ignore_ascii_case(&i.domain))
        })
        .map(|i| {
            let mut data = json!({
                "id": i.id,
                "domain": i.domain,
                "published": fmt_dt(i.created_at.as_ref()),
                "updated": fmt_dt(i.updated_at.as_ref())
            });
            if let Some(software) = &i.software {
                data["software"] = json!(software);
            }
            if let Some(version) = &i.version {
                data["version"] = json!(version);
            }
            data
        })
        .collect();

    Ok(Json(json!({
        "federated_instances": {
            "linked": linked,
            "allowed": allowed_vals,
            "blocked": blocked_vals
        }
    })))
}

#[derive(Debug, sqlx::FromRow)]
struct InstanceRow {
    id: i64,
    domain: String,
    software: Option<String>,
    version: Option<String>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
}

// ---------------------------------------------------------------------------
// POST /api/is_ip_banned — form: `ip_addresses` csv, max 10 (pyfedi)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct IpBannedRequest {
    pub ip_addresses: String,
}

pub async fn is_ip_banned(
    State(pool): State<PgPool>,
    Form(req): Form<IpBannedRequest>,
) -> AppResult<Json<Vec<bool>>> {
    let mut result = Vec::new();
    let mut counter = 0;
    for ip in req.ip_addresses.split(',') {
        let ip = ip.trim();
        if ip.is_empty() {
            result.push(false);
            continue;
        }
        let banned: Option<i64> =
            sqlx::query_scalar("SELECT id FROM ip_ban WHERE ip_address = $1 ORDER BY id LIMIT 1")
                .bind(ip)
                .fetch_optional(&pool)
                .await?;
        result.push(banned.is_some());
        counter += 1;
        if counter >= 10 {
            break;
        }
    }
    Ok(Json(result))
}

// ---------------------------------------------------------------------------
// POST /api/is_email_banned — form: `emails` csv, max 10 (pyfedi)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct EmailBannedRequest {
    pub emails: String,
}

pub async fn is_email_banned(
    State(pool): State<PgPool>,
    Form(req): Form<EmailBannedRequest>,
) -> AppResult<Json<Vec<bool>>> {
    let mut result = Vec::new();
    let mut counter = 0;
    for email in req.emails.split(',') {
        let email = email.trim();
        let user_id: Option<i64> = sqlx::query_scalar(
            r#"
            SELECT u.id FROM "user" u
            WHERE u.banned = TRUE AND u.email = $1 AND u.ap_id IS NULL
            ORDER BY u.id
            LIMIT 1
            "#,
        )
        .bind(email)
        .fetch_optional(&pool)
        .await?;
        result.push(user_id.is_some());
        counter += 1;
        if counter >= 10 {
            break;
        }
    }
    Ok(Json(result))
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

/// Router for the Lemmy/Mastodon compat + ban-check endpoints.
///
/// NOTE for the main agent: these routes are absolute (`/api/v1/...`,
/// `/api/v3/...`, `/api/is_...`) and must be merged at the TOP level of the
/// app router (alongside the ActivityPub router), NOT nested under `/api`
/// again. Suggested wiring (illustrative — `ap_routes` is built by `build_router`):
///
/// ```text
/// let app = Router::new()
///     .nest("/api", api_routes)
///     .merge(lemmy_compat::router())   // <-- absolute paths
///     .merge(ap_routes)
///     ...
/// ```
pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post};

    axum::Router::new()
        .route("/api/v1/instance", get(mastodon_instance))
        .route(
            "/api/v1/instance/domain_blocks",
            get(mastodon_domain_blocks),
        )
        .route("/api/v3/site", get(lemmy_site))
        .route(
            "/api/v3/federated_instances",
            get(lemmy_federated_instances),
        )
        .route("/api/is_ip_banned", axum_post(is_ip_banned))
        .route("/api/is_email_banned", axum_post(is_email_banned))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sha256_hex_matches_pyfedi() {
        // SHA-256 of "example.org" — stable digest used for the Mastodon
        // domain_blocks `digest` field. Verified: `printf 'example.org' |
        // sha256sum` → bfabc37432958b063360d3ad6461c9c4735ae7f8edd46592a5e0f01452b2e4b5
        assert_eq!(
            sha256_hex("example.org"),
            "bfabc37432958b063360d3ad6461c9c4735ae7f8edd46592a5e0f01452b2e4b5"
        );
    }

    #[test]
    fn test_sha256_hex_known_vector() {
        assert_eq!(
            sha256_hex("hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }
}
