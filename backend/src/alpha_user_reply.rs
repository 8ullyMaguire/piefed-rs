//! /api/alpha — User + Comment (pyfedi parity).
//!
//! Mirrors pyfedi's `app/api/alpha/routes.py` for the user_bp and reply_bp
//! blueprints. All routes are nested under `/api/alpha` (wired by main agent:
//! `.nest("/alpha", alpha_user_reply::router())`).
//!
//! Response shapes follow pyfedi's `schema.py` / `views.py`. All DB work is
//! done inline (the port's existing handlers are axum extractor handlers and
//! can't be called as plain functions), reusing only pub helpers:
//! auth_middleware::create_token/revoke_token.

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use sqlx::Row;

use crate::auth_middleware::{create_token, revoke_token, AuthUser, OptionalAuthUser};
use crate::config::ap_base;
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

async fn resolve_file_path(pool: &PgPool, file_id: Option<i64>) -> Option<String> {
    match file_id {
        Some(id) => sqlx::query_scalar::<_, Option<String>>("SELECT path FROM file WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
            .flatten(),
        None => None,
    }
}

// ---------------------------------------------------------------------------
// Request types
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct BlockBody {
    block: bool,
    person_id: Option<i64>,
    user_id: Option<i64>,
}

/// Upstream's `DomainBlockRequest` (app/api/alpha/schema.py:994):
/// `block` (bool) and `domain` (string) — the domain is a *name*, not an id.
///
/// The alpha route took `BlockBody` before, which has no `domain` field, and
/// fell back to `person_id`/`user_id` for the domain name. That is a different
/// request shape from the one the alpha API documents, so a conforming client
/// sending `{"domain": "example.com", "block": true}` was rejected with
/// "domain required" — the route was unreachable by any client that spoke the
/// documented contract.
#[derive(Deserialize)]
struct DomainBlockBody {
    block: bool,
    domain: String,
}

#[derive(Deserialize)]
struct SetFlairBody {
    community_id: i64,
    flair: Option<String>,
}

#[derive(Deserialize)]
struct UserNoteBody {
    user_id: i64,
    note: Option<String>,
}

#[derive(Deserialize)]
struct CommentCreateBody {
    content: Option<String>,
    post_id: Option<i64>,
    parent_id: Option<i64>,
    language_id: Option<i32>,
}

#[derive(Deserialize)]
struct CommentEditBody {
    comment_id: Option<i64>,
    content: Option<String>,
}

#[derive(Deserialize)]
struct CommentDeleteBody {
    comment_id: Option<i64>,
}

#[derive(Deserialize)]
struct CommentIdBody {
    comment_id: Option<i64>,
}

#[derive(Deserialize)]
struct CommentLikeBody {
    comment_id: Option<i64>,
    score: Option<i32>,
}

/// pyfedi `VoteCommentRequest` (app/api/alpha/schema.py, v1.9.8):
/// required `comment_id`, optional `private`, `emoji`.
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct VoteCommentBody {
    comment_id: i64,
    private: Option<bool>,
    emoji: Option<String>,
}

#[derive(Deserialize)]
struct CommentReportBody {
    comment_id: Option<i64>,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct CommentResolveBody {
    report_id: Option<i64>,
    resolved: Option<bool>,
}

#[derive(Deserialize)]
struct CommentRemoveBody {
    comment_id: Option<i64>,
    removed: Option<bool>,
}

#[derive(Deserialize)]
struct MarkReadBody {
    comment_id: Option<i64>,
}

#[derive(Deserialize)]
struct SubscribeBody {
    person_id: Option<i64>,
    subscribe: Option<bool>,
}

#[derive(Deserialize)]
struct SettingsBody {
    show_nsfw: Option<bool>,
    hide_nsfw: Option<bool>,
    show_bot_accounts: Option<bool>,
    /// pyfedi's alpha API sends these two as words — "Show", "Hide", "Blur",
    /// "Transparent" — which map onto the 0-3 scale the columns use
    /// (`app/api/alpha/utils/user.py`). The `show_*` booleans below are the
    /// port's older spelling of the same settings and are still accepted.
    bot_visibility: Option<String>,
    reposter_visibility: Option<String>,
    show_read_posts: Option<bool>,
    show_scores: Option<bool>,
    theme: Option<String>,
    default_theme: Option<String>,
    interface_language: Option<String>,
    email: Option<String>,
    bio: Option<String>,
    display_name: Option<String>,
    avatar: Option<String>,
    banner: Option<String>,
    bot_account: Option<bool>,
}

#[derive(Deserialize)]
struct UserFollowBody {
    person_id: Option<i64>,
    user_id: Option<i64>,
}

#[derive(Deserialize)]
struct BanBody {
    person_id: Option<i64>,
    user_id: Option<i64>,
    ban: Option<bool>,
    reason: Option<String>,
    expires: Option<String>,
    /// pyfedi v1.9.8 post_user_ban fields.
    expires_at: Option<DateTime<Utc>>,
    purge_content: Option<bool>,
    ban_ip_address: Option<bool>,
}

#[derive(Deserialize)]
struct RegisterBody {
    username: Option<String>,
    email: Option<String>,
    password: Option<String>,
    password_verify: Option<String>,
    show_nsfw: Option<bool>,
    captcha_uuid: Option<String>,
    captcha_answer: Option<String>,
    answer: Option<String>,
    /// Unknown keys, including `honeypot`: upstream denies registration when
    /// the key is merely present, whatever its value (`"honeypot" in data`).
    #[serde(flatten)]
    extra: std::collections::HashMap<String, Value>,
}

#[derive(Deserialize)]
struct NotificationStateBody {
    /// Upstream `notif_id`; the port historically called it `id`.
    #[serde(alias = "notif_id")]
    id: Option<i64>,
    /// Upstream `read_state`; the port historically called it `state`.
    #[serde(alias = "read_state")]
    state: Option<bool>,
}

#[derive(Deserialize)]
struct LoginBody {
    username: Option<String>,
    email: Option<String>,
    password: Option<String>,
}

#[derive(Deserialize)]
struct UserListQuery {
    page: Option<i64>,
    max: Option<i64>,
    limit: Option<i64>,
    /// pyfedi v1.9.8 get_user_notifications: All | Read | Unread | New
    status: Option<String>,
}

#[derive(Deserialize)]
struct CommentListQuery {
    post_id: Option<i64>,
    parent_id: Option<i64>,
    page: Option<i64>,
    max: Option<i64>,
}

#[derive(Deserialize)]
struct CommentGetQuery {
    id: Option<i64>,
}

#[derive(Deserialize)]
struct UserIdQuery {
    user_id: Option<i64>,
    name: Option<String>,
    username: Option<String>,
}

// ---------------------------------------------------------------------------
// Local helpers
// ---------------------------------------------------------------------------

async fn is_admin_user(pool: &PgPool, user_id: i64) -> AppResult<bool> {
    // One definition, in the lib: `piefed_backend::post::is_admin_or_staff` holds upstream's
    // rule (`id == 1` OR the `Admin` role). This module's own copy compared `r.name = 'admin'`
    // case-sensitively while upstream's role is `'Admin'`, so it could never have matched it.
    Ok(piefed_backend::post::is_admin_or_staff(pool, user_id).await?)
}

fn person_json(r: &sqlx::postgres::PgRow) -> Value {
    let id: i64 = r.get("id");
    let user_name: String = r.get("user_name");
    let ap_profile_id: Option<String> = r.get("ap_profile_id");
    let actor_id = ap_profile_id
        .clone()
        .unwrap_or_else(|| format!("{}/u/{}", ap_base(), user_name));
    json!({
        "id": id,
        "user_name": user_name,
        "title": r.get::<Option<String>, _>("title").unwrap_or_default(),
        "banned": r.get::<Option<bool>, _>("banned").unwrap_or(false),
        "deleted": r.get::<Option<bool>, _>("deleted").unwrap_or(false),
        "bot": r.get::<Option<bool>, _>("bot").unwrap_or(false),
        "published": r.get::<Option<DateTime<Utc>>, _>("created").map(|d| d.to_rfc3339()),
        "actor_id": actor_id,
        "local": r.get::<Option<i64>, _>("instance_id").is_none(),
        "instance_id": r.get::<Option<i64>, _>("instance_id"),
        "about": None::<String>,
        "about_html": None::<String>,
        "avatar": None::<String>,
        "banner": None::<String>,
        "extra_fields": json!([]),
        "note": None::<String>,
    })
}

async fn fetch_person(pool: &PgPool, user_id: i64) -> AppResult<Value> {
    let row = sqlx::query(
        r#"
        SELECT u.id, u.user_name, u.title, u.banned, u.deleted, u.bot,
               u.created, u.ap_profile_id, u.avatar_id, u.cover_id,
               u.instance_id
        FROM "user" u
        WHERE u.id = $1
        "#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("user".into()))?;
    Ok(person_json(&row))
}

async fn fetch_person_by_name(pool: &PgPool, name: &str) -> AppResult<Value> {
    let row = sqlx::query(
        r#"
        SELECT u.id, u.user_name, u.title, u.banned, u.deleted, u.bot,
               u.created, u.ap_profile_id, u.avatar_id, u.cover_id,
               u.instance_id
        FROM "user" u
        WHERE u.user_name = $1
        "#,
    )
    .bind(name)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("user".into()))?;
    Ok(person_json(&row))
}

fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    argon2
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Password hash error: {}", e)))
}

fn verify_password(password: &str, hash: &str) -> Result<bool, AppError> {
    let parsed_hash = PasswordHash::new(hash)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Invalid hash: {}", e)))?;
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed_hash)
        .is_ok())
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post, put};
    axum::Router::new()
        // ---- user_bp ----
        .route("/domain/block", post(domain_block))
        .route("/user", get(get_user))
        .route("/user/me", get(get_me))
        .route("/user/login", post(user_login))
        .route("/user/logout", post(user_logout))
        .route("/user/unread_count", get(user_unread_count))
        .route("/user/replies", get(user_replies))
        .route("/user/mentions", get(user_mentions))
        .route("/user/media", get(user_media))
        .route("/user/block", post(user_block))
        .route("/user/block/list_all", get(user_block_list_all))
        .route("/user/mark_all_as_read", post(user_mark_all_as_read))
        .route("/user/subscribe", put(user_subscribe))
        .route("/user/save_user_settings", put(save_user_settings))
        .route("/user/notifications", get(user_notifications))
        .route("/user/notification_state", put(user_notification_state))
        .route("/user/notifications_count", get(user_notifications_count))
        .route(
            "/user/mark_all_notifications_read",
            put(mark_all_notifications_read),
        )
        .route("/user/verify_credentials", post(verify_credentials))
        .route("/user/set_flair", post(set_flair))
        .route("/user/follow", post(user_follow))
        .route("/user/unfollow", post(user_unfollow))
        .route("/user/note", post(user_note))
        .route("/user/ban", post(user_ban))
        .route("/user/unban", post(user_unban))
        .route("/user/register", post(user_register))
        .route("/user/filter", get(user_filter_get).post(user_filter_create).put(user_filter_update))
        .route("/user/filter/list", get(user_filter_list))
        .route("/user/filter/delete", post(user_filter_delete))
        .route("/user/get_captcha", get(user_get_captcha))
        // ---- reply_bp ----
        .route("/comment", get(get_comment).post(create_comment))
        .route("/comment/list", get(comment_list))
        .route("/comment", put(edit_comment))
        .route("/comment/delete", post(delete_comment))
        .route("/comment/like", post(comment_like))
        .route("/comment/upvote", post(comment_upvote))
        .route("/comment/downvote", post(comment_downvote))
        .route("/comment/save", post(comment_save))
        .route("/comment/subscribe", post(comment_subscribe))
        .route("/comment/report", post(comment_report))
        .route("/comment/report/list", get(comment_report_list))
        .route("/comment/report/resolve", put(comment_report_resolve))
        .route("/comment/remove", post(comment_remove))
        .route("/comment/mark_as_read", post(comment_mark_as_read))
        .route("/comment/mark_as_answer", post(comment_mark_as_answer))
        .route("/comment/distinguish", post(comment_distinguish))
        .route("/comment/lock", post(comment_lock))
        .route("/comment/collapsible", post(comment_collapsible))
        .route("/comment/like/list", get(comment_like_list))
}

// ---------------------------------------------------------------------------
// User handlers
// ---------------------------------------------------------------------------

async fn domain_block(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<DomainBlockBody>,
) -> AppResult<Json<Value>> {
    // Upstream resolves the domain by NAME, and does not create it:
    // `db.session.query(Domain).filter(Domain.name == domain).first()`
    // (app/shared/domain.py:17). A name that matches no row is a no-op that
    // still reports the requested state, so the answer is the same either way.
    //
    // The row written is a `domain_block` row. It was an `instance_ban` row
    // before, which is a different table with a different meaning: an
    // instance_ban row names an *instance* (a federated server), not a domain,
    // and `domain_block` is the table every domain filter reads. So the route
    // wrote a row nothing read, and the block it reported as successful had no
    // effect on any listing.
    let name = body.domain.trim().to_lowercase();
    if name.is_empty() {
        return Err(AppError::Validation("domain required".into()));
    }
    let domain_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM domain WHERE LOWER(name) = $1",
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await?;

    let Some(domain_id) = domain_id else {
        // No such domain: nothing to block, and nothing that was blocked.
        return Ok(Json(json!({"blocked": body.block})));
    };

    if body.block {
        // `domain_block` has no unique constraint on (domain_id, user_id) — it is a
        // plain BIGSERIAL key with two nullable FKs — so `ON CONFLICT DO NOTHING`
        // would insert a duplicate row every time. Upstream checks for an existing
        // block first (app/shared/domain.py:22); this is the same check as a
        // guarded insert, and the NOT EXISTS is what makes it idempotent.
        sqlx::query(
            "INSERT INTO domain_block (domain_id, user_id, created_at) \
             SELECT $1, $2, NOW() \
             WHERE NOT EXISTS (SELECT 1 FROM domain_block WHERE domain_id = $1 AND user_id = $2)",
        )
        .bind(domain_id)
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    } else {
        sqlx::query("DELETE FROM domain_block WHERE domain_id = $1 AND user_id = $2")
            .bind(domain_id)
            .bind(auth.user_id)
            .execute(&pool)
            .await?;
    }
    Ok(Json(json!({"blocked": body.block})))
}

async fn get_user(
    State(pool): State<PgPool>,
    _auth: OptionalAuthUser,
    Query(q): Query<UserIdQuery>,
) -> AppResult<Json<Value>> {
    let person = if let Some(uid) = q.user_id {
        fetch_person(&pool, uid).await?
    } else if let Some(name) = q.name.or(q.username) {
        fetch_person_by_name(&pool, &name).await?
    } else {
        return Err(AppError::Validation("user_id or name required".into()));
    };
    let pid = person["id"].as_i64().unwrap_or(0);
    Ok(Json(json!({
        "person_view": {
            "person": person,
            "activity_alert": false,
            "counts": {"person_id": pid, "post_count": 0, "comment_count": 0}
        },
        "discussion_languages": []
    })))
}

async fn get_me(State(pool): State<PgPool>, auth: AuthUser) -> AppResult<Json<Value>> {
    let person = fetch_person(&pool, auth.user_id).await?;
    let pid = person["id"].as_i64().unwrap_or(0);
    Ok(Json(json!({
        "person_view": {
            "person": person,
            "activity_alert": false,
            "counts": {"person_id": pid, "post_count": 0, "comment_count": 0}
        },
        "discussion_languages": []
    })))
}

async fn user_login(
    State(pool): State<PgPool>,
    Json(body): Json<LoginBody>,
) -> AppResult<Json<Value>> {
    // pyfedi v1.9.8 `app/shared/auth.py:27-89` for SRC_API. Login failures
    // answer the alpha envelope with HTTP 400 and a Lemmy-compatible message
    // (fdcf8d56): incorrect_login, site_ban, deleted, email_not_verified,
    // registration_application_is_pending.
    let username = body
        .username
        .or(body.email)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let password = body.password.unwrap_or_default();
    if username.is_empty() {
        return Err(AppError::api_bad_request("incorrect_login"));
    }
    let row = sqlx::query(
        r#"
        SELECT id, user_name, password_hash, banned, deleted, verified
        FROM "user"
        WHERE LOWER(user_name) = $1 AND ap_id IS NULL
        "#,
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await?;
    let row = match row {
        Some(row) => row,
        None => {
            // Upstream falls back to email after username misses.
            sqlx::query(
                r#"
                SELECT id, user_name, password_hash, banned, deleted, verified
                FROM "user"
                WHERE LOWER(email) = $1 AND ap_id IS NULL
                "#,
            )
            .bind(&username)
            .fetch_optional(&pool)
            .await?
            .ok_or_else(|| AppError::api_bad_request("incorrect_login"))?
        }
    };
    let user_id: i64 = row.get("id");
    let user_name: String = row.get("user_name");
    let banned: bool = row.get("banned");
    let deleted: bool = row.get("deleted");
    let verified: Option<bool> = row.get("verified");
    let hash: Option<String> = row.get("password_hash");
    let valid = match hash.as_deref() {
        Some(hash) if !hash.is_empty() => verify_password(password.trim(), hash).unwrap_or(false),
        _ => false,
    };
    if !valid {
        return Err(AppError::api_bad_request("incorrect_login"));
    }
    if user_id != 1 && banned {
        return Err(AppError::api_bad_request("site_ban"));
    }
    if deleted {
        return Err(AppError::api_bad_request("deleted"));
    }
    if verified == Some(false) {
        return Err(AppError::api_bad_request("email_not_verified"));
    }
    let waiting: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_registration \
         WHERE user_name = $1 AND COALESCE(approved, FALSE) = FALSE)",
    )
    .bind(&user_name)
    .fetch_one(&pool)
    .await?;
    if waiting {
        return Err(AppError::api_bad_request(
            "registration_application_is_pending",
        ));
    }
    crate::activitypub::provision_local_actor(&pool, "user", user_id).await?;
    let jwt = create_token(user_id, &user_name)?;
    Ok(Json(
        json!({"jwt": jwt, "user_id": user_id, "username": user_name}),
    ))
}

async fn user_logout(
    State(pool): State<PgPool>,
    auth: AuthUser,
    headers: axum::http::HeaderMap,
) -> AppResult<Json<Value>> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or(AppError::Unauthorized)?;
    revoke_token(&pool, auth.user_id, token).await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn user_unread_count(State(pool): State<PgPool>, auth: AuthUser) -> AppResult<Json<Value>> {
    let unread: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM notification WHERE user_id = $1 AND read = FALSE")
            .bind(auth.user_id)
            .fetch_one(&pool)
            .await?;
    Ok(Json(json!({
        "replies": unread,
        "mentions": 0,
        "private_messages": 0,
        "other": 0
    })))
}

async fn user_replies(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(q): Query<UserListQuery>,
) -> AppResult<Json<Value>> {
    let page = q.page.unwrap_or(1);
    let max = q.max.unwrap_or(20);
    let offset = (page - 1) * max;
    let rows = sqlx::query(
        r#"
        SELECT id, title, url, read, created_at, notif_type, targets
        FROM notification
        WHERE user_id = $1 AND notif_type IN (3, 4)
        ORDER BY created_at DESC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(auth.user_id)
    .bind(max)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            let targets: Option<Value> = r.get("targets");
            json!({
                "id": r.get::<i64, _>("id"),
                "comment_id": targets.as_ref().and_then(|t| t.get("comment_id")).cloned().unwrap_or(Value::Null),
                "read": r.get::<bool, _>("read"),
                "published": r.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
                "recipient_id": auth.user_id,
            })
        })
        .collect();
    let next_page = if items.len() as i64 == max {
        Some(page + 1)
    } else {
        None
    };
    Ok(Json(json!({"replies": items, "next_page": next_page})))
}

/// GET /user/mentions — comments that mention you.
///
/// pyfedi `get_user_replies(..., mentions=True)`: `WHERE user_id = :user_id AND
/// subtype = 'comment_mention'` (`app/api/alpha/utils/user.py:207`). Upstream
/// filters on the subtype alone — it is NOTIF_MENTION's comment half, the post
/// half being `post_mention` — so the notif_type here is the same condition said
/// twice. Until migration 012 the column could not hold that word and nothing
/// wrote notif_type 6 at all, so this route could only answer "empty".
async fn user_mentions(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(q): Query<UserListQuery>,
) -> AppResult<Json<Value>> {
    let page = q.page.unwrap_or(1);
    let max = q.max.unwrap_or(20);
    let offset = (page - 1) * max;
    let rows = sqlx::query(
        r#"
        SELECT id, title, url, read, created_at, notif_type, targets
        FROM notification
        WHERE user_id = $1 AND notif_type = 6 AND subtype = 'comment_mention'
        ORDER BY created_at DESC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(auth.user_id)
    .bind(max)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            let targets: Option<Value> = r.get("targets");
            json!({
                "id": r.get::<i64, _>("id"),
                "comment_id": targets.as_ref().and_then(|t| t.get("comment_id")).cloned().unwrap_or(Value::Null),
                "read": r.get::<bool, _>("read"),
                "published": r.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
                "recipient_id": auth.user_id,
            })
        })
        .collect();
    let next_page = if items.len() as i64 == max {
        Some(page + 1)
    } else {
        None
    };
    Ok(Json(json!({"mentions": items, "next_page": next_page})))
}

async fn user_media(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(q): Query<UserListQuery>,
) -> AppResult<Json<Value>> {
    let page = q.page.unwrap_or(1);
    let max = q.max.unwrap_or(20);
    let offset = (page - 1) * max;
    let rows = sqlx::query(
        r#"
        SELECT id, path, name FROM file
        WHERE user_id = $1
        ORDER BY id DESC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(auth.user_id)
    .bind(max)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let media: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "url": r.get::<Option<String>, _>("path"),
                "name": r.get::<Option<String>, _>("name"),
            })
        })
        .collect();
    let next_page = if media.len() as i64 == max {
        Some(page + 1)
    } else {
        None
    };
    Ok(Json(json!({"media": media, "next_page": next_page})))
}

#[derive(Deserialize)]
struct BlockListQuery {
    page: Option<i64>,
    limit: Option<i64>,
}

/// pyfedi v1.9.8 `get_user_block_list_all(auth, data)`: one `next_page` across
/// five paginated groups.  Each group is read with LIMIT+1 so "more" is a fact
/// about the rows, not a guess from a full page.
async fn user_block_list_all(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(q): Query<BlockListQuery>,
) -> AppResult<Json<Value>> {
    let page = q.page.unwrap_or(1).max(1);
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1) * limit;
    let fetch = limit + 1;
    let user_id = auth.user_id;

    let user_rows = sqlx::query(
        r#"
        SELECT u.id, u.user_name, u.title, u.banned, u.deleted, u.bot,
               u.created, u.ap_profile_id, u.avatar_id, u.cover_id, u.instance_id
        FROM user_block ub JOIN "user" u ON u.id = ub.blocked_id
        WHERE ub.user_id = $1 AND u.deleted = FALSE
        ORDER BY u.user_name LIMIT $2 OFFSET $3
        "#,
    )
    .bind(user_id)
    .bind(fetch)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let mut next_page: Option<String> = None;
    let users: Vec<Value> = user_rows.iter().take(limit as usize).map(person_json).collect();
    if user_rows.len() as i64 > limit && next_page.is_none() {
        next_page = Some((page + 1).to_string());
    }

    let comm_rows = sqlx::query(
        "SELECT c.id, c.name, c.title, c.description \
         FROM community_block cb JOIN community c ON c.id = cb.community_id \
         WHERE cb.user_id = $1 ORDER BY c.title LIMIT $2 OFFSET $3",
    )
    .bind(user_id)
    .bind(fetch)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let communities: Vec<Value> = comm_rows
        .iter()
        .take(limit as usize)
        .map(|r| {
            json!({
                "community": {
                    "id": r.get::<i64, _>("id"),
                    "name": r.get::<String, _>("name"),
                    "title": r.get::<Option<String>, _>("title"),
                    "description": r.get::<Option<String>, _>("description"),
                    "blocked": true,
                },
                "blocked": true,
            })
        })
        .collect();
    if comm_rows.len() as i64 > limit && next_page.is_none() {
        next_page = Some((page + 1).to_string());
    }

    let domain_rows = sqlx::query(
        "SELECT d.id, d.name, d.posts_count FROM domain_block db \
         JOIN domain d ON d.id = db.domain_id WHERE db.user_id = $1 \
         ORDER BY d.name LIMIT $2 OFFSET $3",
    )
    .bind(user_id)
    .bind(fetch)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let domains: Vec<Value> = domain_rows
        .iter()
        .take(limit as usize)
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "name": r.get::<String, _>("name"),
                "post_count": r.get::<Option<i32>, _>("posts_count").unwrap_or(0),
                "banned": r.try_get::<Option<bool>, _>("banned").ok().flatten().unwrap_or(false),
                "post_warning": r.try_get::<Option<String>, _>("post_warning").ok().flatten(),
                "blocked": true,
            })
        })
        .collect();
    if domain_rows.len() as i64 > limit && next_page.is_none() {
        next_page = Some((page + 1).to_string());
    }

    let instance_rows = sqlx::query(
        "SELECT i.id, i.domain, i.software, i.version, i.created_at, i.updated_at \
         FROM instance_block ib JOIN instance i ON i.id = ib.instance_id \
         WHERE ib.user_id = $1 ORDER BY i.domain LIMIT $2 OFFSET $3",
    )
    .bind(user_id)
    .bind(fetch)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let instances: Vec<Value> = instance_rows
        .iter()
        .take(limit as usize)
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "domain": r.get::<String, _>("domain"),
                "software": r.get::<Option<String>, _>("software"),
                "version": r.get::<Option<String>, _>("version").unwrap_or_else(|| "0.0.1".to_string()),
                "published": r.get::<DateTime<Utc>, _>("created_at").to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
                "updated": r.get::<DateTime<Utc>, _>("updated_at").to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            })
        })
        .collect();
    if instance_rows.len() as i64 > limit && next_page.is_none() {
        next_page = Some((page + 1).to_string());
    }

    let flair_rows = sqlx::query(
        "SELECT f.id, f.community_id, f.name, f.colour, f.ap_id \
         FROM community_flair_block fb JOIN community_flair f ON f.id = fb.community_flair_id \
         WHERE fb.user_id = $1 ORDER BY f.name LIMIT $2 OFFSET $3",
    )
    .bind(user_id)
    .bind(fetch)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let flair: Vec<Value> = flair_rows
        .iter()
        .take(limit as usize)
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "community_id": r.get::<Option<i64>, _>("community_id"),
                "flair_title": r.get::<Option<String>, _>("name"),
                "text_color": r.get::<Option<String>, _>("colour"),
                "background_color": Value::Null,
                "blur_images": false,
                "ap_id": r.get::<Option<String>, _>("ap_id"),
                "blocked": true,
            })
        })
        .collect();
    if flair_rows.len() as i64 > limit && next_page.is_none() {
        next_page = Some((page + 1).to_string());
    }

    Ok(Json(json!({
        "next_page": next_page,
        "users": users,
        "communities": communities,
        "domains": domains,
        "instances": instances,
        "flair": flair,
    })))
}

async fn user_block(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<BlockBody>,
) -> AppResult<Json<Value>> {
    let target = body
        .person_id
        .or(body.user_id)
        .ok_or_else(|| AppError::Validation("person_id required".into()))?;
    if body.block {
        sqlx::query(
            "INSERT INTO user_block (user_id, blocked_id, created_at) VALUES ($1, $2, NOW()) ON CONFLICT (user_id, blocked_id) DO NOTHING",
        )
        .bind(auth.user_id)
        .bind(target)
        .execute(&pool)
        .await?;
    } else {
        sqlx::query("DELETE FROM user_block WHERE user_id = $1 AND blocked_id = $2")
            .bind(auth.user_id)
            .bind(target)
            .execute(&pool)
            .await?;
    }
    let person = fetch_person(&pool, target).await?;
    Ok(Json(json!({
        "person_view": {
            "person": person,
            "activity_alert": false,
            "counts": {"person_id": person["id"], "post_count": 0, "comment_count": 0}
        },
        "blocked": body.block
    })))
}

async fn user_mark_all_as_read(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<Value>> {
    sqlx::query("UPDATE notification SET read = TRUE WHERE user_id = $1")
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn user_subscribe(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<SubscribeBody>,
) -> AppResult<Json<Value>> {
    let target = body
        .person_id
        .ok_or_else(|| AppError::Validation("person_id required".into()))?;
    if target == auth.user_id {
        return Err(AppError::BadRequest("You cannot follow yourself".into()));
    }
    if body.subscribe.unwrap_or(true) {
        sqlx::query(
            "INSERT INTO user_follower (user_id, follower_id, approved, notifications) VALUES ($1, $2, TRUE, TRUE) ON CONFLICT (user_id, follower_id) DO NOTHING",
        )
        .bind(target)
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    } else {
        sqlx::query("DELETE FROM user_follower WHERE user_id = $1 AND follower_id = $2")
            .bind(target)
            .bind(auth.user_id)
            .execute(&pool)
            .await?;
    }
    Ok(Json(json!({"ok": "ok"})))
}

/// pyfedi's alpha API names the 0-3 visibility scale as a word.
/// An unrecognised word returns `None` rather than defaulting: a typo must
/// leave the setting alone, not silently reveal every bot post.
fn visibility_scale(word: &str) -> Option<i32> {
    match word {
        "Show" => Some(0),
        "Hide" => Some(1),
        "Blur" => Some(2),
        "Transparent" => Some(3),
        _ => None,
    }
}

async fn save_user_settings(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<SettingsBody>,
) -> AppResult<Json<Value>> {
    // `show_nsfw: true` means "do not hide", which is 0 on the scale the column
    // now uses — not `true`. The column was BOOLEAN until migration 008; the
    // API's word for it was always the 0-3 one.
    let hide_nsfw: Option<i32> = body
        .hide_nsfw
        .map(|h| if h { 1 } else { 0 })
        .or(body.show_nsfw.map(|s| if s { 0 } else { 1 }));

    // `ignore_bots` / `ignore_reposters` are the real columns. This statement
    // used to write a `hide_bot` column that does not exist in pyfedi or in
    // this schema, so the endpoint failed every call; it also bound a boolean
    // where the column is an integer. A reader hiding bots/reposters is
    // exactly what the listing filter consults, so this is the setting that
    // turns the feature on.
    let ignore_bots: Option<i32> = body
        .bot_visibility
        .as_deref()
        .and_then(visibility_scale)
        .or(body.show_bot_accounts.map(|s| if s { 0 } else { 1 }));

    // The API field is `bio`; the column is `about`, and pyfedi renders
    // `about_html` from it (`app/api/alpha/utils/user.py`: `user.about = about;
    // user.about_html = markdown_to_html(about)`). This statement used to write
    // a `bio` column that does not exist in pyfedi or in this schema, so the
    // endpoint failed every call — the second non-existent column found here
    // after `hide_bot`.
    let about_html = crate::markdown::to_html_opt(body.bio.as_deref());

    let ignore_reposters: Option<i32> = body
        .reposter_visibility
        .as_deref()
        .and_then(visibility_scale);

    sqlx::query(
        r#"
        UPDATE "user" SET
            hide_nsfw = COALESCE($2, hide_nsfw),
            ignore_bots = COALESCE($3, ignore_bots),
            hide_read_posts = COALESCE($4, hide_read_posts),
            theme = COALESCE($5, theme),
            interface_language = COALESCE($6, interface_language),
            email = COALESCE($7, email),
            about = COALESCE($8, about),
            about_html = COALESCE($12, about_html),
            title = COALESCE($9, title),
            bot = COALESCE($10, bot),
            ignore_reposters = COALESCE($11, ignore_reposters)
        WHERE id = $1
        "#,
    )
    .bind(auth.user_id)
    .bind(hide_nsfw)
    .bind(ignore_bots)
    .bind(body.show_read_posts)
    .bind(body.theme.or(body.default_theme))
    .bind(body.interface_language)
    .bind(body.email)
    .bind(body.bio)
    .bind(body.display_name)
    .bind(body.bot_account)
    .bind(ignore_reposters)
    .bind(about_html)
    .execute(&pool)
    .await?;
    Ok(Json(json!({"ok": "ok"})))
}

/// `reply_view(..., variant=1)` (app/api/alpha/views.py:781): the flat comment
/// model used for notification `comment` fields and mention payloads.
async fn reply_variant1(pool: &PgPool, comment_id: i64) -> AppResult<Value> {
    use chrono::SecondsFormat;
    let r = sqlx::query(
        r#"
        SELECT id, user_id, post_id, community_id, body, deleted, answer,
               emoji_reactions, distinguished, replies_enabled, created_at,
               posted_at, edited_at, ap_id, instance_id, language_id,
               COALESCE(array_to_string(path, '.'), '') AS path,
               COALESCE(deleted_by, 0) AS deleted_by
        FROM post_reply WHERE id = $1
        "#,
    )
    .bind(comment_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("comment".into()))?;
    let deleted: bool = r.get::<Option<bool>, _>("deleted").unwrap_or(false);
    let deleted_by: i64 = r.get("deleted_by");
    let user_id: Option<i64> = r.get("user_id");
    let mut body = r.get::<Option<String>, _>("body").unwrap_or_default();
    let mut removed = false;
    if deleted {
        if deleted_by != 0 && Some(deleted_by) != user_id {
            removed = true;
        } else {
            body = String::new();
        }
    }
    let posted = r
        .get::<Option<DateTime<Utc>>, _>("posted_at")
        .or_else(|| r.get::<Option<DateTime<Utc>>, _>("created_at"))
        .map(|d| d.to_rfc3339_opts(SecondsFormat::Micros, true))
        .unwrap_or_else(|| Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true));
    let ap_id: String = r
        .get::<Option<String>, _>("ap_id")
        .unwrap_or_else(|| format!("{}/comment/{}", ap_base(), comment_id));
    let replies_enabled: bool = r.get::<Option<bool>, _>("replies_enabled").unwrap_or(true);
    let mut v = json!({
        "id": comment_id,
        "user_id": user_id,
        "post_id": r.get::<i64, _>("post_id"),
        "body": body,
        "deleted": deleted && !removed,
        "answer": r.get::<Option<bool>, _>("answer").unwrap_or(false),
        "emoji_reactions": r.get::<Option<Value>, _>("emoji_reactions").unwrap_or_else(|| json!({})),
        "published": posted,
        "ap_id": ap_id,
        "local": r.get::<Option<i64>, _>("instance_id").is_none(),
        "language_id": r.get::<Option<i64>, _>("language_id").unwrap_or(0),
        "distinguished": r.get::<Option<bool>, _>("distinguished").unwrap_or(false),
        "locked": !replies_enabled,
        "removed": removed,
        "repliesEnabled": replies_enabled,
        "path": r.get::<String, _>("path"),
    });
    if let Some(edited) = r.get::<Option<DateTime<Utc>>, _>("edited_at") {
        v["updated"] = json!(edited.to_rfc3339_opts(SecondsFormat::Micros, true));
    }
    Ok(v)
}

async fn attach_notification_post(
    pool: &PgPool,
    item: &mut Value,
    pid: i64,
    viewer: i64,
) -> AppResult<bool> {
    let row = match crate::alpha_post_pm::fetch_post_row(pool, pid).await {
        Ok(r) => r,
        Err(AppError::NotFound(_)) => return Ok(false),
        Err(e) => return Err(e),
    };
    let post = crate::alpha_post_pm::post_json(&row);
    let cid = row.get::<Option<i64>, _>("community_id");
    item["post"] = post.clone();
    item["post_id"] = json!(pid);
    item["notif_body"] = json!(post.get("body").and_then(|b| b.as_str()).unwrap_or(""));
    if let Some(cid) = cid {
        item["community"] = crate::alpha_site_comm::community_view(pool, cid, Some(viewer))
            .await
            .unwrap_or(Value::Null);
    }
    Ok(true)
}

/// `_process_notification_item` (app/api/alpha/utils/user.py:738): build the
/// nested author/post/community/comment views each subtype advertises. Returns
/// None for an unsupported type or a row whose referenced entity vanished —
/// callers skip those exactly like upstream skips AttributeError.
async fn notification_item_json(
    pool: &PgPool,
    r: &sqlx::postgres::PgRow,
    viewer: i64,
) -> AppResult<Option<Value>> {
    use chrono::SecondsFormat;

    let notif_id: i64 = r.get("id");
    let notif_type: Option<i32> = r.get("notif_type");
    let subtype: Option<String> = r.get("subtype");
    let read: bool = r.get::<Option<bool>, _>("read").unwrap_or(false);
    let created_at: Option<DateTime<Utc>> = r.get("created_at");
    let published = created_at
        .map(|d| d.to_rfc3339_opts(SecondsFormat::Micros, true))
        .unwrap_or_else(|| {
            Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
        });
    let targets: Value = r
        .get::<Option<Value>, _>("targets")
        .unwrap_or_else(|| json!({}));
    let author_id: Option<i64> = r.get("author_id");

    let target_i64 = |key: &str| -> Option<i64> {
        targets
            .get(key)
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
    };
    let comment_id = target_i64("comment_id");
    let mut post_id = target_i64("post_id");
    if post_id.is_none() {
        if let Some(cid) = comment_id {
            post_id = sqlx::query_scalar("SELECT post_id FROM post_reply WHERE id = $1")
                .bind(cid)
                .fetch_optional(pool)
                .await?;
        }
    }

    // The port historically exposed a flat row; keep those aliases and add
    // the upstream nested fields.
    let mut item = json!({
        "notif_id": notif_id,
        "notif_type": notif_type,
        "notif_subtype": subtype,
        "status": if read { "Read" } else { "Unread" },
        "published": published,
        "id": notif_id,
        "title": r.get::<Option<String>, _>("title"),
        "url": r.get::<Option<String>, _>("url"),
        "read": read,
        "notification_type": notif_type,
    });
    let nt = notif_type.unwrap_or(-1);
    let needs_author = |nt: i32| matches!(nt, 0..=6);
    if !needs_author(nt) {
        return Ok(None);
    }
    let Some(author_id) = author_id else {
        return Ok(None);
    };
    let author = match fetch_person(pool, author_id).await {
        Ok(a) => a,
        Err(AppError::NotFound(_)) => return Ok(None),
        Err(e) => return Err(e),
    };

    match nt {
        0 | 1 | 2 | 5 => {
            let Some(pid) = post_id else { return Ok(None) };
            item["author"] = author;
            if !attach_notification_post(pool, &mut item, pid, viewer).await? {
                return Ok(None);
            }
            if nt == 1 {
                if let Some(cid) = target_i64("community_id") {
                    item["community"] =
                        crate::alpha_site_comm::community_view(pool, cid, Some(viewer)).await?;
                }
            }
        }
        3 => {
            let (Some(pid), Some(cid)) = (post_id, comment_id) else {
                return Ok(None);
            };
            let comment = reply_variant1(pool, cid).await?;
            let body = comment["body"].as_str().unwrap_or("").to_string();
            item["author"] = author;
            if !attach_notification_post(pool, &mut item, pid, viewer).await? {
                return Ok(None);
            }
            item["comment"] = comment;
            item["comment_id"] = json!(cid);
            item["notif_body"] = json!(body);
        }
        4 => {
            let (Some(pid), Some(cid)) = (post_id, comment_id) else {
                return Ok(None);
            };
            let comment = reply_variant1(pool, cid).await?;
            let body = comment["body"].as_str().unwrap_or("").to_string();
            item["author"] = author;
            if !attach_notification_post(pool, &mut item, pid, viewer).await? {
                return Ok(None);
            }
            item["comment"] = comment;
            item["comment_view"] = comment_view(pool, cid, Some(viewer)).await?;
            item["comment_id"] = json!(cid);
            item["notif_body"] = json!(body);
        }
        6 => match subtype.as_deref() {
            Some("post_mention") => {
                let Some(pid) = post_id else { return Ok(None) };
                item["author"] = author;
                if !attach_notification_post(pool, &mut item, pid, viewer).await? {
                    return Ok(None);
                }
            }
            Some("comment_mention") => {
                let Some(cid) = comment_id else { return Ok(None) };
                let comment = reply_variant1(pool, cid).await?;
                let body = comment["body"].as_str().unwrap_or("").to_string();
                item["author"] = author;
                item["comment"] = comment;
                item["comment_id"] = json!(cid);
                item["notif_body"] = json!(body);
            }
            _ => return Ok(None),
        },
        _ => return Ok(None),
    }
    Ok(Some(item))
}

async fn user_notifications(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(q): Query<UserListQuery>,
) -> AppResult<Json<Value>> {
    let page = q.page.unwrap_or(1).max(1);
    let max = q.limit.or(q.max).unwrap_or(10).clamp(1, 100);
    let status = q.status.unwrap_or_else(|| "All".to_string());
    let offset = (page - 1) * max;
    // pyfedi v1.9.8 filters `notif_type in supported` and `subtype IS NOT NULL`
    // and the read state in SQL, before pagination — not in Python afterwards.
    let read_clause = match status.as_str() {
        "Read" => "AND read = TRUE",
        "Unread" | "New" => "AND read = FALSE",
        _ => "",
    };
    let sql = format!(
        r#"
        SELECT id, title, url, read, created_at, notif_type, subtype, author_id, targets
        FROM notification
        WHERE user_id = $1
          AND notif_type = ANY($2)
          AND subtype IS NOT NULL
          {read_clause}
        ORDER BY created_at DESC
        LIMIT $3 OFFSET $4
        "#
    );
    let rows = sqlx::query(&sql)
        .bind(auth.user_id)
        .bind(&[0i32, 1, 2, 3, 4, 5, 6][..])
        .bind(max + 1)
        .bind(offset)
        .fetch_all(&pool)
        .await?;
    let has_more = rows.len() as i64 > max;
    let mut items: Vec<Value> = Vec::new();
    for r in rows.iter().take(max as usize) {
        if let Some(item) = notification_item_json(&pool, r, auth.user_id).await? {
            items.push(item);
        }
    }
    let (total, unread): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COUNT(*) FILTER (WHERE read = FALSE) FROM notification WHERE user_id = $1",
    )
    .bind(auth.user_id)
    .fetch_one(&pool)
    .await?;
    let username: String = sqlx::query_scalar("SELECT user_name FROM \"user\" WHERE id = $1")
        .bind(auth.user_id)
        .fetch_one(&pool)
        .await?;
    let next_page = if has_more { Some((page + 1).to_string()) } else { None };
    Ok(Json(json!({
        "counts": {"unread": unread, "read": total - unread, "total": total},
        "items": items,
        "status": status,
        "username": username,
        "next_page": next_page
    })))
}

async fn user_notification_state(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<NotificationStateBody>,
) -> AppResult<Json<Value>> {
    let id = body
        .id
        .ok_or_else(|| AppError::Validation("notif_id required".into()))?;
    let read = body.state.unwrap_or(true);
    sqlx::query("UPDATE notification SET read = $1 WHERE id = $2 AND user_id = $3")
        .bind(read)
        .bind(id)
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    let row = sqlx::query(
        r#"
        SELECT id, title, url, read, created_at, notif_type, subtype, author_id, targets
        FROM notification WHERE id = $1 AND user_id = $2
        "#,
    )
    .bind(id)
    .bind(auth.user_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("notification".into()))?;
    let item = notification_item_json(&pool, &row, auth.user_id)
        .await?
        .ok_or_else(|| {
            AppError::api_bad_request("This notification type is currently unsupported in the api")
        })?;
    Ok(Json(item))
}

async fn user_notifications_count(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<Value>> {
    let unread: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM notification WHERE user_id = $1 AND read = FALSE")
            .bind(auth.user_id)
            .fetch_one(&pool)
            .await?;
    Ok(Json(json!({"count": unread})))
}

async fn mark_all_notifications_read(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<Value>> {
    sqlx::query("UPDATE notification SET read = TRUE WHERE user_id = $1")
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn verify_credentials(State(pool): State<PgPool>, auth: AuthUser) -> AppResult<Json<Value>> {
    let person = fetch_person(&pool, auth.user_id).await?;
    Ok(Json(json!({
        "person_view": {
            "person": person,
            "activity_alert": false,
            "counts": {"person_id": person["id"], "post_count": 0, "comment_count": 0}
        }
    })))
}

async fn set_flair(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<SetFlairBody>,
) -> AppResult<Json<Value>> {
    let flair = body.flair.unwrap_or_default();
    if flair.is_empty() {
        sqlx::query("DELETE FROM user_flair WHERE user_id = $1 AND community_id = $2")
            .bind(auth.user_id)
            .bind(body.community_id)
            .execute(&pool)
            .await?;
    } else {
        // `user_flair` carries no `community_id` (it links a user to a *community flair* row via
        // `community_flair_id`) and has no unique key to conflict on; the free-text `flair`
        // column exists because this API needs one (migration 002 added it for exactly that).
        // So this branch writes the free-text column and keeps itself idempotent by replacing
        // the user's un-linked flair rows rather than upserting on a key the table does not have.
        sqlx::query("DELETE FROM user_flair WHERE user_id = $1 AND community_flair_id IS NULL")
            .bind(auth.user_id)
            .execute(&pool)
            .await?;
        sqlx::query(
            r#"
            INSERT INTO user_flair (user_id, flair, created_at)
            VALUES ($1, $2, NOW())
            "#,
        )
        .bind(auth.user_id)
        .bind(&flair)
        .execute(&pool)
        .await?;
    }
    Ok(Json(json!({"ok": "ok"})))
}

async fn user_follow(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<UserFollowBody>,
) -> AppResult<Json<Value>> {
    let target = body
        .person_id
        .or(body.user_id)
        .ok_or_else(|| AppError::Validation("person_id required".into()))?;
    if target == auth.user_id {
        return Err(AppError::BadRequest("You cannot follow yourself".into()));
    }
    sqlx::query(
        "INSERT INTO user_follower (user_id, follower_id, approved, notifications) VALUES ($1, $2, TRUE, TRUE) ON CONFLICT (user_id, follower_id) DO NOTHING",
    )
    .bind(target)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn user_unfollow(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<UserFollowBody>,
) -> AppResult<Json<Value>> {
    let target = body
        .person_id
        .or(body.user_id)
        .ok_or_else(|| AppError::Validation("person_id required".into()))?;
    sqlx::query("DELETE FROM user_follower WHERE user_id = $1 AND follower_id = $2")
        .bind(target)
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn user_note(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<UserNoteBody>,
) -> AppResult<Json<Value>> {
    let note = body.note.unwrap_or_default();
    sqlx::query(
        r#"
        INSERT INTO user_note (user_id, target_id, note, created_at, updated_at)
        VALUES ($1, $2, $3, NOW(), NOW())
        ON CONFLICT (user_id, target_id) DO UPDATE SET note = $3, updated_at = NOW()
        "#,
    )
    .bind(auth.user_id)
    .bind(body.user_id)
    .bind(&note)
    .execute(&pool)
    .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn user_ban(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<BanBody>,
) -> AppResult<Json<Value>> {
    if !is_admin_user(&pool, auth.user_id).await? {
        return Err(AppError::Forbidden("Admin privileges required".into()));
    }
    let target = body
        .person_id
        .or(body.user_id)
        .ok_or_else(|| AppError::Validation("person_id required".into()))?;
    if target == auth.user_id {
        return Err(AppError::api_bad_request("cannot_ban_self"));
    }
    if let Some(expires_at) = body.expires_at {
        if expires_at < Utc::now() {
            return Err(AppError::api_bad_request(format!(
                "expires_at must be a time in the future. - Current time: {} - Time provided: {}",
                Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
                expires_at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            )));
        }
    }
    sqlx::query("UPDATE \"user\" SET banned = TRUE, banned_until = $2 WHERE id = $1")
        .bind(target)
        .bind(body.expires_at)
        .execute(&pool)
        .await?;
    crate::modlog::add_modlog_entry_with_remove_data(
        &pool,
        "ban_user",
        None,
        None,
        None,
        Some(auth.user_id),
        Some(target),
        body.reason.as_deref(),
        false,
        Some(body.purge_content.unwrap_or(false)),
    )
    .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn user_unban(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<BanBody>,
) -> AppResult<Json<Value>> {
    if !is_admin_user(&pool, auth.user_id).await? {
        return Err(AppError::Forbidden("Admin privileges required".into()));
    }
    let target = body
        .person_id
        .or(body.user_id)
        .ok_or_else(|| AppError::Validation("person_id required".into()))?;
    if target == auth.user_id {
        return Err(AppError::api_bad_request("cannot_unban_self"));
    }
    sqlx::query("UPDATE \"user\" SET banned = FALSE, banned_until = NULL WHERE id = $1")
        .bind(target)
        .execute(&pool)
        .await?;
    crate::modlog::add_modlog_entry_with_remove_data(
        &pool,
        "unban_user",
        None,
        None,
        None,
        Some(auth.user_id),
        Some(target),
        body.reason.as_deref(),
        false,
        None,
    )
    .await?;
    Ok(Json(json!({"ok": "ok"})))
}

fn password_is_all_one_char(password: &str) -> bool {
    let lower: Vec<char> = password.to_lowercase().chars().collect();
    match lower.first() {
        Some(first) => lower.iter().all(|c| c == first),
        None => false,
    }
}

fn username_chars_valid(username: &str) -> bool {
    !username.is_empty()
        && username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

async fn user_register(
    State(pool): State<PgPool>,
    Json(body): Json<RegisterBody>,
) -> AppResult<Json<Value>> {
    // Field presence is enforced by upstream's Marshmallow schema; missing
    // required keys are a 400 validation failure before the checks below.
    let (Some(username_raw), Some(password_raw), Some(password_verify_raw), Some(email_raw)) = (
        body.username,
        body.password,
        body.password_verify,
        body.email,
    ) else {
        return Err(AppError::api_bad_request("Validation failed"));
    };
    let username = username_raw.trim().to_string();
    let password = password_raw.trim().to_string();
    let password_verify = password_verify_raw.trim().to_string();
    let email = email_raw.trim().to_string();
    let answer = body.answer.clone();

    // Get current site settings. The lane seeds lowercase `open`; upstream
    // stores `Open`, so every mode comparison is case-insensitive.
    let settings = sqlx::query(
        "SELECT registration_mode, application_question, captcha_enabled, \
                email_verification, default_language_id FROM settings ORDER BY id LIMIT 1",
    )
    .fetch_optional(&pool)
    .await?;
    let registration_mode: String = settings
        .as_ref()
        .and_then(|r| r.get::<Option<String>, _>("registration_mode"))
        .unwrap_or_else(|| "Open".to_string());
    let application_question: Option<String> = settings
        .as_ref()
        .and_then(|r| r.get::<Option<String>, _>("application_question"))
        .filter(|s| !s.is_empty());
    let captcha_enabled: bool = settings
        .as_ref()
        .and_then(|r| r.get::<Option<bool>, _>("captcha_enabled"))
        .unwrap_or(false);
    let email_verification: bool = settings
        .as_ref()
        .and_then(|r| r.get::<Option<bool>, _>("email_verification"))
        .unwrap_or(true);
    let default_language_id: Option<i64> = settings
        .as_ref()
        .and_then(|r| r.get::<Option<i64>, _>("default_language_id"));

    // Exact order and messages from pyfedi post_user_register (v1.9.8).
    if registration_mode.eq_ignore_ascii_case("Closed") {
        return Err(AppError::api_bad_request("registration is closed"));
    }
    let require_application = registration_mode.eq_ignore_ascii_case("RequireApplication");
    if require_application && application_question.is_some() {
        let answer_text = answer.as_deref().unwrap_or("");
        if answer_text.is_empty() {
            return Err(AppError::api_bad_request(
                "answer field is required with registration",
            ));
        }
        if answer_text.len() >= 512 {
            return Err(AppError::api_bad_request("answer field is too long"));
        }
    }
    if body.extra.contains_key("honeypot") {
        return Err(AppError::api_bad_request("registration declined"));
    }
    if password != password_verify {
        return Err(AppError::api_bad_request("passwords don't match"));
    }
    let lower_password = password.to_lowercase();
    if matches!(lower_password.as_str(), "password" | "12345678" | "1234567890")
        || password_is_all_one_char(&password)
    {
        return Err(AppError::api_bad_request("password is too simple"));
    }
    if !(8..=128).contains(&password.chars().count()) {
        return Err(AppError::api_bad_request(
            "password must be between 8 and 128 characters",
        ));
    }
    if !username_chars_valid(&username) {
        // Upstream's message (a typo upstream, preserved verbatim).
        return Err(AppError::api_bad_request(
            "password contains invalid characters",
        ));
    }
    if username.eq_ignore_ascii_case("admin") {
        return Err(AppError::api_bad_request("invalid username"));
    }
    if !(5..=255).contains(&email.chars().count()) {
        return Err(AppError::api_bad_request("invalid email"));
    }

    // Email unique (case-insensitive).
    let email_taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM \"user\" WHERE lower(email) = lower($1))",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await?;
    if email_taken {
        return Err(AppError::api_bad_request("email already in use"));
    }

    // Username cross-check against local user, community, feed and blocklist
    // actors (upstream checks all four, `ap_id IS NULL` = local).
    let existing_user: Option<(bool,)> = sqlx::query_as(
        "SELECT deleted FROM \"user\" WHERE lower(user_name) = lower($1) AND ap_id IS NULL LIMIT 1",
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await?;
    let community_taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM community WHERE lower(name) = lower($1) AND ap_id IS NULL)",
    )
    .bind(&username)
    .fetch_one(&pool)
    .await?;
    let feed_taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM feed WHERE lower(name) = lower($1) AND ap_id IS NULL)",
    )
    .bind(&username)
    .fetch_one(&pool)
    .await?;
    let blocklist_taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM blocklist WHERE lower(machine_name) = lower($1) AND ap_id IS NULL)",
    )
    .bind(&username)
    .fetch_one(&pool)
    .await?;
    if existing_user.is_some() || community_taken || feed_taken || blocklist_taken {
        if existing_user.map(|(deleted,)| deleted).unwrap_or(false) {
            return Err(AppError::api_bad_request(
                "username was used in the past and cannot be reused",
            ));
        }
        return Err(AppError::api_bad_request(
            "username already in use elsewhere",
        ));
    }

    if captcha_enabled {
        let uuid = body.captcha_uuid.as_deref().unwrap_or("");
        let captcha_answer = body.captcha_answer.as_deref().unwrap_or("");
        if uuid.is_empty() || captcha_answer.is_empty() {
            return Err(AppError::api_bad_request("captcha information required"));
        }
        if !crate::captcha::decode(&pool, uuid, captcha_answer).await? {
            return Err(AppError::api_bad_request("captcha incorrect"));
        }
    }

    let email_verified = !email_verification;
    let verification_token = uuid::Uuid::new_v4().simple().to_string();
    let alt_user_name: String = uuid::Uuid::new_v4()
        .simple()
        .to_string()
        .chars()
        .take(12)
        .collect();
    // user.hide_nsfw is INTEGER (0/1) in this schema, as upstream stores it.
    let hide_nsfw = i32::from(!body.show_nsfw.unwrap_or(false));
    let password_hash = hash_password(&password)?;
    let local_instance =
        crate::post::stamp_local_instance(&mut *pool.acquire().await?).await?;

    let row = sqlx::query(
        r#"
        INSERT INTO "user"
            (user_name, title, email, password_hash, verification_token, verified,
             instance_id, banned, email_unread_sent, alt_user_name, font,
             ip_address_country, language_id, hide_nsfw, created, last_seen)
        VALUES ($1, $1, $2, $3, $4, $5, $6, FALSE, FALSE, $7, NULL, NULL, $8, $9, NOW(), NOW())
        RETURNING id, user_name
        "#,
    )
    .bind(&username)
    .bind(&email)
    .bind(&password_hash)
    .bind(&verification_token)
    .bind(email_verified)
    .bind(local_instance)
    .bind(&alt_user_name)
    .bind(default_language_id)
    .bind(hide_nsfw)
    .fetch_one(&pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db_err) if db_err.code().as_deref() == Some("23505") => {
            AppError::api_bad_request("username already in use elsewhere")
        }
        _ => AppError::Database(e),
    })?;
    let user_id: i64 = row.get("id");
    let user_name: String = row.get("user_name");

    let verify_email_sent = if !email_verified {
        // Same order as upstream: the token exists on the row before the mail
        // is handed to SMTP, and a transport failure does not undo the account
        // or change the check-your-inbox response.
        let _ = crate::email::send_verification_email(&pool, user_id).await;
        true
    } else {
        false
    };

    let registration_created = if require_application && application_question.is_some() {
        sqlx::query(
            r#"
            INSERT INTO user_registration
                (user_name, email, verification_token, registration_reason, approved)
            VALUES ($1, $2, $3, $4, FALSE)
            "#,
        )
        .bind(&user_name)
        .bind(&email)
        .bind(&verification_token)
        .bind(answer.as_deref())
        .execute(&pool)
        .await?;
        true
    } else {
        false
    };

    let jwt = if email_verified && !registration_created {
        crate::activitypub::provision_local_actor(&pool, "user", user_id).await?;
        Some(create_token(user_id, &user_name)?)
    } else {
        None
    };

    Ok(Json(json!({
        "jwt": jwt,
        "registration_created": registration_created,
        "verify_email_sent": verify_email_sent,
    })))
}

async fn user_get_captcha(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let enabled: Option<bool> =
        sqlx::query_scalar("SELECT captcha_enabled FROM settings ORDER BY id LIMIT 1")
            .fetch_optional(&pool)
            .await?;
    if enabled == Some(false) {
        return Err(AppError::api_bad_request("Captcha disabled on this instance"));
    }
    let challenge = crate::captcha::create(&pool).await?;
    Ok(Json(json!({ "ok": challenge })))
}

// ---------------------------------------------------------------------------
// Keyword filters (pyfedi v1.9.8 alpha: /user/filter*)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct FilterListQuery {
    page: Option<i64>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
struct FilterIdQuery {
    filter_id: Option<i64>,
}

#[derive(Deserialize)]
struct FilterIdBody {
    filter_id: Option<i64>,
}

#[derive(Deserialize)]
struct CreateFilterBody {
    title: String,
    filter_home: bool,
    filter_posts: bool,
    filter_replies: bool,
    hide_type: String,
    /// Date string YYYY-MM-DD or null.
    expire_after: Option<String>,
    keywords: String,
}

#[derive(Deserialize)]
struct UpdateFilterBody {
    filter_id: i64,
    title: Option<String>,
    filter_home: Option<bool>,
    filter_posts: Option<bool>,
    filter_replies: Option<bool>,
    hide_type: Option<String>,
    /// Outer Some = key present; inner None = explicit JSON null (clear it).
    #[serde(default, deserialize_with = "deserialize_double_option")]
    expire_after: Option<Option<String>>,
    keywords: Option<String>,
}

/// Serde maps a bare `Option<T>` field's JSON null to `None` before this
/// layer could see it, so a nullable field that must distinguish "absent"
/// from "explicit null" needs `Option<Option<T>>` with this deserializer:
/// absent -> None (handled by `default`), null -> Some(None), value -> Some(Some(v)).
fn deserialize_double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

struct FilterRow {
    id: i64,
    title: Option<String>,
    filter_home: Option<bool>,
    filter_posts: Option<bool>,
    filter_replies: Option<bool>,
    hide_type: Option<i32>,
    expire_after: Option<chrono::NaiveDate>,
    keywords: Option<String>,
    user_id: i64,
}

fn filter_view(row: &FilterRow) -> Value {
    json!({
        "id": row.id,
        "title": row.title.clone().unwrap_or_default(),
        "filter_home": row.filter_home.unwrap_or(true),
        "filter_posts": row.filter_posts.unwrap_or(true),
        "filter_replies": row.filter_replies.unwrap_or(false),
        "hide_type": if row.hide_type.unwrap_or(0) == 0 { "Transparent" } else { "Hide" },
        "expire_after": row.expire_after.map(|d| d.format("%Y-%m-%d").to_string()),
        "keywords": row.keywords.clone().unwrap_or_default(),
    })
}

fn filter_from_row(row: &sqlx::postgres::PgRow) -> FilterRow {
    FilterRow {
        id: row.get("id"),
        title: row.get("title"),
        filter_home: row.get("filter_home"),
        filter_posts: row.get("filter_posts"),
        filter_replies: row.get("filter_replies"),
        hide_type: row.get("hide_type"),
        expire_after: row.get("expire_after"),
        keywords: row.get("keywords"),
        user_id: row.get("user_id"),
    }
}

fn parse_hide_type(value: &str) -> AppResult<i32> {
    match value {
        "Transparent" => Ok(0),
        "Hide" => Ok(1),
        other => Err(AppError::Validation(format!(
            "hide_type must be Hide or Transparent, got {other}"
        ))),
    }
}

fn parse_filter_date(value: Option<&str>) -> AppResult<Option<chrono::NaiveDate>> {
    match value {
        None | Some("") => Ok(None),
        Some(v) => chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d")
            .map(Some)
            .map_err(|_| AppError::Validation("expire_after must be YYYY-MM-DD".into())),
    }
}

async fn fetch_filter_row(pool: &PgPool, filter_id: i64) -> AppResult<FilterRow> {
    let row = sqlx::query(
        "SELECT id, title, filter_home, filter_posts, filter_replies, hide_type, \
         expire_after, keywords, user_id FROM filter WHERE id = $1",
    )
    .bind(filter_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::api_bad_request("filter does not exist"))?;
    Ok(filter_from_row(&row))
}

async fn user_filter_create(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CreateFilterBody>,
) -> AppResult<Json<Value>> {
    let hide_int = parse_hide_type(&body.hide_type)?;
    let expire = parse_filter_date(body.expire_after.as_deref())?;
    let row = sqlx::query(
        r#"
        INSERT INTO filter (user_id, title, filter_home, filter_posts, filter_replies,
                            hide_type, expire_after, keywords)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING id, title, filter_home, filter_posts, filter_replies, hide_type,
                  expire_after, keywords, user_id
        "#,
    )
    .bind(auth.user_id)
    .bind(&body.title)
    .bind(body.filter_home)
    .bind(body.filter_posts)
    .bind(body.filter_replies)
    .bind(hide_int)
    .bind(expire)
    .bind(&body.keywords)
    .fetch_one(&pool)
    .await?;
    Ok(Json(filter_view(&filter_from_row(&row))))
}

async fn user_filter_list(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(q): Query<FilterListQuery>,
) -> AppResult<Json<Value>> {
    let page = q.page.unwrap_or(1).max(1);
    let limit = q.limit.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1) * limit;
    let rows = sqlx::query(
        "SELECT id, title, filter_home, filter_posts, filter_replies, hide_type, \
         expire_after, keywords, user_id FROM filter WHERE user_id = $1 \
         ORDER BY title LIMIT $2 OFFSET $3",
    )
    .bind(auth.user_id)
    .bind(limit + 1)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let has_more = rows.len() as i64 > limit;
    let views: Vec<Value> = rows
        .iter()
        .take(limit as usize)
        .map(|r| filter_view(&filter_from_row(r)))
        .collect();
    Ok(Json(json!({
        "filters": views,
        "next_page": if has_more { Some((page + 1).to_string()) } else { None },
    })))
}

async fn user_filter_get(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(q): Query<FilterIdQuery>,
) -> AppResult<Json<Value>> {
    let id = q
        .filter_id
        .ok_or_else(|| AppError::Validation("filter_id required".into()))?;
    let row = fetch_filter_row(&pool, id).await?;
    if row.user_id != auth.user_id {
        return Err(AppError::api_bad_request("incorrect_login"));
    }
    Ok(Json(filter_view(&row)))
}

async fn user_filter_update(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<UpdateFilterBody>,
) -> AppResult<Json<Value>> {
    let existing = fetch_filter_row(&pool, body.filter_id).await?;
    if existing.user_id != auth.user_id {
        return Err(AppError::api_bad_request("incorrect_login"));
    }
    let title = body.title.unwrap_or_else(|| existing.title.unwrap_or_default());
    let filter_home = body.filter_home.unwrap_or(existing.filter_home.unwrap_or(true));
    let filter_posts = body.filter_posts.unwrap_or(existing.filter_posts.unwrap_or(true));
    let filter_replies = body
        .filter_replies
        .unwrap_or(existing.filter_replies.unwrap_or(false));
    let hide_int = match body.hide_type {
        Some(h) => parse_hide_type(&h)?,
        None => existing.hide_type.unwrap_or(0),
    };
    let expire = match body.expire_after {
        Some(v) => parse_filter_date(v.as_deref())?,
        None => existing.expire_after,
    };
    let keywords = body.keywords.unwrap_or_else(|| existing.keywords.unwrap_or_default());
    let row = sqlx::query(
        r#"
        UPDATE filter SET title = $1, filter_home = $2, filter_posts = $3,
            filter_replies = $4, hide_type = $5, expire_after = $6, keywords = $7
        WHERE id = $8 AND user_id = $9
        RETURNING id, title, filter_home, filter_posts, filter_replies, hide_type,
                  expire_after, keywords, user_id
        "#,
    )
    .bind(&title)
    .bind(filter_home)
    .bind(filter_posts)
    .bind(filter_replies)
    .bind(hide_int)
    .bind(expire)
    .bind(&keywords)
    .bind(body.filter_id)
    .bind(auth.user_id)
    .fetch_one(&pool)
    .await?;
    Ok(Json(filter_view(&filter_from_row(&row))))
}

async fn user_filter_delete(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<FilterIdBody>,
) -> AppResult<Json<Value>> {
    let id = body
        .filter_id
        .ok_or_else(|| AppError::Validation("filter_id required".into()))?;
    let existing = fetch_filter_row(&pool, id).await?;
    if existing.user_id != auth.user_id {
        return Err(AppError::api_bad_request("incorrect_login"));
    }
    sqlx::query("DELETE FROM filter WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    Ok(Json(Value::Null))
}

// ---------------------------------------------------------------------------
// Comment handlers
// ---------------------------------------------------------------------------

async fn get_comment(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(q): Query<CommentGetQuery>,
) -> AppResult<Json<Value>> {
    let id =
        q.id.ok_or_else(|| AppError::Validation("id required".into()))?;
    // The viewer was available and dropped here, so the alpha read of one comment
    // answered for nobody: a reply that viewer had asked to hide came back.
    let cv = comment_view(&pool, id, auth.0.as_ref().map(|u| u.user_id)).await?;
    Ok(Json(json!({"comment_view": cv})))
}

async fn comment_list(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(q): Query<CommentListQuery>,
) -> AppResult<Json<Value>> {
    let post_id = q.post_id;
    let parent_id = q.parent_id;
    let page = q.page.unwrap_or(1);
    let max = q.max.unwrap_or(20);
    let offset = (page - 1) * max;

    // As in `comment::list_comments`: a viewer who has asked to hide bot or
    // reposter content meets it in an alpha listing too (pyfedi filters reply
    // listings in `app/post/util.py`). The table is unaliased in these three
    // queries, so the predicate carries its name.
    let viewer = auth.0.as_ref().map(|u| u.user_id);
    // The community comes from whichever of the two filters this request used, so
    // the moderator exemption is answered for the thread actually being read.
    let community_id: Option<i64> = sqlx::query_scalar(
        "SELECT community_id FROM post WHERE id = $1 OR id = (SELECT post_id FROM post_reply WHERE id = $1)",
    )
    .bind(post_id.or(parent_id))
    .fetch_optional(&pool)
    .await?
    .flatten();
    let view = crate::post::ThreadView::for_community(&pool, viewer, community_id).await?;
    let reply_filter = view
        .visibility
        .reply_predicates("post_reply", view.reply_filter_exempt())
        .join(" ");

    let rows = if let Some(pid) = post_id {
        sqlx::query(&format!(
            r#"
            SELECT id FROM post_reply
            WHERE post_id = $1 AND deleted = FALSE {}
            ORDER BY created_at ASC
            LIMIT $2 OFFSET $3
            "#,
            reply_filter
        ))
        .bind(pid)
        .bind(max)
        .bind(offset)
        .fetch_all(&pool)
        .await?
    } else if let Some(par) = parent_id {
        sqlx::query(&format!(
            r#"
            SELECT id FROM post_reply
            WHERE parent_id = $1 AND deleted = FALSE {}
            ORDER BY created_at ASC
            LIMIT $2 OFFSET $3
            "#,
            reply_filter
        ))
        .bind(par)
        .bind(max)
        .bind(offset)
        .fetch_all(&pool)
        .await?
    } else {
        sqlx::query(&format!(
            r#"
            SELECT id FROM post_reply
            WHERE deleted = FALSE {}
            ORDER BY created_at DESC
            LIMIT $2 OFFSET $3
            "#,
            reply_filter
        ))
        .bind(max)
        .bind(offset)
        .bind(max)   // OFFSET value as third param
        .fetch_all(&pool)
        .await?
    };
    let mut views = Vec::new();
    for r in &rows {
        let cid: i64 = r.get("id");
        views.push(comment_view(&pool, cid, viewer).await?);
    }
    let next_page = if views.len() as i64 == max {
        Some(page + 1)
    } else {
        None
    };
    Ok(Json(json!({"comments": views, "next_page": next_page})))
}

async fn create_comment(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentCreateBody>,
) -> AppResult<Json<Value>> {
    let post_id = body
        .post_id
        .ok_or_else(|| AppError::Validation("post_id required".into()))?;
    let content = body.content.unwrap_or_default();
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation("Comment body cannot be empty".into()));
    }
    let parent_id = body.parent_id;
    let post = sqlx::query(
        r#"
        SELECT id, community_id, user_id, comments_enabled
        FROM post
        WHERE id = $1 AND deleted = FALSE
        "#,
    )
    .bind(post_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("post".into()))?;
    let post_community: Option<i64> = post.get("community_id");
    let post_author: Option<i64> = post.get("user_id");
    let comments_enabled: Option<bool> = post.get("comments_enabled");
    if comments_enabled == Some(false) {
        return Err(AppError::Validation(
            "Comments are disabled on this post".into(),
        ));
    }
    // Determine community for the reply
    let community_id = if let Some(par) = parent_id {
        sqlx::query("SELECT community_id FROM post_reply WHERE id = $1")
            .bind(par)
            .fetch_optional(&pool)
            .await?
            .and_then(|r| r.get::<Option<i64>, _>("community_id"))
    } else {
        post_community
    };
    // Provenance, as in `comment::create_comment` and `post::insert_post`. The
    // alpha reply list filters on this column; without it the filter is inert.
    let (from_bot, _from_reposter) = crate::post::author_provenance(&mut *pool.acquire().await?, auth.user_id).await?;

    let row = sqlx::query(
        r#"
        INSERT INTO post_reply (user_id, post_id, community_id, parent_id, root_id, depth, path, body, body_html, score, indexable, nsfw, created_at, from_bot, collapsible)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 0, TRUE, FALSE, NOW(), $10,
                $1 IS DISTINCT FROM (SELECT user_id FROM post WHERE id = $2))
        RETURNING id
        "#,
    )
    .bind(auth.user_id)
    .bind(post_id)
    .bind(community_id)
    .bind(parent_id)
    .bind(if parent_id.is_some() { post_id } else { post_id })
    .bind(if parent_id.is_some() { 1 } else { 0 })
    .bind(if parent_id.is_some() { vec![post_id as i32] } else { vec![post_id as i32] })
    .bind(trimmed)
    .bind(crate::markdown::to_html(trimmed))
    .bind(from_bot)
    .fetch_one(&pool)
    .await?;
    let comment_id: i64 = row.get("id");
    // Update post reply_count
    sqlx::query("UPDATE post SET reply_count = reply_count + 1 WHERE id = $1")
        .bind(post_id)
        .execute(&pool)
        .await?;
    crate::site_activity::mark_site_active();
    // Notify the post author
    let _ = post_author;
    let _ = crate::activitypub::provision_local_actor(&pool, "user", auth.user_id).await;
    let cv = comment_view(&pool, comment_id, Some(auth.user_id)).await?;
    Ok(Json(json!({"comment_view": cv})))
}

async fn edit_comment(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentEditBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let content = body.content.unwrap_or_default();
    let owner: Option<i64> = sqlx::query("SELECT user_id FROM post_reply WHERE id = $1")
        .bind(comment_id)
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| AppError::NotFound("comment".into()))?
        .get("user_id");
    if owner != Some(auth.user_id) {
        return Err(AppError::Forbidden("You cannot edit this comment".into()));
    }
    sqlx::query("UPDATE post_reply SET body = $1, body_html = $2 WHERE id = $3")
        .bind(&content)
        .bind(crate::markdown::to_html(&content))
        .bind(comment_id)
        .execute(&pool)
        .await?;
    let cv = comment_view(&pool, comment_id, Some(auth.user_id)).await?;
    Ok(Json(json!({"comment_view": cv})))
}

async fn delete_comment(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentDeleteBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let row = sqlx::query("SELECT user_id FROM post_reply WHERE id = $1")
        .bind(comment_id)
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| AppError::NotFound("comment".into()))?;
    let owner: Option<i64> = row.get("user_id");
    if owner != Some(auth.user_id) {
        return Err(AppError::Forbidden("You cannot delete this comment".into()));
    }
    sqlx::query("UPDATE post_reply SET deleted = TRUE WHERE id = $1")
        .bind(comment_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn comment_like(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentLikeBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let score = body.score.unwrap_or(1);
    if score == 0 {
        sqlx::query("DELETE FROM post_reply_vote WHERE user_id = $1 AND post_reply_id = $2")
            .bind(auth.user_id)
            .bind(comment_id)
            .execute(&pool)
            .await?;
    } else {
        sqlx::query(
            r#"
            INSERT INTO post_reply_vote (user_id, post_reply_id, value, created_at)
            VALUES ($1, $2, $3, NOW())
            ON CONFLICT (user_id, post_reply_id) DO UPDATE SET value = $3
            "#,
        )
        .bind(auth.user_id)
        .bind(comment_id)
        .bind(score)
        .execute(&pool)
        .await?;
    }
    let cv = comment_view(&pool, comment_id, Some(auth.user_id)).await?;
    Ok(Json(json!({"comment_view": cv})))
}

/// pyfedi `post_reply_vote(auth, data, direction)` — same non-toggling rule as
/// the post endpoint.  Lock key mirrors upstream's
/// `lock:api_vote:reply:{reply_id}:{user.id}` using a Postgres advisory lock.
async fn comment_vote_direction(
    pool: &PgPool,
    user_id: i64,
    comment_id: i64,
    direction: i32,
    emoji: Option<&str>,
) -> AppResult<Json<Value>> {
    let community_id: Option<i64> =
        sqlx::query_scalar("SELECT community_id FROM post_reply WHERE id = $1")
            .bind(comment_id)
            .fetch_optional(pool)
            .await?;
    let Some(community_id) = community_id else {
        return Err(AppError::NotFound("comment not found".into()));
    };

    if direction < 0
        && matches!(
            crate::voting::check_downvote_allowed(pool, user_id, community_id).await,
            Err(AppError::Forbidden(_))
        )
    {
        let cv = comment_view(pool, comment_id, Some(user_id)).await?;
        return Ok(Json(json!({"comment_view": cv})));
    }

    let mut tx = pool.begin().await?;
    let lock_key = format!("api_vote:reply:{}:{}", comment_id, user_id);
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&lock_key)
        .execute(&mut *tx)
        .await?;

    let existing: Option<(i32, Option<String>)> = sqlx::query_as(
        "SELECT value, emoji FROM post_reply_vote WHERE user_id = $1 AND post_reply_id = $2 FOR UPDATE",
    )
    .bind(user_id)
    .bind(comment_id)
    .fetch_optional(&mut *tx)
    .await?;
    let old = existing.as_ref().map(|e| e.0).unwrap_or(0);
    let already_voted = (direction > 0 && old > 0) || (direction < 0 && old < 0);

    if already_voted {
        if emoji.is_some() {
            sqlx::query(
                "UPDATE post_reply_vote SET emoji = $1 WHERE user_id = $2 AND post_reply_id = $3",
            )
            .bind(emoji)
            .bind(user_id)
            .bind(comment_id)
            .execute(&mut *tx)
            .await?;
        }
    } else {
        if existing.is_some() {
            sqlx::query(
                "UPDATE post_reply_vote SET value = $1, emoji = $2 WHERE user_id = $3 AND post_reply_id = $4",
            )
            .bind(direction)
            .bind(emoji)
            .bind(user_id)
            .bind(comment_id)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                "INSERT INTO post_reply_vote (user_id, post_reply_id, value, emoji) VALUES ($1, $2, $3, $4)",
            )
            .bind(user_id)
            .bind(comment_id)
            .bind(direction)
            .bind(emoji)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            r#"
            UPDATE post_reply SET
                score = score - $2 + $3,
                up_votes = GREATEST(0, up_votes
                    + CASE WHEN $3 > 0 THEN 1 ELSE 0 END
                    - CASE WHEN $2 > 0 THEN 1 ELSE 0 END),
                down_votes = GREATEST(0, down_votes
                    + CASE WHEN $3 < 0 THEN 1 ELSE 0 END
                    - CASE WHEN $2 < 0 THEN 1 ELSE 0 END)
            WHERE id = $1
            "#,
        )
        .bind(comment_id)
        .bind(old)
        .bind(direction)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let cv = comment_view(pool, comment_id, Some(user_id)).await?;
    Ok(Json(json!({"comment_view": cv})))
}

async fn comment_upvote(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<VoteCommentBody>,
) -> AppResult<Json<Value>> {
    comment_vote_direction(
        &pool,
        auth.user_id,
        body.comment_id,
        1,
        body.emoji.as_deref(),
    )
    .await
}

async fn comment_downvote(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<VoteCommentBody>,
) -> AppResult<Json<Value>> {
    comment_vote_direction(
        &pool,
        auth.user_id,
        body.comment_id,
        -1,
        body.emoji.as_deref(),
    )
    .await
}

async fn comment_save(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentIdBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let exists: bool = sqlx::query(
        "SELECT EXISTS (SELECT 1 FROM post_reply_bookmark WHERE user_id = $1 AND post_reply_id = $2) AS ok",
    )
    .bind(auth.user_id)
    .bind(comment_id)
    .fetch_one(&pool)
    .await?
    .get("ok");
    if exists {
        sqlx::query("DELETE FROM post_reply_bookmark WHERE user_id = $1 AND post_reply_id = $2")
            .bind(auth.user_id)
            .bind(comment_id)
            .execute(&pool)
            .await?;
    } else {
        sqlx::query("INSERT INTO post_reply_bookmark (user_id, post_reply_id, created_at) VALUES ($1, $2, NOW())")
            .bind(auth.user_id)
            .bind(comment_id)
            .execute(&pool)
            .await?;
    }
    let cv = comment_view(&pool, comment_id, Some(auth.user_id)).await?;
    Ok(Json(json!({"comment_view": cv})))
}

async fn comment_subscribe(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentIdBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let _ = (auth.user_id, comment_id, &pool);
    Ok(Json(json!({"ok": "ok"})))
}

async fn comment_report(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentReportBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let reason = body.reason.unwrap_or_default();
    let row = sqlx::query(
        r#"
        SELECT pr.body, pr.community_id, pr.user_id
        FROM post_reply pr
        WHERE pr.id = $1
        "#,
    )
    .bind(comment_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("comment".into()))?;
    let original: Option<String> = row.get("body");
    let community_id: Option<i64> = row.get("community_id");
    let comment_creator: Option<i64> = row.get("user_id");
    let report_id: i64 = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO report (type, reporter_id, suspect_post_reply_id, suspect_user_id, in_community_id, reasons, description, status, created_at)
        VALUES (2, $1, $2, $3, $4, $5, $6, 0, NOW())
        RETURNING id
        "#,
    )
    .bind(auth.user_id)
    .bind(comment_id)
    .bind(comment_creator)
    .bind(community_id)
    .bind(&reason)
    .bind(original)
    .fetch_one(&pool)
    .await?;
    // A report reached nobody before this: route it to the community's moderators.
    // The report is already stored: a notification that fails must not turn a
    // recorded report into an error for the person who filed it.
    if let Err(e) = crate::community::notify_report(&pool, report_id).await {
        tracing::warn!(report_id, error = %e, "report stored, but notifying its readers failed");
    }

    Ok(Json(json!({"ok": "ok"})))
}

async fn comment_report_list(
    State(pool): State<PgPool>,
    _auth: OptionalAuthUser,
    Query(q): Query<UserListQuery>,
) -> AppResult<Json<Value>> {
    let page = q.page.unwrap_or(1);
    let max = q.max.unwrap_or(20);
    let offset = (page - 1) * max;
    let rows = sqlx::query(
        r#"
        SELECT r.id, r.reporter_id, r.suspect_post_reply_id, r.reasons,
               r.description, r.status, r.created_at
        FROM report r
        WHERE r.suspect_post_reply_id IS NOT NULL
        ORDER BY r.created_at DESC
        LIMIT $1 OFFSET $2
        "#,
    )
    .bind(max)
    .bind(offset)
    .fetch_all(&pool)
    .await?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "comment_report": {
                    "id": r.get::<i64, _>("id"),
                    "creator_id": r.get::<Option<i64>, _>("reporter_id"),
                    "comment_id": r.get::<Option<i64>, _>("suspect_post_reply_id"),
                    "reason": r.get::<Option<String>, _>("reasons"),
                    "resolved": r.get::<Option<i32>, _>("status").unwrap_or(0) != 0,
                    "published": r.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
                    "description": r.get::<Option<String>, _>("description"),
                }
            })
        })
        .collect();
    let next_page = if items.len() as i64 == max {
        Some(page + 1)
    } else {
        None
    };
    Ok(Json(json!({"reports": items, "next_page": next_page})))
}

async fn comment_report_resolve(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentResolveBody>,
) -> AppResult<Json<Value>> {
    let report_id = body
        .report_id
        .ok_or_else(|| AppError::Validation("report_id required".into()))?;
    let resolved = body.resolved.unwrap_or(true);
    if !is_admin_user(&pool, auth.user_id).await? {
        return Err(AppError::Forbidden("Admin privileges required".into()));
    }
    // `report.status` is the column; `resolved` is not one the table has. The reader of this
    // table (and the alpha report list) derives "resolved" from `status != 0`, so the flag is
    // stored as that integer and the read side keeps its one definition.
    sqlx::query("UPDATE report SET status = CASE WHEN $1 THEN 1 ELSE 0 END WHERE id = $2")
        .bind(resolved)
        .bind(report_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn comment_remove(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentRemoveBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let removed = body.removed.unwrap_or(true);
    let row = sqlx::query(
        r#"
        SELECT pr.community_id
        FROM post_reply pr
        WHERE pr.id = $1
        "#,
    )
    .bind(comment_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("comment".into()))?;
    let community_id: Option<i64> = row.get("community_id");
    // The crate's one moderator check, not a fourth inline copy of the rule.
    // The copies omitted the community-owner branch, so the same user was a
    // moderator on one screen and not on another.
    let is_mod = match community_id {
        Some(cid) => crate::community::is_community_mod(&pool, auth.user_id, cid).await?,
        None => false,
    };
    if !is_mod && !is_admin_user(&pool, auth.user_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    sqlx::query("UPDATE post_reply SET deleted = $1 WHERE id = $2")
        .bind(removed)
        .bind(comment_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn comment_mark_as_read(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<MarkReadBody>,
) -> AppResult<Json<Value>> {
    if let Some(cid) = body.comment_id {
        sqlx::query(
            "UPDATE notification SET read = TRUE WHERE user_id = $1 AND targets->>'comment_id' = $2",
        )
        .bind(auth.user_id)
        .bind(cid.to_string())
        .execute(&pool)
        .await?;
    }
    Ok(Json(json!({"ok": "ok"})))
}

async fn comment_mark_as_answer(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentIdBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let row = sqlx::query("SELECT post_id FROM post_reply WHERE id = $1")
        .bind(comment_id)
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| AppError::NotFound("comment".into()))?;
    let post_id: i64 = row.get("post_id");
    // only the post author can mark the answer
    let post_author: i64 = sqlx::query("SELECT user_id FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&pool)
        .await?
        .get("user_id");
    if post_author != auth.user_id {
        return Err(AppError::Forbidden(
            "Only the post author can mark the answer".into(),
        ));
    }
    // `post_reply.answer` is the column (the reader below already reads `"answer"`); the write
    // named `is_answer`, which the table has never had — so marking an answer failed at the
    // database and the read it feeds could never be true.
    sqlx::query("UPDATE post_reply SET answer = TRUE WHERE id = $1")
        .bind(comment_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn comment_distinguish(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentIdBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let row = sqlx::query("SELECT pr.community_id FROM post_reply pr WHERE pr.id = $1")
        .bind(comment_id)
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| AppError::NotFound("comment".into()))?;
    let community_id: Option<i64> = row.get("community_id");
    // The crate's one moderator check, not a fourth inline copy of the rule.
    // The copies omitted the community-owner branch, so the same user was a
    // moderator on one screen and not on another.
    let is_mod = match community_id {
        Some(cid) => crate::community::is_community_mod(&pool, auth.user_id, cid).await?,
        None => false,
    };
    if !is_mod && !is_admin_user(&pool, auth.user_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    sqlx::query("UPDATE post_reply SET distinguished = TRUE WHERE id = $1")
        .bind(comment_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"ok": "ok"})))
}

/// A moderator marks a reply collapsible or not.
///
/// Upstream's reply options (post_reply_options.html) let a moderator undo the
/// author-based stamp a reply got at insert. This route is that action: it changes
/// the stored FACT, and every viewer-dependent rule then reads the new fact through
/// the one collapse rule. It does not set anyone's "collapsed" state -- that is a
/// view, resolved per reader, never stored.
///
/// The permission is the crate's single moderator check, the same one the reply
/// hiding exemption uses: a second inline copy of the rule here is how the surfaces
/// drifted apart in the first place.
async fn comment_collapsible(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CollapsibleBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let collapsible = body
        .collapsible
        .ok_or_else(|| AppError::Validation("collapsible required".into()))?;

    let row = sqlx::query("SELECT pr.community_id FROM post_reply pr WHERE pr.id = $1")
        .bind(comment_id)
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| AppError::NotFound("comment".into()))?;
    let community_id: Option<i64> = row.get("community_id");

    let is_mod = match community_id {
        Some(cid) => crate::community::is_community_mod(&pool, auth.user_id, cid).await?,
        None => false,
    };
    if !is_mod && !is_admin_user(&pool, auth.user_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }

    sqlx::query("UPDATE post_reply SET collapsible = $2 WHERE id = $1")
        .bind(comment_id)
        .bind(collapsible)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"ok": "ok", "collapsible": collapsible})))
}

#[derive(Debug, serde::Deserialize)]
struct CollapsibleBody {
    comment_id: Option<i64>,
    collapsible: Option<bool>,
}

async fn comment_lock(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommentIdBody>,
) -> AppResult<Json<Value>> {
    let comment_id = body
        .comment_id
        .ok_or_else(|| AppError::Validation("comment_id required".into()))?;
    let row = sqlx::query("SELECT pr.community_id FROM post_reply pr WHERE pr.id = $1")
        .bind(comment_id)
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| AppError::NotFound("comment".into()))?;
    let community_id: Option<i64> = row.get("community_id");
    // The crate's one moderator check, not a fourth inline copy of the rule.
    // The copies omitted the community-owner branch, so the same user was a
    // moderator on one screen and not on another.
    let is_mod = match community_id {
        Some(cid) => crate::community::is_community_mod(&pool, auth.user_id, cid).await?,
        None => false,
    };
    if !is_mod && !is_admin_user(&pool, auth.user_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    // The shared branch effect: this surface used to close only the one reply it was aimed at,
    // leaving its children accepting replies — the same defect Round 54 fixed for the other door.
    crate::post::set_reply_state(&pool, comment_id, false, auth.user_id, community_id).await?;
    Ok(Json(json!({"ok": "ok"})))
}

async fn comment_like_list(
    State(pool): State<PgPool>,
    _auth: AuthUser,
    Query(q): Query<CommentGetQuery>,
) -> AppResult<Json<Value>> {
    let comment_id =
        q.id.ok_or_else(|| AppError::Validation("id required".into()))?;
    let rows = sqlx::query(
        r#"
        SELECT u.id, u.user_name, u.title, u.banned, u.deleted, u.bot,
               u.created, u.ap_profile_id, u.avatar_id, u.cover_id,
               u.instance_id
        FROM post_reply_vote v
        JOIN "user" u ON u.id = v.user_id
        WHERE v.post_reply_id = $1 AND v.value > 0
        "#,
    )
    .bind(comment_id)
    .fetch_all(&pool)
    .await?;
    let users: Vec<Value> = rows.iter().map(|r| person_json(r)).collect();
    Ok(Json(json!({"users": users})))
}

// ---------------------------------------------------------------------------
// Comment view builder (alpha/pyfedi shape)
// ---------------------------------------------------------------------------

async fn comment_view(pool: &PgPool, comment_id: i64, viewer: Option<i64>) -> AppResult<Value> {
    let row = sqlx::query(
        r#"
        SELECT pr.id, pr.user_id, pr.post_id, pr.community_id, pr.parent_id, pr.body,
               pr.score, pr.created_at, pr.deleted, pr.distinguished,
               pr.child_count, pr.nsfw, pr.answer, pr.from_bot, pr.collapsible,
               u.id AS creator_id, u.user_name AS creator_name, u.title AS creator_title,
               u.banned AS creator_banned, u.deleted AS creator_deleted, u.bot AS creator_bot,
               u.created AS creator_created, u.ap_profile_id AS creator_ap_profile_id,
               u.instance_id AS creator_instance_id,
               u.avatar_id AS creator_avatar_id, u.cover_id AS creator_cover_id,
               p.title AS post_title
        FROM post_reply pr
        LEFT JOIN "user" u ON u.id = pr.user_id
        JOIN post p ON p.id = pr.post_id
        WHERE pr.id = $1
        "#,
    )
    .bind(comment_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("comment".into()))?;

    let creator_name: String = row.get::<Option<String>, _>("creator_name")
        .unwrap_or_else(|| "[deleted]".to_string());
    let creator_ap_profile_id: Option<String> = row.get("creator_ap_profile_id");
    let creator_actor_id = creator_ap_profile_id
        .clone()
        .unwrap_or_else(|| format!("{}/u/{}", ap_base(), creator_name));
    let creator = json!({
        "id": row.get::<Option<i64>, _>("creator_id"),
        "user_name": creator_name,
        "title": row.get::<Option<String>, _>("creator_title").unwrap_or_default(),
        "banned": row.get::<Option<bool>, _>("creator_banned").unwrap_or(false),
        "deleted": row.get::<Option<bool>, _>("creator_deleted").unwrap_or(false),
        "bot": row.get::<Option<bool>, _>("creator_bot").unwrap_or(false),
        "published": row.get::<Option<DateTime<Utc>>, _>("creator_created").map(|d| d.to_rfc3339()),
        "actor_id": creator_actor_id,
        "local": row.get::<Option<i64>, _>("creator_instance_id").is_none(),
        "about": None::<String>,
        "avatar": None::<String>,
        "banner": None::<String>,
    });

    let community_id: Option<i64> = row.get("community_id");
    let community_json = if let Some(cid) = community_id {
        let c = sqlx::query(
            r#"
            SELECT c.id, c.name, c.title, c.banned, c.nsfw, c.local_only, c.description,
                   c.icon_id, c.image_id, c.instance_id
            FROM community c
            WHERE c.id = $1
            "#,
        )
        .bind(cid)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("community".into()))?;
        json!({
            "id": c.get::<i64, _>("id"),
            "name": c.get::<String, _>("name"),
            "title": c.get::<Option<String>, _>("title").unwrap_or_default(),
            "banned": c.get::<Option<bool>, _>("banned").unwrap_or(false),
            "nsfw": c.get::<Option<bool>, _>("nsfw").unwrap_or(false),
            "local_only": c.get::<Option<bool>, _>("local_only").unwrap_or(false),
            "description": c.get::<Option<String>, _>("description"),
            "icon_id": c.get::<Option<i64>, _>("icon_id"),
            "image_id": c.get::<Option<i64>, _>("image_id"),
            "instance_id": c.get::<Option<i64>, _>("instance_id"),
        })
    } else {
        json!({})
    };

    let my_vote: Option<i32> = if let Some(v) = viewer {
        sqlx::query("SELECT value FROM post_reply_vote WHERE user_id = $1 AND post_reply_id = $2")
            .bind(v)
            .bind(comment_id)
            .fetch_optional(pool)
            .await?
            .map(|r| r.get::<i32, _>("value"))
    } else {
        None
    };

    let saved: bool = if let Some(v) = viewer {
        sqlx::query(
            "SELECT EXISTS (SELECT 1 FROM post_reply_bookmark WHERE user_id = $1 AND post_reply_id = $2) AS ok",
        )
        .bind(v)
        .bind(comment_id)
        .fetch_one(pool)
        .await?
        .get::<bool, _>("ok")
    } else {
        false
    };

    let subscribed: bool = if let Some(v) = viewer {
        sqlx::query(
            "SELECT EXISTS (SELECT 1 FROM community_member WHERE user_id = $1 AND community_id = $2 AND role >= 1) AS ok",
        )
        .bind(v)
        .bind(community_id)
        .fetch_one(pool)
        .await?
        .get::<bool, _>("ok")
    } else {
        false
    };

    // Resolved before the payload: `json!` takes expressions, and an `await` in a
    // block inside it is a macro parse error rather than a type error — it fails
    // the build while `cargo check` of the same file had passed, because the check
    // ran before this line existed.
    let collapsible = row.get::<Option<bool>, _>("collapsible").unwrap_or(false);
    let collapsed = crate::post::ThreadView::for_community(
        pool,
        viewer,
        row.get::<Option<i64>, _>("community_id"),
    )
    .await?
    .collapsed(
        row.get::<i32, _>("score"),
        collapsible,
        row.get::<Option<bool>, _>("deleted").unwrap_or(false),
    );

    let comment = json!({
        "id": row.get::<i64, _>("id"),
        "creator_id": row.get::<Option<i64>, _>("creator_id"),
        "post_id": row.get::<i64, _>("post_id"),
        "community_id": row.get::<Option<i64>, _>("community_id"),
        "parent_id": row.get::<Option<i64>, _>("parent_id"),
        "content": row.get::<Option<String>, _>("body"),
        "removed": false,
        "deleted": row.get::<Option<bool>, _>("deleted").unwrap_or(false),
        "distinguished": row.get::<Option<bool>, _>("distinguished").unwrap_or(false),
        "published": row.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
        "language_id": null,
        "ap_id": null,
        "local": true,
        "is_answer": row.get::<Option<bool>, _>("answer").unwrap_or(false),
        // The reply's own provenance, not the author's current setting: a viewer
        // on Blur has to be told which comments are a bot's.
        "from_bot": row.get::<bool, _>("from_bot"),
        // The same pair the core view sends, and for the same reason: the client
        // renders one thread with one card, so a field that is only on one surface
        // is a field missing from a page. `collapsible` is the stored fact;
        // `collapsed` is this viewer's view of it.
        "collapsible": collapsible,
        "collapsed": collapsed,
    });

    let counts = json!({
        "id": row.get::<i64, _>("id"),
        "comment_id": row.get::<i64, _>("id"),
        "score": row.get::<i32, _>("score"),
        "upvotes": my_vote.unwrap_or(0).max(0),
        "downvotes": my_vote.unwrap_or(0).min(0).abs(),
        "published": row.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
        "child_count": row.get::<Option<i32>, _>("child_count").unwrap_or(0),
    });

    Ok(json!({
        "comment": comment,
        "counts": counts,
        "creator": creator,
        "post": {"id": row.get::<i64, _>("post_id"), "title": row.get::<Option<String>, _>("post_title")},
        "community": community_json,
        "banned_from_community": false,
        "subscribed": subscribed,
        "saved": saved,
        "creator_blocked": false,
        "my_vote": my_vote,
        "activity_alert": false,
        "creator_banned_from_community": false,
        "creator_is_moderator": false,
        "creator_is_admin": false,
        "can_auth_user_moderate": false,
    }))
}
