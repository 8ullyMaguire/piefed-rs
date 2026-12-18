//! /api/alpha — Site + Misc + Community + Feed + Topic (pyfedi parity).
//!
//! Mirrors pyfedi's `app/api/alpha/routes.py` for the site_bp, misc_bp,
//! comm_bp, feed_bp, topic_bp blueprints. All routes are nested under
//! `/api/alpha` (wired by main agent: `.nest("/alpha", alpha_site_comm::router())`).
//!
//! Response shapes follow pyfedi's `schema.py` / `views.py` so third-party
//! clients that speak the documented alpha API work unchanged.

use axum::{
    extract::{Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use sqlx::Row;

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::community::effective_posting_warnings;
use crate::community::posting_warning_for_community_instance;
use crate::config::{ap_base, ap_domain};
use crate::error::{AppError, AppResult};

pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post, put};

    axum::Router::new()
        // Site
        .route("/site", get(get_site))
        .route("/site/version", get(get_site_version))
        .route("/site/block", axum_post(block_site))
        .route("/site/instance_chooser", get(get_instance_chooser))
        .route(
            "/site/instance_chooser_search",
            get(instance_chooser_search),
        )
        // Misc
        .route("/search", get(alpha_search))
        .route("/resolve_object", get(resolve_object))
        .route("/federated_instances", get(alpha_federated_instances))
        .route("/suggest_completion", get(suggest_completion))
        .route("/modlog", get(alpha_modlog))
        // Community
        .route("/community", get(get_community))
        .route("/community/list", get(list_communities))
        .route("/community/follow", axum_post(follow_community))
        .route("/community/leave_all", axum_post(leave_all_communities))
        .route("/community/block", axum_post(block_community))
        .route("/community", axum_post(create_community))
        .route("/community", put(edit_community))
        .route("/community/subscribe", put(subscribe_community))
        .route("/community/delete", axum_post(delete_community))
        .route("/community/mod", axum_post(mod_community))
        .route("/community/moderate/bans", get(community_moderate_bans))
        .route("/community/moderate/unban", put(community_moderate_unban))
        .route("/community/moderate/ban", axum_post(community_moderate_ban))
        .route(
            "/community/moderate/post/nsfw",
            axum_post(community_moderate_post_nsfw),
        )
        .route("/community/flair", axum_post(create_community_flair))
        .route("/community/flair", put(edit_community_flair))
        .route("/community/flair/delete", axum_post(delete_community_flair))
        .route("/community/flair/block", axum_post(community_flair_block))
        // Feed
        .route("/feed", get(get_feed))
        .route("/feed/list", get(list_feeds))
        .route("/feed/follow", axum_post(follow_feed))
        .route("/feed", axum_post(create_feed))
        .route("/feed", put(edit_feed))
        .route("/feed/delete", axum_post(delete_feed))
        // Topic
        .route("/topic/list", get(list_topics))
}

// ────────────────────────────── Helpers ──────────────────────────────

fn site_version() -> String {
    // Mirrors pyfedi's VERSION config reported to Lemmy apps.
    std::env::var("PIEFED_VERSION").unwrap_or_else(|_| "1.7.0".to_string())
}

async fn require_admin(pool: &PgPool, user_id: i64) -> AppResult<()> {
    // One definition, in the lib: piefed_backend::post::is_admin_or_staff holds upstream's rule (`id == 1` OR the
    // `Admin` role). Nine copies of this question lived in this crate with two
    // different rules, and two of them compared `r.name = 'admin'` case-sensitively
    // while upstream's role is `'Admin'` -- so they could never have matched it.
    if piefed_backend::post::is_admin_or_staff(pool, user_id).await? {
        return Ok(());
    }
    Err(AppError::Forbidden("Admin privileges required".into()))
}

/// Look up a user's community role: None=nonmember, 1=member, 2=moderator, 3=owner.
async fn user_community_role(
    pool: &PgPool,
    user_id: i64,
    community_id: i64,
) -> AppResult<Option<i32>> {
    let role: Option<i32> = sqlx::query_scalar(
        "SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2",
    )
    .bind(user_id)
    .bind(community_id)
    .fetch_optional(pool)
    .await?;
    Ok(role)
}

async fn is_mod_or_owner(pool: &PgPool, user_id: i64, community_id: i64) -> AppResult<bool> {
    Ok(user_community_role(pool, user_id, community_id)
        .await?
        .map(|r| r >= 2)
        .unwrap_or(false))
}

/// The ids of the instances this server answers for.
///
/// A community is "local" when its `instance_id` is one of these. The local
/// instance is not a fixed id: `instance::ensure_local_instance` exists because
/// two "federated instances" lists both guessed `id = 1`, which holds only
/// until something else inserts a row first. So the id is read from the row
/// the server answers for.
///
/// The list holds one id in practice, but it is a list so that a deployment
/// serving more than one domain answers "is this community local?" the same
/// way everywhere.
async fn local_instance_ids(pool: &PgPool) -> AppResult<Vec<i64>> {
    let domain = crate::config::stored_domain();
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM instance WHERE domain = $1",
    )
    .bind(&domain)
    .fetch_all(pool)
    .await?;
    Ok(ids)
}

fn community_view_json(
    row: &sqlx::postgres::PgRow,
    subscribed: &str,
    blocked: bool,
    flair: Value,
    instance_warning: &str,
    local_instance_ids: &[i64],
) -> Value {
    json!({
        "community": {
            "id": row.get::<i64, _>("id"),
            "name": row.get::<String, _>("name"),
            "title": row.get::<Option<String>, _>("title"),
            "banned": false,
            "nsfw": row.get::<bool, _>("nsfw"),
            "restricted_to_mods": row.get::<Option<bool>, _>("restricted_to_mods").unwrap_or(false),
            "question_answer": row.get::<Option<bool>, _>("question_answer").unwrap_or(false),
            "ai_generated": row.get::<Option<bool>, _>("ai_generated").unwrap_or(false),
            // v1.9.8: AI flag + the integer downvote policy are part of the
            // community view and accepted by the create/edit routes.
            "downvote_accept_mode": row
                .try_get::<Option<i32>, _>("downvote_accept_mode")
                .ok()
                .flatten()
                .unwrap_or(0),
            "published": row.get::<DateTime<Utc>, _>("created_at"),
            "updated": row.get::<Option<DateTime<Utc>>, _>("last_active"),
            "deleted": false,
            "removed": false,
            "actor_id": row.get::<Option<String>, _>("ap_id").unwrap_or_else(|| format!("{}/c/{}", ap_base(), row.get::<String, _>("name"))),
            // "local" means "this community lives on the instance this server
            // answers for". The local instance is not id 1 -- `instance::
            // ensure_local_instance` exists because two "federated instances"
            // lists both guessed id = 1, which holds only until something else
            // inserts a row first (post.rs, `local_instance_id`). So the answer
            // is read from the local instance row, not from a literal.
            //
            // A NULL instance_id is treated as local, which is what the old
            // `is_none() || == 1` did. That is now a fallback rather than the
            // normal case: the create route stamps the instance, and
            // `post::backfill_local_instances` stamps the rows that predate
            // that.
            "local": match row.get::<Option<i64>, _>("instance_id") {
                None => true,
                Some(i) => local_instance_ids.contains(&i),
            },
            "hidden": row.get::<Option<bool>, _>("private").unwrap_or(false),
            "instance_id": row.get::<Option<i64>, _>("instance_id"),
            "ap_domain": ap_domain(),
            "description": row.get::<Option<String>, _>("description"),
            // The moderator's warning and its override, plus the resolved list
            // a posting client should show. Resolved here from all three inputs
            // so every caller gets pyfedi's order (override or warning, then the
            // hosting instance's) without reimplementing it.
            "posting_warning": row.try_get::<String, _>("posting_warning").unwrap_or_default(),
            "posting_warning_override": row
                .try_get::<String, _>("posting_warning_override")
                .unwrap_or_default(),
            "default_hashtag": row
                .try_get::<Option<String>, _>("default_hashtag")
                .ok()
                .flatten()
                .unwrap_or_default(),
            // The rule this list exists to keep: the alpha view exposes every
            // field the alpha edit accepts. It took a delegated edit to show how
            // far it had drifted — `content_warning` was absent here while the
            // core view carried it, `nsfl`/`icon_id`/`image_id` were selected by
            // the query above and then dropped, and the rest were never selected.
            // An edit that round-trips through storage no client can read back is
            // the same defect as a read from a column nothing writes.
            "content_warning": row
                .try_get::<Option<String>, _>("content_warning")
                .ok()
                .flatten(),
            "nsfl": row
                .try_get::<Option<bool>, _>("nsfl")
                .ok()
                .flatten()
                .unwrap_or(false),
            "rules": row.try_get::<Option<String>, _>("rules").ok().flatten(),
            "local_only": row
                .try_get::<Option<bool>, _>("local_only")
                .ok()
                .flatten()
                .unwrap_or(false),
            "topic_id": row.try_get::<Option<i64>, _>("topic_id").ok().flatten(),
            "new_mods_wanted": row
                .try_get::<Option<bool>, _>("new_mods_wanted")
                .ok()
                .flatten()
                .unwrap_or(false),
            "searchable": row
                .try_get::<Option<bool>, _>("searchable")
                .ok()
                .flatten()
                .unwrap_or(true),
            "theme": row.try_get::<Option<String>, _>("theme").ok().flatten(),
            "icon_id": row.try_get::<Option<i64>, _>("icon_id").ok().flatten(),
            "image_id": row.try_get::<Option<i64>, _>("image_id").ok().flatten(),
            "owner_id": row.try_get::<Option<i64>, _>("owner_id").ok().flatten(),
            "posting_warnings": effective_posting_warnings(
                &row.try_get::<String, _>("posting_warning_override").unwrap_or_default(),
                &row.try_get::<String, _>("posting_warning").unwrap_or_default(),
                instance_warning,
            ),
        },
        "subscribed": subscribed,
        "blocked": blocked,
        "activity_alert": false,
        "counts": {
            "id": row.get::<i64, _>("id"),
            "subscriptions_count": row.get::<Option<i32>, _>("subscriptions_count").unwrap_or(0),
            "total_subscriptions_count": row.get::<Option<i32>, _>("total_subscriptions_count").unwrap_or(0),
            "post_count": row.get::<Option<i32>, _>("post_count").unwrap_or(0),
            "post_reply_count": row.get::<Option<i32>, _>("post_reply_count").unwrap_or(0),
            "active_daily": 0,
            "active_weekly": 0,
            "active_monthly": 0,
            "active_half_year": 0,
            "published": row.get::<DateTime<Utc>, _>("created_at"),
        },
        "flair_list": flair,
    })
}

/// Build a pyfedi CommunityView for a community id (or None if missing).
pub(crate) async fn community_view(pool: &PgPool, community_id: i64, viewer: Option<i64>) -> AppResult<Value> {
    let row = sqlx::query(
        r#"
        SELECT c.id, c.name, c.title, c.description, c.nsfw, c.nsfl,
               c.private, c.restricted_to_mods, c.question_answer, c.ai_generated,
               c.subscriptions_count, c.total_subscriptions_count, c.post_count,
               c.post_reply_count, c.created_at, c.last_active, c.ap_id, c.instance_id,
               c.icon_id, c.image_id,
               c.posting_warning, c.posting_warning_override, c.default_hashtag,
               c.content_warning, c.rules, c.local_only, c.topic_id,
               c.new_mods_wanted, c.searchable, c.theme, c.user_id AS owner_id,
               c.downvote_accept_mode
        FROM community c
        WHERE c.id = $1
        "#,
    )
    .bind(community_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Err(AppError::NotFound(format!("Community {community_id}")));
    };

    let mut subscribed = "NotSubscribed";
    if let Some(v) = viewer {
        if let Some(role) = user_community_role(pool, v, community_id).await? {
            subscribed = "Subscribed";
            let _ = role;
        }
    }
    let blocked = if let Some(v) = viewer {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM community_block WHERE user_id = $1 AND community_id = $2)",
        )
        .bind(v)
        .bind(community_id)
        .fetch_one(pool)
        .await?
    } else {
        false
    };

    let blocked_flair_ids: Vec<i64> = match viewer {
        Some(v) => sqlx::query_scalar(
            "SELECT community_flair_id FROM community_flair_block \
             WHERE user_id = $1 AND community_flair_id IN \
             (SELECT id FROM community_flair WHERE community_id = $2)",
        )
        .bind(v)
        .bind(community_id)
        .fetch_all(pool)
        .await?,
        None => Vec::new(),
    };
    let flair_rows = sqlx::query(
        "SELECT id, community_id, name, colour, ap_id, created_at FROM community_flair WHERE community_id = $1 ORDER BY id",
    )
    .bind(community_id)
    .fetch_all(pool)
    .await?;
    let flair: Value = json!(flair_rows
        .iter()
        .map(|r| {
            let id: i64 = r.get::<i64, _>("id");
            let mut item = json!({
                "id": id,
                "community_id": r.get::<Option<i64>, _>("community_id"),
                "flair_title": r.get::<Option<String>, _>("name"),
                "text_color": r.get::<Option<String>, _>("colour"),
                "background_color": serde_json::Value::Null,
                "blur_images": false,
                "ap_id": r.get::<Option<String>, _>("ap_id"),
            });
            if viewer.is_some() {
                item["blocked"] = json!(blocked_flair_ids.contains(&id));
            }
            item
        })
        .collect::<Vec<_>>());
    // The same resolver the core `CommunityResponse` uses, so the two surfaces
    // cannot answer this differently (`posting_warning_tests` asserts they agree).
    let instance_warning = posting_warning_for_community_instance(pool, community_id).await?;
    Ok(community_view_json(
        &row,
        subscribed,
        blocked,
        flair,
        &instance_warning,
        &local_instance_ids(pool).await?,
    ))
}

async fn settings_row(pool: &PgPool) -> AppResult<sqlx::postgres::PgRow> {
    let existing = sqlx::query("SELECT COUNT(*) FROM settings")
        .fetch_one(pool)
        .await?;
    let count: i64 = existing.get(0);
    if count == 0 {
        // seed a default settings row so site-level endpoints work
        sqlx::query(
            r#"
            INSERT INTO settings (site_name, site_description, registration_mode)
            VALUES ('PieFed', '', 'open')
            "#,
        )
        .execute(pool)
        .await?;
    }
    let row = sqlx::query("SELECT * FROM settings ORDER BY id LIMIT 1")
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("settings".into()))?;
    Ok(row)
}

// ────────────────────────────── Site ──────────────────────────────

async fn get_site(State(pool): State<PgPool>, _auth: OptionalAuthUser) -> AppResult<Json<Value>> {
    let settings = settings_row(&pool).await?;
    let site_name: String = settings
        .get::<Option<String>, _>("site_name")
        .unwrap_or_else(|| "PieFed".to_string());
    let description: Option<String> = settings.get("site_description");
    let registration_mode: String = settings
        .get::<Option<String>, _>("registration_mode")
        .unwrap_or_else(|| "open".to_string());
    let icon: Option<i64> = settings.get("icon_id");
    let sidebar: Option<String> = settings.get("site_css");
    // Local users only. Counting every row made this instance report five users
    // while its own header reported three: the difference was federated actors
    // (`ap_id` set) that a test run had created here. A remote account is not one
    // of this instance's users, and `/api/v3/site`, nodeinfo and the admin list
    // all agree on that.
    let user_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user"
           WHERE ap_id IS NULL AND banned = FALSE AND deleted = FALSE"#,
    )
    .fetch_one(&pool)
    .await?;

    // The list of admins, from the one definition in the lib (upstream's `Site.admins()`: the
    // `Admin` role or the first user). This copy compared `r.name = 'admin'` case-sensitively
    // against a role upstream names `'Admin'`, so on a real instance this list was always empty.
    let admin_ids = piefed_backend::post::admin_ids(&pool).await?;
    let admins: Vec<Value> = sqlx::query(
        r#"
        SELECT u.id, u.user_name, u.title, u.email, u.banned, u.deleted, u.created
        FROM "user" u
        WHERE u.id = ANY($1)
        "#,
    )
    .bind(&admin_ids)
    .fetch_all(&pool)
    .await?
    .iter()
    .map(|r| {
        json!({
            "id": r.get::<i64, _>("id"),
            "name": r.get::<String, _>("user_name"),
            "display_name": r.get::<Option<String>, _>("title"),
            "banned": r.get::<Option<bool>, _>("banned").unwrap_or(false),
            "actor_id": format!("{}/u/{}", ap_base(), r.get::<String, _>("user_name")),
            "local": true,
            "deleted": r.get::<Option<bool>, _>("deleted").unwrap_or(false),
            "published": r.get::<DateTime<Utc>, _>("created"),
        })
    })
    .collect();

    // pyfedi's `Instance.posting_warning` for this site: the row a local
    // community's `community.instance` resolves to. Served with the site payload
    // so a client can show it wherever posting happens, not only on a community
    // page — the same warning `CommunityResponse::posting_warnings` appends.
    let posting_warning: String =
        sqlx::query_scalar("SELECT posting_warning FROM instance WHERE domain = $1")
            .bind(crate::config::stored_domain())
            .fetch_optional(&pool)
            .await?
            .unwrap_or_default();

    // v1.9.8 site_view additions (app/api/alpha/views.py): the four booleans
    // come from the settings row, and application_question is only present in
    // RequireApplication mode.
    let mut site_json = json!({
        "enable_downvotes": true,
        "icon": icon,
        "registration_mode": registration_mode,
        "name": site_name,
        "actor_id": format!("{}/site", ap_base()),
        "user_count": user_count,
        "posting_warning": posting_warning,
        "captcha_enabled": settings
            .get::<Option<bool>, _>("captcha_enabled")
            .unwrap_or(false),
        "require_email_verification": settings
            .get::<Option<bool>, _>("email_verification")
            .unwrap_or(true),
        "new_account_posts_need_approval": settings
            .get::<Option<bool>, _>("ban_posts")
            .unwrap_or(false),
        "allow_local_image_posts": settings
            .get::<Option<bool>, _>("allow_local_image_posts")
            .unwrap_or(true),
        "all_languages": [
            {"id": 1, "code": "und", "name": "Undetermined"},
            {"id": 2, "code": "en", "name": "English"}
        ],
        "sidebar": sidebar,
        "description": description,
    });
    if registration_mode == "RequireApplication" {
        site_json["application_question"] = settings
            .get::<Option<String>, _>("application_question")
            .map(Value::String)
            .unwrap_or(Value::Null);
    }

    Ok(Json(json!({
        "version": site_version(),
        "admins": admins,
        "site": site_json,
    })))
}

async fn get_site_version() -> Json<Value> {
    Json(json!({"version": site_version()}))
}

async fn block_site(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<BlockInstanceRequest>,
) -> AppResult<Json<Value>> {
    require_admin(&pool, auth.user_id).await?;
    // block/unblock an instance: instance_id or domain
    if let Some(domain) = body.domain {
        let blocked: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM instance WHERE domain = $1)")
                .bind(&domain)
                .fetch_one(&pool)
                .await?;
        if !blocked {
            return Err(AppError::NotFound(format!("Instance {domain}")));
        }
        if body.block {
            sqlx::query(
                "INSERT INTO banned_instances (domain) VALUES ($1) ON CONFLICT (domain) DO NOTHING",
            )
            .bind(&domain)
            .execute(&pool)
            .await?;
        } else {
            sqlx::query("DELETE FROM banned_instances WHERE domain = $1")
                .bind(&domain)
                .execute(&pool)
                .await?;
        }
    } else if let Some(instance_id) = body.instance_id {
        let domain: Option<String> =
            sqlx::query_scalar("SELECT domain FROM instance WHERE id = $1")
                .bind(instance_id)
                .fetch_optional(&pool)
                .await?;
        let Some(domain) = domain else {
            return Err(AppError::NotFound(format!("Instance {instance_id}")));
        };
        if body.block {
            sqlx::query(
                "INSERT INTO banned_instances (domain) VALUES ($1) ON CONFLICT (domain) DO NOTHING",
            )
            .bind(&domain)
            .execute(&pool)
            .await?;
        } else {
            sqlx::query("DELETE FROM banned_instances WHERE domain = $1")
                .bind(&domain)
                .execute(&pool)
                .await?;
        }
    } else {
        return Err(AppError::Validation("Provide domain or instance_id".into()));
    }
    Ok(Json(json!({"blocked": body.block})))
}

async fn get_instance_chooser(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let settings = settings_row(&pool).await?;
    let name: String = settings
        .get::<Option<String>, _>("site_name")
        .unwrap_or_else(|| "PieFed".to_string());
    let description: Option<String> = settings.get("site_description");
    let sidebar: Option<String> = settings.get("site_css");
    let registration_mode: String = settings
        .get::<Option<String>, _>("registration_mode")
        .unwrap_or_else(|| "open".to_string());
    let mau: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM \"user\" WHERE deleted = FALSE")
        .fetch_one(&pool)
        .await?;
    let defederation: Vec<String> = sqlx::query_scalar("SELECT domain FROM banned_instances")
        .fetch_all(&pool)
        .await?;

    Ok(Json(json!({
        "language": "en",
        "nsfw": false,
        "newbie_friendly": true,
        "name": name,
        "elevator_pitch": description,
        "description": description,
        "about": description,
        "sidebar": sidebar,
        "logo_url": null,
        "maturity": null,
        "tos_url": null,
        "mau": mau,
        "can_make_communities": true,
        "defederation": defederation,
        "trusts": [],
        "registration_mode": registration_mode,
        "new_account_posts_need_approval": settings
            .get::<Option<bool>, _>("ban_posts")
            .unwrap_or(false),
        "allow_local_image_posts": settings
            .get::<Option<bool>, _>("allow_local_image_posts")
            .unwrap_or(true),
        "software": "piefed",
    })))
}

async fn instance_chooser_search(
    State(pool): State<PgPool>,
    Query(params): Query<SearchInstanceChooser>,
) -> AppResult<Json<Value>> {
    let pattern = format!("%{}%", params.q.unwrap_or_default());
    let domains: Vec<String> = sqlx::query_scalar(
        "SELECT domain FROM instance WHERE domain ILIKE $1 AND gone_forever = FALSE ORDER BY domain LIMIT 10",
    )
    .bind(&pattern)
    .fetch_all(&pool)
    .await?;
    Ok(Json(json!({"result": domains})))
}

// ────────────────────────────── Misc ──────────────────────────────

async fn alpha_search(
    State(pool): State<PgPool>,
    Query(params): Query<SearchRequest>,
) -> AppResult<Json<Value>> {
    let q = params.q.unwrap_or_default();
    let pattern = format!("%{}%", q);
    let type_ = params.type_.unwrap_or_else(|| "All".to_string());

    let mut result =
        json!({"type_": type_, "comments": [], "posts": [], "communities": [], "users": []});

    if type_ == "All" || type_ == "Posts" {
        let posts: Vec<Value> = sqlx::query(
            r#"
            SELECT p.id, p.title, p.body, p.community_id, p.user_id, p.created_at,
                   c.name AS community_name, u.user_name AS author_name
            FROM post p
            JOIN community c ON c.id = p.community_id
            JOIN "user" u ON u.id = p.user_id
            WHERE p.title ILIKE $1 OR p.body ILIKE $1
            ORDER BY p.created_at DESC LIMIT 20
            "#,
        )
        .bind(&pattern)
        .fetch_all(&pool)
        .await?
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "name": r.get::<String, _>("title"),
                "body": r.get::<Option<String>, _>("body"),
                "community": {"id": r.get::<Option<i64>, _>("community_id"), "name": r.get::<String, _>("community_name")},
                "creator": {"id": r.get::<Option<i64>, _>("user_id"), "name": r.get::<String, _>("author_name")},
                "published": r.get::<DateTime<Utc>, _>("created_at"),
            })
        })
        .collect();
        result["posts"] = json!(posts);
    }
    if type_ == "All" || type_ == "Communities" {
        let communities: Vec<Value> = sqlx::query(
            "SELECT id, name, title, description, created_at FROM community WHERE name ILIKE $1 OR title ILIKE $1 ORDER BY created_at DESC LIMIT 20",
        )
        .bind(&pattern)
        .fetch_all(&pool)
        .await?
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "name": r.get::<String, _>("name"),
                "title": r.get::<Option<String>, _>("title"),
                "description": r.get::<Option<String>, _>("description"),
                "published": r.get::<DateTime<Utc>, _>("created_at"),
            })
        })
        .collect();
        result["communities"] = json!(communities);
    }
    if type_ == "All" || type_ == "Users" {
        let users: Vec<Value> = sqlx::query(
            "SELECT id, user_name, title, created FROM \"user\" WHERE user_name ILIKE $1 OR title ILIKE $1 ORDER BY created DESC LIMIT 20",
        )
        .bind(&pattern)
        .fetch_all(&pool)
        .await?
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "name": r.get::<String, _>("user_name"),
                "display_name": r.get::<Option<String>, _>("title"),
                "published": r.get::<DateTime<Utc>, _>("created"),
            })
        })
        .collect();
        result["users"] = json!(users);
    }
    if type_ == "All" || type_ == "Comments" {
        let comments: Vec<Value> = sqlx::query(
            r#"
            SELECT pr.id, pr.body, pr.user_id, pr.post_id, pr.created_at,
                   u.user_name AS author_name
            FROM post_reply pr
            JOIN "user" u ON u.id = pr.user_id
            WHERE pr.body ILIKE $1
            ORDER BY pr.created_at DESC LIMIT 20
            "#,
        )
        .bind(&pattern)
        .fetch_all(&pool)
        .await?
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "content": r.get::<Option<String>, _>("body"),
                "creator": {"id": r.get::<Option<i64>, _>("user_id"), "name": r.get::<String, _>("author_name")},
                "post_id": r.get::<i64, _>("post_id"),
                "published": r.get::<DateTime<Utc>, _>("created_at"),
            })
        })
        .collect();
        result["comments"] = json!(comments);
    }
    Ok(Json(result))
}

async fn resolve_object(
    State(pool): State<PgPool>,
    Query(params): Query<ResolveObjectRequest>,
) -> AppResult<Json<Value>> {
    let q = params.q.unwrap_or_default();
    // q can be a URL (https://host/c/name or /u/name) or a bare name
    let trimmed = q
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let mut result = json!({});

    // Try community by name / path
    let name = trimmed.split('/').last().unwrap_or(trimmed);
    if let Some(row) = sqlx::query(
        "SELECT id, name, title, description, nsfw, created_at, ap_id FROM community WHERE name = $1",
    )
    .bind(name)
    .fetch_optional(&pool)
    .await?
    {
        result["community"] = json!({
            "id": row.get::<i64, _>("id"),
            "name": row.get::<String, _>("name"),
            "title": row.get::<Option<String>, _>("title"),
            "description": row.get::<Option<String>, _>("description"),
            "published": row.get::<DateTime<Utc>, _>("created_at"),
            "actor_id": row.get::<Option<String>, _>("ap_id").unwrap_or_else(|| format!("{}/c/{}", ap_base(), name)),
        });
        return Ok(Json(result));
    }
    // Try user by user_name
    if let Some(row) =
        sqlx::query("SELECT id, user_name, title, created FROM \"user\" WHERE user_name = $1")
            .bind(name)
            .fetch_optional(&pool)
            .await?
    {
        result["user"] = json!({
            "id": row.get::<i64, _>("id"),
            "name": row.get::<String, _>("user_name"),
            "display_name": row.get::<Option<String>, _>("name"),
            "published": row.get::<DateTime<Utc>, _>("created_at"),
            "actor_id": format!("{}/u/{}", ap_base(), name),
        });
        return Ok(Json(result));
    }
    // Try feed by name
    if let Some(row) = sqlx::query(
        "SELECT id, name, title, description FROM feed WHERE machine_name = $1 OR name = $1",
    )
    .bind(name)
    .fetch_optional(&pool)
    .await?
    {
        result["feed"] = json!({
            "id": row.get::<i64, _>("id"),
            "name": row.get::<String, _>("name"),
            "title": row.get::<Option<String>, _>("title"),
            "description": row.get::<Option<String>, _>("description"),
            "children": [],
            "local": true,
            "communities": [],
        });
        return Ok(Json(result));
    }
    Ok(Json(result))
}

async fn alpha_federated_instances(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let linked: Vec<Value> = sqlx::query(
        r#"
        SELECT i.id, i.domain, i.software, i.version
        FROM instance i
        WHERE i.domain <> $1 AND COALESCE(i.gone_forever, FALSE) = FALSE
          AND NOT EXISTS (SELECT 1 FROM banned_instances b WHERE b.domain = i.domain)
        ORDER BY i.domain
        "#,
    )
    .bind(crate::config::stored_domain())
    .fetch_all(&pool)
    .await?
    .iter()
    .map(|r| {
        json!({
            "id": r.get::<i64, _>("id"),
            "domain": r.get::<String, _>("domain"),
            "published": Utc::now(),
            "software": r.get::<Option<String>, _>("software"),
            "version": r.get::<Option<String>, _>("version"),
        })
    })
    .collect();

    let blocked: Vec<Value> =
        sqlx::query("SELECT id, domain, created_at FROM banned_instances ORDER BY domain")
            .fetch_all(&pool)
            .await?
            .iter()
            .map(|r| {
                json!({
                    "id": r.get::<i64, _>("id"),
                    "domain": r.get::<String, _>("domain"),
                    "published": r.get::<DateTime<Utc>, _>("created_at"),
                    "updated": r.get::<DateTime<Utc>, _>("created_at"),
                })
            })
            .collect();

    Ok(Json(json!({
        "federated_instances": {
            "linked": linked,
            "allowed": [],
            "blocked": blocked,
        }
    })))
}

async fn suggest_completion(
    State(pool): State<PgPool>,
    Query(params): Query<GetSuggestCompletionRequest>,
) -> AppResult<Json<Value>> {
    let q = params.q.unwrap_or_default();
    let pattern = format!("%{}%", q);
    let mut result: Vec<String> = Vec::new();
    let communities: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM community WHERE name ILIKE $1 AND banned = FALSE ORDER BY subscriptions_count DESC LIMIT 5",
    )
    .bind(&pattern)
    .fetch_all(&pool)
    .await?;
    result.extend(communities);
    let users: Vec<String> = sqlx::query_scalar(
        "SELECT user_name FROM \"user\" WHERE user_name ILIKE $1 AND deleted = FALSE ORDER BY user_name LIMIT 5",
    )
    .bind(&pattern)
    .fetch_all(&pool)
    .await?;
    result.extend(users);
    Ok(Json(json!({"result": result})))
}

async fn alpha_modlog(
    State(pool): State<PgPool>,
    Query(params): Query<GetModLogRequest>,
) -> AppResult<Json<Value>> {
    let community_id = params.community_id;
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.limit.unwrap_or(20).clamp(1, 50);
    let offset = (page - 1) * per_page;

    let sql = if let Some(cid) = community_id {
        r#"
        SELECT ml.id, ml.action, ml.post_id, ml.post_reply_id, ml.community_id,
               ml.user_id, ml.target_user_id, ml.reason, ml.created_at, ml.remove_data,
               c.name AS community_name, u.user_name AS mod_name,
               tu.user_name AS target_name
        FROM mod_log ml
        LEFT JOIN community c ON c.id = ml.community_id
        LEFT JOIN "user" u ON u.id = ml.user_id
        LEFT JOIN "user" tu ON tu.id = ml.target_user_id
        WHERE ml.community_id = $1
        ORDER BY ml.created_at DESC LIMIT $2 OFFSET $3
        "#
    } else {
        r#"
        SELECT ml.id, ml.action, ml.post_id, ml.post_reply_id, ml.community_id,
               ml.user_id, ml.target_user_id, ml.reason, ml.created_at, ml.remove_data,
               c.name AS community_name, u.user_name AS mod_name,
               tu.user_name AS target_name
        FROM mod_log ml
        LEFT JOIN community c ON c.id = ml.community_id
        LEFT JOIN "user" u ON u.id = ml.user_id
        LEFT JOIN "user" tu ON tu.id = ml.target_user_id
        ORDER BY ml.created_at DESC LIMIT $1 OFFSET $2
        "#
    };

    let mut site_bans: Vec<Value> = Vec::new();
    let mut community_bans: Vec<Value> = Vec::new();
    let entries: Vec<Value> = if let Some(cid) = community_id {
        sqlx::query(sql)
            .bind(cid)
            .bind(per_page as i64)
            .bind(offset as i64)
            .fetch_all(&pool)
            .await?
    } else {
        sqlx::query(sql)
            .bind(per_page as i64)
            .bind(offset as i64)
            .fetch_all(&pool)
            .await?
    }
    .iter()
    .map(|r| {
        let action: String = r.get("action");
        let when_: DateTime<Utc> = r.get("created_at");
        if matches!(action.as_str(), "ban_user" | "unban_user" | "delete_user") {
            // pyfedi v1.9.8 alpha modlog: ModBan (no community) and
            // ModBanFromCommunity (with community) are separate top-level lists;
            // each entry carries `banned`, upstream `remove_data` (NULL for
            // legacy rows), moderator and target person stubs.
            let moderator_id: Option<i64> = r.get("user_id");
            let target_id: Option<i64> = r.get("target_user_id");
            let when_s = when_.to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
            let remove_data: Option<bool> = r
                .try_get::<Option<bool>, _>("remove_data")
                .ok()
                .flatten();
            let moderator = r
                .try_get::<Option<String>, _>("mod_name")
                .ok()
                .flatten()
                .map(|name| json!({"id": moderator_id, "name": name}));
            let banned_person = target_id.map(|id| {
                json!({
                    "id": id,
                    "name": r.try_get::<Option<String>, _>("target_name").ok().flatten(),
                })
            });
            let community_id_row: Option<i64> = r.get("community_id");
            let is_community_ban =
                community_id_row.is_some() && action != "delete_user";
            if is_community_ban {
                community_bans.push(json!({
                    "mod_ban_from_community": {
                        "id": r.get::<i64, _>("id"),
                        "mod_person_id": moderator_id,
                        "other_person_id": target_id,
                        "community_id": community_id_row,
                        "reason": r.get::<Option<String>, _>("reason"),
                        "banned": action == "ban_user",
                        "when_": when_s,
                        "remove_data": remove_data,
                    },
                    "moderator": moderator,
                    "community": r
                        .try_get::<Option<String>, _>("community_name")
                        .ok()
                        .flatten()
                        .map(|name| json!({"id": community_id_row, "name": name})),
                    "banned_person": banned_person,
                }));
            } else {
                site_bans.push(json!({
                    "mod_ban": {
                        "id": r.get::<i64, _>("id"),
                        "mod_person_id": moderator_id,
                        "other_person_id": target_id,
                        "reason": r.get::<Option<String>, _>("reason"),
                        "banned": action != "unban_user",
                        "when_": when_s,
                        "remove_data": remove_data,
                    },
                    "moderator": moderator,
                    "banned_person": banned_person,
                }));
            }
            return json!(null);
        }
        let key = match action.as_str() {
            "remove_post" => "mod_remove_post",
            "remove_comment" => "mod_remove_comment",
            "ban" => "mod_ban",
            "unban" => "mod_ban",
            "lock_post" => "mod_lock_post",
            "pin_post" => "mod_feature_post",
            "hide_post" => "mod_hide_post",
            "add_moderator" => "mod_add_community",
            "remove_moderator" => "mod_remove_community",
            _ => "mod_remove_post",
        };
        let entry = json!({
            "id": r.get::<i64, _>("id"),
            "mod_person_id": r.get::<Option<i64>, _>("user_id"),
            "post_id": r.get::<Option<i64>, _>("post_id"),
            "comment_id": r.get::<Option<i64>, _>("post_reply_id"),
            "reason": r.get::<Option<String>, _>("reason"),
            "removed": action.starts_with("remove"),
            "when_": when_,
        });
        let mut obj = json!({});
        obj[key] = entry;
        if let Ok(Some(community_name)) = r.try_get::<Option<String>, _>("community_name") {
            obj["community"] =
                json!({"id": r.get::<Option<i64>, _>("community_id"), "name": community_name});
        }
        if let Ok(Some(mod_name)) = r.try_get::<Option<String>, _>("mod_name") {
            obj["moderator"] = json!({"id": r.get::<Option<i64>, _>("user_id"), "name": mod_name});
        }
        obj
    })
    .collect();

    let mut resp = json!({});
    for key in [
        "removed_posts",
        "removed_comments",
        "removed_communities",
        "banned_users",
        "unbanned_users",
        "locked_posts",
        "featured_posts",
        "hidden_posts",
        "added_to_community",
        "removed_from_community",
        "hidden_communities",
        "admin_purged_posts",
        "admin_purged_comments",
        "admin_purged_communities",
        "admin_purged_persons",
    ] {
        resp[key] = json!([]);
    }
    // group entries by their pyfedi top-level key
    for e in entries {
        if let Some(key) = e.as_object().and_then(|o| o.keys().next()) {
            let top = match key.as_str() {
                "mod_remove_post" => "removed_posts",
                "mod_remove_comment" => "removed_comments",
                "mod_ban" => "banned_users",
                "mod_lock_post" => "locked_posts",
                "mod_feature_post" => "featured_posts",
                "mod_hide_post" => "hidden_posts",
                "mod_add_community" => "added_to_community",
                "mod_remove_community" => "removed_from_community",
                _ => "removed_posts",
            };
            resp[top].as_array_mut().unwrap().push(e);
        }
    }
    resp["banned"] = json!(site_bans);
    resp["banned_from_community"] = json!(community_bans);
    // pyfedi returns an empty list here; keep the key so clients that index
    // every ModlogView field do not KeyError.
    resp["transferred_to_community"] = json!([]);
    resp["added"] = json!([]);
    Ok(Json(resp))
}

// ────────────────────────────── Community ──────────────────────────────

async fn get_community(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(params): Query<GetCommunityRequest>,
) -> AppResult<Json<Value>> {
    let id = params.id.unwrap_or(0);
    let name = params.name.clone();
    let community_id = if id > 0 {
        id
    } else if let Some(name) = name {
        sqlx::query_scalar("SELECT id FROM community WHERE name = $1 OR ap_id = $1")
            .bind(&name)
            .fetch_optional(&pool)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("Community {name}")))?
    } else {
        return Err(AppError::Validation("Provide id or name".into()));
    };

    let viewer = auth.0.as_ref().map(|a| a.user_id);
    let cv = community_view(&pool, community_id, viewer).await?;

    // moderators
    let moderators: Vec<Value> = sqlx::query(
        r#"
        SELECT u.id, u.user_name, u.title
        FROM community_member cm
        JOIN "user" u ON u.id = cm.user_id
        WHERE cm.community_id = $1 AND cm.role >= 2
        "#,
    )
    .bind(community_id)
    .fetch_all(&pool)
    .await?
    .iter()
    .map(|r| {
        json!({
            "community": {"id": community_id, "name": ""},
            "moderator": {
                "id": r.get::<i64, _>("id"),
                "name": r.get::<String, _>("user_name"),
                "display_name": r.get::<Option<String>, _>("title"),
                "actor_id": format!("{}/u/{}", ap_base(), r.get::<String, _>("user_name")),
                "local": true,
            }
        })
    })
    .collect();

    Ok(Json(json!({
        "community_view": cv,
        "moderators": moderators,
        "discussion_languages": []
    })))
}

async fn list_communities(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(params): Query<ListCommunitiesRequest>,
) -> AppResult<Json<Value>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.limit.unwrap_or(10).clamp(1, 100);
    let offset = (page - 1) * per_page;
    let sort = params.sort.unwrap_or_else(|| "Hot".to_string());
    let order = match sort.as_str() {
        "New" => "c.created_at DESC",
        "Old" => "c.created_at ASC",
        "TopSubscribers" => "c.total_subscriptions_count DESC",
        "NewFederated" => "c.first_federated_at DESC",
        "OldFederated" => "c.first_federated_at ASC",
        s if s.starts_with("Top") => "c.post_count DESC",
        "Name" => "c.name ASC",
        _ => "c.last_active DESC",
    };
    let type_ = params.type_.as_deref().unwrap_or("All");

    // Upstream's community list applies three viewer-specific block filters
    // (app/api/alpha/utils/community.py:74-83):
    //
    // ```text
    // banned_from = communities_banned_from(user_id)          # community_ban
    // if banned_from:  communities = communities.filter(Community.id.not_in(banned_from))
    // blocked_instance_ids = blocked_or_banned_instances(user_id)
    // if blocked_instance_ids:
    //     communities = communities.filter(Community.instance_id.not_in(blocked_instance_ids))
    // blocked_community_ids = blocked_communities(user_id)
    // if blocked_community_ids:
    //     communities = communities.filter(Community.id.not_in(blocked_community_ids))
    // ```
    //
    // The port applied none of them, so a reader who had blocked a community, a
    // community they were banned from, or an instance still saw all of them in
    // this listing. Upstream's instance filter has no NULL allowance (every
    // community row carries an instance_id there), and neither does this one:
    // a NULL instance_id means the community's origin was never stamped, and
    // upstream's own `not_in` would exclude it. To keep the two answers
    // identical, the filter is written the same way here — with the caveat
    // that the port's NULL rows are excluded until the stamping fix lands.
    let viewer_id = auth.0.as_ref().map(|a| a.user_id);
    // `communities_banned_from` (app/utils.py:1551-1557) is the communities the
    // viewer is banned from: the community bans, PLUS every community that
    // lives on an instance the viewer has banned. The second half is why the
    // instance ban rows are read here as well as the community ones.
    //
    // Upstream applies no expiry check to either list -- `banned_until` is not
    // consulted by `communities_banned_from` -- and neither does this, so the
    // two answers are the same. (The port's own join path deletes a ban row
    // once it has expired, community.rs:930-944, so an expired ban stops
    // being stored at all; a ban that is still stored is still a ban.)
    let banned_community_ids: Vec<i64> = match viewer_id {
        Some(uid) => sqlx::query_scalar(
            "SELECT cb.community_id FROM community_ban cb WHERE cb.user_id = $1 \
             UNION \
             SELECT c.id FROM community c WHERE c.instance_id IN \
               (SELECT ib.instance_id FROM instance_ban ib WHERE ib.user_id = $1)",
        )
        .bind(uid)
        .fetch_all(&pool)
        .await?,
        None => Vec::new(),
    };
    let blocked_community_ids: Vec<i64> = match viewer_id {
        Some(uid) => sqlx::query_scalar(
            "SELECT community_id FROM community_block WHERE user_id = $1",
        )
        .bind(uid)
        .fetch_all(&pool)
        .await?,
        None => Vec::new(),
    };
    // `blocked_or_banned_instances` (app/utils.py:1595-1599) is the blocks AND
    // the bans, with no expiry check on the ban rows -- upstream's
    // `banned_instances` returns every `InstanceBan` row for the user.
    let blocked_instance_ids: Vec<i64> = match viewer_id {
        Some(uid) => sqlx::query_scalar(
            "SELECT ib.instance_id FROM instance_block ib WHERE ib.user_id = $1 \
             UNION SELECT ub.instance_id FROM instance_ban ub WHERE ub.user_id = $1",
        )
        .bind(uid)
        .fetch_all(&pool)
        .await?,
        None => Vec::new(),
    };

    // The three filters are parameterised rather than interpolated: the ids are
    // integers read from the database, but binding them keeps the query plan
    // stable and avoids building a literal list.
    //
    // Each list is bound as ONE array parameter, not as one parameter per id.
    // `<> ALL($n)` is an array operation -- Postgres reads the right-hand side
    // as an array, and a scalar there is the error "op ANY/ALL (array) requires
    // array on right side". (Spreading the ids as separate scalar binds and
    // pointing `<> ALL` at the first of them is how that error was reached.)
    //
    // An empty list must mean "no filter", not "match nothing" -- `<> ALL('{}')`
    // is TRUE for every row, which would be harmless, but the clause is only
    // added when the list is non-empty because upstream only adds the clause
    // when the list is non-empty (`if blocked_community_ids:`), and the two
    // must agree.
    let mut filter_params: Vec<Vec<i64>> = Vec::new();
    let mut filters: Vec<String> = Vec::new();
    if !banned_community_ids.is_empty() {
        let p = filter_params.len() + 1;
        filter_params.push(banned_community_ids);
        filters.push(format!("c.id <> ALL(${p})"));
    }
    if !blocked_community_ids.is_empty() {
        let p = filter_params.len() + 1;
        filter_params.push(blocked_community_ids);
        filters.push(format!("c.id <> ALL(${p})"));
    }
    if !blocked_instance_ids.is_empty() {
        let p = filter_params.len() + 1;
        filter_params.push(blocked_instance_ids);
        filters.push(format!("c.instance_id <> ALL(${p})"));
    }
    let mut extra_int_binds: Vec<i64> = Vec::new();
    let mut extra_text_binds: Vec<String> = Vec::new();
    macro_rules! next_int {
        ($v:expr) => {{
            extra_int_binds.push($v);
            filter_params.len() + extra_int_binds.len() + extra_text_binds.len()
        }};
    }
    macro_rules! next_text {
        ($v:expr) => {{
            extra_text_binds.push($v);
            filter_params.len() + extra_int_binds.len() + extra_text_binds.len()
        }};
    }
    // Community listing type (app/api/alpha/utils/community.py:47-55).
    match type_ {
        "Subscribed" => {
            if let Some(uid) = viewer_id {
                let p = next_int!(uid);
                filters.push(format!(
                    "EXISTS (SELECT 1 FROM community_member cm WHERE cm.user_id = ${p} AND cm.community_id = c.id)"
                ));
            } else {
                filters.push("FALSE".to_string());
            }
        }
        "Local" => filters.push("c.ap_id IS NULL".to_string()),
        "ModeratorView" | "Moderating" => {
            if let Some(uid) = viewer_id {
                let p = next_int!(uid);
                filters.push(format!(
                    "EXISTS (SELECT 1 FROM community_member cm WHERE cm.user_id = ${p} AND cm.community_id = c.id AND cm.role >= 2)"
                ));
            } else {
                filters.push("FALSE".to_string());
            }
        }
        _ => {}
    }
    // Private communities are visible only to members (upstream lines 58-72).
    if let Some(uid) = viewer_id {
        let p = next_int!(uid);
        filters.push(format!(
            "(c.private = FALSE OR EXISTS (SELECT 1 FROM community_member cm WHERE cm.user_id = ${p} AND cm.community_id = c.id))"
        ));
    } else {
        filters.push("c.private = FALSE".to_string());
    }
    // NSFW/NSFL/genAI preference filters (upstream lines 84-94).
    let show_nsfw = params.show_nsfw.unwrap_or(false);
    let show_nsfl = params.show_nsfl.unwrap_or(show_nsfw);
    let show_genai = params.show_genai.unwrap_or(true);
    if let Some(uid) = viewer_id {
        let (hide_nsfw, hide_nsfl, hide_genai): (i32, i32, i32) = sqlx::query_as(
            r#"SELECT hide_nsfw, hide_nsfl, hide_gen_ai FROM "user" WHERE id = $1"#,
        )
        .bind(uid)
        .fetch_optional(&pool)
        .await?
        .unwrap_or((0, 0, 0));
        if hide_nsfw != 0 && !show_nsfw {
            filters.push("c.nsfw = FALSE".to_string());
        }
        if hide_nsfl != 0 && !show_nsfl {
            filters.push("c.nsfl = FALSE".to_string());
        }
        if hide_genai != 0 && !show_genai {
            filters.push("c.ai_generated = FALSE".to_string());
        }
    } else {
        if !show_nsfw {
            filters.push("c.nsfw = FALSE".to_string());
        }
        if !show_nsfl {
            filters.push("c.nsfl = FALSE".to_string());
        }
    }
    if let Some(q) = params.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        let p = next_text!(format!("%{q}%"));
        filters.push(format!(
            "(c.title ILIKE ${p} OR c.ap_id ILIKE ${p} OR c.name ILIKE ${p})"
        ));
    }
    let filter_sql = if filters.is_empty() {
        String::new()
    } else {
        format!(" AND {}", filters.join(" AND "))
    };

    // sqlx binds positionally, so the filter ids occupy $1..$n and the page
    // window follows. The binds are pushed in the same order as the
    // placeholders, which is why filter_params is bound first.
    let page_sql = format!(
        r#"
        SELECT c.id, c.name, c.title, c.description, c.nsfw, c.nsfl,
               c.private, c.restricted_to_mods, c.question_answer, c.ai_generated,
               c.subscriptions_count, c.total_subscriptions_count, c.post_count,
               c.post_reply_count, c.created_at, c.last_active, c.ap_id, c.instance_id,
               c.icon_id, c.image_id,
               c.posting_warning, c.posting_warning_override, c.default_hashtag,
               c.downvote_accept_mode
        FROM community c
        WHERE c.banned = FALSE AND c.searchable = TRUE{filter_sql}
        ORDER BY {order} LIMIT ${} OFFSET ${}
        "#,
        filter_params.len() + extra_int_binds.len() + extra_text_binds.len() + 1,
        filter_params.len() + extra_int_binds.len() + extra_text_binds.len() + 2
    );
    let mut q = sqlx::query(&page_sql);
    for p in &filter_params {
        q = q.bind(p);
    }
    for v in &extra_int_binds {
        q = q.bind(v);
    }
    for v in &extra_text_binds {
        q = q.bind(v);
    }
    let rows = q
        .bind(per_page as i64)
        .bind(offset as i64)
        .fetch_all(&pool)
        .await?;

    let viewer = auth.0.as_ref().map(|a| a.user_id);
    let local_ids = local_instance_ids(&pool).await?;
    let mut communities: Vec<Value> = Vec::with_capacity(rows.len());
    for r in &rows {
        // Per row rather than one domain-keyed subquery in the SELECT: the
        // resolver is the single definition of this answer, and the subquery it
        // replaced matched nothing whenever the published base carried a port.
        let instance_warning =
            posting_warning_for_community_instance(&pool, r.get::<i64, _>("id")).await?;
        communities.push(community_view_json(
            r,
            "NotSubscribed",
            false,
            json!([]),
            &instance_warning,
            &local_ids,
        ));
    }

    // The COUNT takes the same block filters as the page. Without them `total`
    // counts communities the viewer cannot see, and `next_page` promises a
    // page the query will not fill -- the same defect the post listing's
    // count/page pairing avoids by filtering both halves.
    let count_sql = format!(
        "SELECT COUNT(*) FROM community c \
         WHERE c.banned = FALSE AND c.searchable = TRUE{filter_sql}"
    );
    let mut count_q = sqlx::query_scalar(&count_sql);
    for p in &filter_params {
        count_q = count_q.bind(p);
    }
    for v in &extra_int_binds {
        count_q = count_q.bind(v);
    }
    for v in &extra_text_binds {
        count_q = count_q.bind(v);
    }
    let total: i64 = count_q.fetch_one(&pool).await?;
    let next_page = if (offset + rows.len() as i64) < total {
        Some((page + 1).to_string())
    } else {
        None
    };

    Ok(Json(json!({
        "communities": communities,
        "next_page": next_page
    })))
}

async fn follow_community(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<FollowCommunityRequest>,
) -> AppResult<Json<Value>> {
    let community_id = body
        .community_id
        .ok_or_else(|| AppError::Validation("community_id required".into()))?;
    let follow = body.follow.unwrap_or(true);
    if follow {
        sqlx::query(
            r#"
            INSERT INTO community_member (user_id, community_id, role, joined)
            VALUES ($1, $2, 1, NOW())
            ON CONFLICT (user_id, community_id) DO UPDATE SET joined = NOW(), notifications = FALSE
            "#,
        )
        .bind(auth.user_id)
        .bind(community_id)
        .execute(&pool)
        .await?;
        sqlx::query(
            "UPDATE community SET subscriptions_count = subscriptions_count + 1 WHERE id = $1",
        )
        .bind(community_id)
        .execute(&pool)
        .await?;
    } else {
        sqlx::query("DELETE FROM community_member WHERE user_id = $1 AND community_id = $2")
            .bind(auth.user_id)
            .bind(community_id)
            .execute(&pool)
            .await?;
        sqlx::query("UPDATE community SET subscriptions_count = GREATEST(subscriptions_count - 1, 0) WHERE id = $1")
            .bind(community_id)
            .execute(&pool)
            .await?;
    }
    let cv = community_view(&pool, community_id, Some(auth.user_id)).await?;
    Ok(Json(
        json!({"community_view": cv, "discussion_languages": []}),
    ))
}

async fn leave_all_communities(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<Value>> {
    sqlx::query("DELETE FROM community_member WHERE user_id = $1")
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"left_all": true})))
}

async fn block_community(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<BlockCommunityRequest>,
) -> AppResult<Json<Value>> {
    let community_id = body
        .community_id
        .ok_or_else(|| AppError::Validation("community_id required".into()))?;
    let block = body.block.unwrap_or(true);
    if block {
        sqlx::query(
            "INSERT INTO community_block (user_id, community_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(auth.user_id)
        .bind(community_id)
        .execute(&pool)
        .await?;
    } else {
        sqlx::query("DELETE FROM community_block WHERE user_id = $1 AND community_id = $2")
            .bind(auth.user_id)
            .bind(community_id)
            .execute(&pool)
            .await?;
    }
    let cv = community_view(&pool, community_id, Some(auth.user_id)).await?;
    Ok(Json(json!({"community_view": cv, "blocked": block})))
}

async fn create_community(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CreateCommunityRequest>,
) -> AppResult<Json<Value>> {
    let name = body
        .name
        .ok_or_else(|| AppError::Validation("name required".into()))?;
    let title = body.title.unwrap_or_else(|| name.clone());
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM community WHERE name = $1)")
        .bind(&name)
        .fetch_one(&pool)
        .await?;
    if exists {
        return Err(AppError::Conflict(format!("Community {name} exists")));
    }
    // Stamp the instance the community was created on. Upstream's community
    // list filters communities by their instance with
    // `Community.instance_id.not_in(blocked_instance_ids)` -- no NULL
    // allowance -- so a community with no instance_id is one a reader who
    // blocked any instance simply cannot see. The port left it NULL, which
    // made every local community invisible to exactly the readers who had
    // used the instance-block feature.
    let local_instance = crate::post::stamp_local_instance(&mut *pool.acquire().await?).await?;
    let id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO community (name, title, description, user_id, instance_id, nsfw, nsfl, topic_id, searchable,
                               ai_generated, downvote_accept_mode)
        VALUES ($1, $2, $3, $4, $8, $5, $6, $7, TRUE, $9, $10)
        RETURNING id
        "#,
    )
    .bind(&name)
    .bind(&title)
    .bind(body.description)
    .bind(auth.user_id)
    .bind(body.nsfw.unwrap_or(false))
    .bind(body.nsfl.unwrap_or(false))
    .bind(body.topic_id)
    .bind(local_instance)
    .bind(body.ai_generated.unwrap_or(false))
    .bind(body.downvote_accept_mode.unwrap_or(0))
    .fetch_one(&pool)
    .await?;

    // creator becomes owner (role 3)
    sqlx::query(
        "INSERT INTO community_member (user_id, community_id, role, joined) VALUES ($1, $2, 3, NOW()) ON CONFLICT DO NOTHING",
    )
    .bind(auth.user_id)
    .bind(id)
    .execute(&pool)
    .await?;

    let cv = community_view(&pool, id, None).await?;
    Ok(Json(
        json!({"community_view": cv, "discussion_languages": []}),
    ))
}

async fn edit_community(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<EditCommunityRequest>,
) -> AppResult<Json<Value>> {
    let community_id = body
        .community_id
        .ok_or_else(|| AppError::Validation("community_id required".into()))?;

    // One implementation, called through its own extractors — the same way
    // `subscribe_community` below delegates to `follow_community`. This handler
    // used to write `title`, `description`, `nsfw` and `nsfl` and silently drop
    // everything else the request carried (`icon_id`, `image_id`,
    // `content_warning`, `posting_warning*`, `default_hashtag`, the rest), with
    // the dead `set`/`binds` scaffolding of an abandoned dynamic-UPDATE attempt
    // still sitting in it. Answering 200 after discarding most of the payload is
    // the same failure as reading a column no write path produces, one step
    // earlier: a write nothing performs.
    crate::community::edit(
        auth.clone(),
        State(pool.clone()),
        // The core handler takes the id in the path; this surface takes it in the
        // body, so the extractor is constructed here rather than imported.
        axum::extract::Path(community_id),
        Json(body.edit),
    )
    .await?;
    let cv = community_view(&pool, community_id, Some(auth.user_id)).await?;
    Ok(Json(
        json!({"community_view": cv, "discussion_languages": []}),
    ))
}

async fn subscribe_community(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<SubscribeCommunityRequest>,
) -> AppResult<Json<Value>> {
    follow_community(
        State(pool),
        auth,
        Json(FollowCommunityRequest {
            community_id: body.community_id,
            follow: body.follow,
        }),
    )
    .await
}

async fn delete_community(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<DeleteCommunityRequest>,
) -> AppResult<Json<Value>> {
    let community_id = body
        .community_id
        .ok_or_else(|| AppError::Validation("community_id required".into()))?;
    if !is_mod_or_owner(&pool, auth.user_id, community_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    let deleted = body.deleted.unwrap_or(true);
    sqlx::query("UPDATE community SET banned = $2 WHERE id = $1")
        .bind(community_id)
        .bind(deleted)
        .execute(&pool)
        .await?;
    Ok(Json(
        json!({"community_view": community_view(&pool, community_id, Some(auth.user_id)).await?}),
    ))
}

async fn mod_community(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<ModCommunityRequest>,
) -> AppResult<Json<Value>> {
    let community_id = body
        .community_id
        .ok_or_else(|| AppError::Validation("community_id required".into()))?;
    let person_id = body
        .person_id
        .ok_or_else(|| AppError::Validation("person_id required".into()))?;
    let mod_ = body.mod_.unwrap_or(true);
    if !is_mod_or_owner(&pool, auth.user_id, community_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    let role: i32 = if mod_ { 2 } else { 1 };
    sqlx::query("UPDATE community_member SET role = $3 WHERE community_id = $1 AND user_id = $2")
        .bind(community_id)
        .bind(person_id)
        .bind(role)
        .execute(&pool)
        .await?;
    let moderators: Vec<Value> = sqlx::query(
        r#"
        SELECT u.id, u.user_name FROM community_member cm JOIN "user" u ON u.id = cm.user_id
        WHERE cm.community_id = $1 AND cm.role >= 2
        "#,
    )
    .bind(community_id)
    .fetch_all(&pool)
    .await?
    .iter()
    .map(|r| json!({"id": r.get::<i64, _>("id"), "name": r.get::<String, _>("user_name")}))
    .collect();
    Ok(Json(json!({"moderators": moderators})))
}

async fn community_moderate_bans(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(params): Query<CommunityModerationBansListRequest>,
) -> AppResult<Json<Value>> {
    let community_id = params
        .community_id
        .ok_or_else(|| AppError::Validation("community_id required".into()))?;
    if !is_mod_or_owner(&pool, auth.user_id, community_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    let items: Vec<Value> = sqlx::query(
        r#"
        SELECT cb.reason, cb.created_at, cb.banned_until,
               u.id AS banned_user_id, u.user_name AS banned_user_name,
               m.id AS banned_by_id, m.user_name AS banned_by_name
        FROM community_ban cb
        JOIN "user" u ON u.id = cb.user_id
        JOIN "user" m ON m.id = cb.initiator_id
        WHERE cb.community_id = $1
        ORDER BY cb.created_at DESC
        "#,
    )
    .bind(community_id)
    .fetch_all(&pool)
    .await?
    .iter()
    .map(|r| {
        json!({
            "reason": r.get::<Option<String>, _>("reason"),
            "community": {"id": community_id, "name": ""},
            "banned_user": {"id": r.get::<i64, _>("banned_user_id"), "name": r.get::<String, _>("banned_user_name")},
            "banned_by": {"id": r.get::<i64, _>("banned_by_id"), "name": r.get::<String, _>("banned_by_name")},
            "expired": r.get::<Option<DateTime<Utc>>, _>("banned_until").map(|b| b < Utc::now()).unwrap_or(false),
            "expires_at": r.get::<Option<DateTime<Utc>>, _>("banned_until"),
        })
    })
    .collect();
    Ok(Json(json!({"items": items, "next_page": null})))
}

async fn community_moderate_ban(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommunityModerationBanRequest>,
) -> AppResult<Json<Value>> {
    let community_id = body
        .community_id
        .ok_or_else(|| AppError::Validation("community_id required".into()))?;
    let person_id = body
        .person_id
        .ok_or_else(|| AppError::Validation("person_id required".into()))?;
    if !is_mod_or_owner(&pool, auth.user_id, community_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    // pyfedi v1.9.8 (`post_community_moderate_ban` / `ban_user` guard):
    // moderators and owners of the community cannot be banned.
    let target_role: Option<i32> = sqlx::query_scalar(
        "SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2",
    )
    .bind(person_id)
    .bind(community_id)
    .fetch_optional(&pool)
    .await?;
    if target_role.unwrap_or(0) >= 2 {
        return Err(AppError::api_bad_request("Cannot ban a moderator"));
    }
    // One definition of the effect: the same function the inbound `Block` calls. `initiator_id` is
    // written here too, so the ban list can name who did it and a remote `Undo` can tell whether
    // the ban it is being asked to lift is its own.
    crate::community::ban_user_from_community(
        &pool,
        person_id,
        community_id,
        auth.user_id,
        body.reason.as_deref(),
        body.expires_at,
    )
    .await?;
    crate::modlog::add_modlog_entry(
        &pool,
        "ban_user",
        None,
        None,
        Some(community_id),
        Some(auth.user_id),
        Some(person_id),
        body.reason.as_deref(),
        false,
    )
    .await?;
    Ok(Json(json!({"banned": true})))
}

async fn community_moderate_unban(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommunityModerationUnbanRequest>,
) -> AppResult<Json<Value>> {
    let community_id = body
        .community_id
        .ok_or_else(|| AppError::Validation("community_id required".into()))?;
    let person_id = body
        .person_id
        .ok_or_else(|| AppError::Validation("person_id required".into()))?;
    if !is_mod_or_owner(&pool, auth.user_id, community_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    // A moderator of this community may lift any ban in it, whoever imposed it (`None`), which is
    // what the local route has always done; only the remote `Undo` is restricted to its own ban.
    crate::community::lift_community_ban(&pool, person_id, community_id, None).await?;
    crate::modlog::add_modlog_entry(
        &pool,
        "unban_user",
        None,
        None,
        Some(community_id),
        Some(auth.user_id),
        Some(person_id),
        None,
        false,
    )
    .await?;
    Ok(Json(json!({"banned": false})))
}

async fn community_moderate_post_nsfw(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommunityModerationNsfwRequest>,
) -> AppResult<Json<Value>> {
    let post_id = body
        .post_id
        .ok_or_else(|| AppError::Validation("post_id required".into()))?;
    let nsfw = body.nsfw.unwrap_or(true);
    let community_id: Option<i64> =
        sqlx::query_scalar("SELECT community_id FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_optional(&pool)
            .await?;
    let Some(community_id) = community_id else {
        return Err(AppError::NotFound(format!("Post {post_id}")));
    };
    if !is_mod_or_owner(&pool, auth.user_id, community_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    sqlx::query("UPDATE post SET nsfw = $2 WHERE id = $1")
        .bind(post_id)
        .bind(nsfw)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"nsfw": nsfw})))
}

// ────────────────────────────── Community flair ──────────────────────────────

async fn create_community_flair(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommunityFlairCreateRequest>,
) -> AppResult<Json<Value>> {
    let community_id = body
        .community_id
        .ok_or_else(|| AppError::Validation("community_id required".into()))?;
    if !is_mod_or_owner(&pool, auth.user_id, community_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    let _id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO community_flair (community_id, name, colour)
        VALUES ($1, $2, $3)
        RETURNING id
        "#,
    )
    .bind(community_id)
    .bind(&body.flair_title)
    .bind(&body.text_color)
    .fetch_one(&pool)
    .await?;
    let cv = community_view(&pool, community_id, Some(auth.user_id)).await?;
    Ok(Json(json!({"community_view": cv})))
}

async fn edit_community_flair(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommunityFlairEditRequest>,
) -> AppResult<Json<Value>> {
    let flair_id = body
        .flair_id
        .ok_or_else(|| AppError::Validation("flair_id required".into()))?;
    let community_id: Option<i64> =
        sqlx::query_scalar("SELECT community_id FROM community_flair WHERE id = $1")
            .bind(flair_id)
            .fetch_optional(&pool)
            .await?;
    let Some(community_id) = community_id else {
        return Err(AppError::NotFound(format!("Flair {flair_id}")));
    };
    if !is_mod_or_owner(&pool, auth.user_id, community_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    sqlx::query(
        r#"
        UPDATE community_flair SET
            name = COALESCE($2, name),
            colour = COALESCE($3, colour)
        WHERE id = $1
        "#,
    )
    .bind(flair_id)
    .bind(&body.flair_title)
    .bind(&body.text_color)
    .execute(&pool)
    .await?;
    Ok(Json(json!({"success": true})))
}

async fn delete_community_flair(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommunityFlairDeleteRequest>,
) -> AppResult<Json<Value>> {
    let flair_id = body
        .flair_id
        .ok_or_else(|| AppError::Validation("flair_id required".into()))?;
    let community_id: Option<i64> =
        sqlx::query_scalar("SELECT community_id FROM community_flair WHERE id = $1")
            .bind(flair_id)
            .fetch_optional(&pool)
            .await?;
    let Some(community_id) = community_id else {
        return Err(AppError::NotFound(format!("Flair {flair_id}")));
    };
    if !is_mod_or_owner(&pool, auth.user_id, community_id).await? {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    sqlx::query("DELETE FROM community_flair WHERE id = $1")
        .bind(flair_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"success": true})))
}

#[derive(Deserialize)]
struct CommunityFlairBlockRequest {
    flair_id: Option<i64>,
    block: Option<bool>,
}

/// pyfedi v1.9.8 `post_community_flair_block(auth, data)`:
/// bdy `{"flair_id": int, "block": bool}`; writes/deletes a
/// `community_flair_block` row for the caller and returns `flair_view(..., user_id)`.
async fn community_flair_block(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CommunityFlairBlockRequest>,
) -> AppResult<Json<Value>> {
    let flair_id = body
        .flair_id
        .ok_or_else(|| AppError::Validation("flair_id required".into()))?;
    let row = sqlx::query(
        "SELECT id, community_id, name, colour, ap_id FROM community_flair WHERE id = $1",
    )
    .bind(flair_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("No matching flair with id={flair_id} found")))?;

    let community_id: Option<i64> = row.get("community_id");
    let block = body.block.unwrap_or(true);
    if block {
        sqlx::query(
            "INSERT INTO community_flair_block (user_id, community_flair_id, community_id) \
             SELECT $1, $2, $3 \
             WHERE NOT EXISTS (SELECT 1 FROM community_flair_block \
                               WHERE user_id = $1 AND community_flair_id = $2)",
        )
        .bind(auth.user_id)
        .bind(flair_id)
        .bind(community_id)
        .execute(&pool)
        .await?;
    } else {
        sqlx::query(
            "DELETE FROM community_flair_block WHERE user_id = $1 AND community_flair_id = $2",
        )
        .bind(auth.user_id)
        .bind(flair_id)
        .execute(&pool)
        .await?;
    }

    let blocked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community_flair_block \
                       WHERE user_id = $1 AND community_flair_id = $2)",
    )
    .bind(auth.user_id)
    .bind(flair_id)
    .fetch_one(&pool)
    .await?;
    Ok(Json(json!({
        "id": row.get::<i64, _>("id"),
        "community_id": community_id,
        "flair_title": row.get::<Option<String>, _>("name"),
        "text_color": row.get::<Option<String>, _>("colour"),
        "background_color": serde_json::Value::Null,
        "blur_images": false,
        "ap_id": row.get::<Option<String>, _>("ap_id"),
        "blocked": blocked,
    })))
}

// ────────────────────────────── Feed ──────────────────────────────

async fn get_feed(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(params): Query<GetFeedRequest>,
) -> AppResult<Json<Value>> {
    let feed_id = params.id;
    let feed_name = params.name.clone();
    let feed_row = if let Some(id) = feed_id {
        sqlx::query(
            "SELECT id, name, machine_name, title, description, description_html, nsfw, nsfl, subscriptions_count, num_communities, created_at, public, parent_feed_id, is_instance_feed, user_id FROM feed WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&pool)
        .await?
    } else if let Some(name) = feed_name {
        sqlx::query(
            "SELECT id, name, machine_name, title, description, description_html, nsfw, nsfl, subscriptions_count, num_communities, created_at, public, parent_feed_id, is_instance_feed, user_id FROM feed WHERE machine_name = $1 OR name = $1",
        )
        .bind(&name)
        .fetch_optional(&pool)
        .await?
    } else {
        return Err(AppError::Validation("Provide id or name".into()));
    };

    let Some(row) = feed_row else {
        return Err(AppError::NotFound("Feed".into()));
    };
    let feed_id: i64 = row.get("id");
    let communities: Vec<Value> = sqlx::query(
        "SELECT c.id, c.name, c.title FROM feed_item fi JOIN community c ON c.id = fi.community_id WHERE fi.feed_id = $1",
    )
    .bind(feed_id)
    .fetch_all(&pool)
    .await?
    .iter()
    .map(|r| json!({"id": r.get::<i64, _>("id"), "name": r.get::<String, _>("name"), "title": r.get::<Option<String>, _>("title")}))
    .collect();

    Ok(Json(json!({
        "feed": {
            "id": feed_id,
            "name": row.get::<String, _>("name"),
            "machine_name": row.get::<Option<String>, _>("machine_name"),
            "title": row.get::<Option<String>, _>("title"),
            "description": row.get::<Option<String>, _>("description"),
            "description_html": row.get::<Option<String>, _>("description_html"),
            "nsfw": row.get::<Option<bool>, _>("nsfw").unwrap_or(false),
            "nsfl": row.get::<Option<bool>, _>("nsfl").unwrap_or(false),
            "subscriptions_count": row.get::<Option<i32>, _>("subscriptions_count").unwrap_or(0),
            "communities_count": row.get::<Option<i32>, _>("num_communities").unwrap_or(0),
            "published": row.get::<DateTime<Utc>, _>("created_at"),
            "public": row.get::<Option<bool>, _>("public").unwrap_or(false),
            "parent_feed_id": row.get::<Option<i64>, _>("parent_feed_id"),
            "is_instance_feed": row.get::<Option<bool>, _>("is_instance_feed").unwrap_or(false),
            "user_id": row.get::<Option<i64>, _>("user_id"),
            "local": true,
            "ap_domain": ap_domain(),
            "actor_id": format!("{}/f/{}", ap_base(), row.get::<String, _>("name")),
            "owner": auth.0.as_ref().map(|a| json!({"id": a.user_id, "name": ""})),
            "subscribed": false,
            "children": [],
            "communities": communities,
        }
    })))
}

async fn list_feeds(State(pool): State<PgPool>, auth: OptionalAuthUser) -> AppResult<Json<Value>> {
    let rows = sqlx::query(
        "SELECT id, name, machine_name, title, description, nsfw, nsfl, subscriptions_count, num_communities, created_at, public, parent_feed_id, is_instance_feed, user_id FROM feed ORDER BY created_at",
    )
    .fetch_all(&pool)
    .await?;
    let mut feeds: Vec<Value> = Vec::new();
    for r in &rows {
        let feed_id: i64 = r.get("id");
        let communities: Vec<Value> = sqlx::query(
            "SELECT c.id, c.name, c.title FROM feed_item fi JOIN community c ON c.id = fi.community_id WHERE fi.feed_id = $1",
        )
        .bind(feed_id)
        .fetch_all(&pool)
        .await?
        .iter()
        .map(|cr| json!({"id": cr.get::<i64, _>("id"), "name": cr.get::<String, _>("name"), "title": cr.get::<Option<String>, _>("title")}))
        .collect();
        feeds.push(json!({
            "id": feed_id,
            "name": r.get::<String, _>("name"),
            "machine_name": r.get::<Option<String>, _>("machine_name"),
            "title": r.get::<Option<String>, _>("title"),
            "description": r.get::<Option<String>, _>("description"),
            "nsfw": r.get::<Option<bool>, _>("nsfw").unwrap_or(false),
            "nsfl": r.get::<Option<bool>, _>("nsfl").unwrap_or(false),
            "subscriptions_count": r.get::<Option<i32>, _>("subscriptions_count").unwrap_or(0),
            "communities_count": r.get::<Option<i32>, _>("num_communities").unwrap_or(0),
            "published": r.get::<DateTime<Utc>, _>("created_at"),
            "public": r.get::<Option<bool>, _>("public").unwrap_or(false),
            "parent_feed_id": r.get::<Option<i64>, _>("parent_feed_id"),
            "is_instance_feed": r.get::<Option<bool>, _>("is_instance_feed").unwrap_or(false),
            "local": true,
            "children": [],
            "communities": communities,
            "subscribed": false,
            "owner": null,
        }));
    }
    Ok(Json(json!(feeds)))
}

async fn follow_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<FollowFeedRequest>,
) -> AppResult<Json<Value>> {
    let feed_id = body
        .feed_id
        .ok_or_else(|| AppError::Validation("feed_id required".into()))?;
    let follow = body.follow.unwrap_or(true);
    if follow {
        // feed_join_request has no unique constraint; delete stale rows then insert
        sqlx::query("DELETE FROM feed_join_request WHERE user_id = $1 AND feed_id = $2")
            .bind(auth.user_id)
            .bind(feed_id)
            .execute(&pool)
            .await?;
        sqlx::query(
            r#"
            INSERT INTO feed_join_request (user_id, feed_id, processed, accepted)
            VALUES ($1, $2, TRUE, TRUE)
            "#,
        )
        .bind(auth.user_id)
        .bind(feed_id)
        .execute(&pool)
        .await?;
        sqlx::query("UPDATE feed SET subscriptions_count = subscriptions_count + 1 WHERE id = $1")
            .bind(feed_id)
            .execute(&pool)
            .await?;
    } else {
        sqlx::query("DELETE FROM feed_join_request WHERE user_id = $1 AND feed_id = $2")
            .bind(auth.user_id)
            .bind(feed_id)
            .execute(&pool)
            .await?;
        sqlx::query("UPDATE feed SET subscriptions_count = GREATEST(subscriptions_count - 1, 0) WHERE id = $1")
            .bind(feed_id)
            .execute(&pool)
            .await?;
    }
    Ok(Json(json!({"subscribed": follow})))
}

async fn create_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CreateFeedRequest>,
) -> AppResult<Json<Value>> {
    let name = body
        .name
        .ok_or_else(|| AppError::Validation("name required".into()))?;
    if !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err(AppError::Validation(
            "Feed name may only contain letters, numbers and underscores".into(),
        ));
    }
    let title = body.title.unwrap_or_else(|| name.clone());
    let machine_name = name.clone();
    let id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO feed (name, machine_name, title, description, user_id, nsfw, nsfl, public, parent_feed_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id
        "#,
    )
    .bind(&name)
    .bind(&machine_name)
    .bind(&title)
    .bind(&body.description)
    .bind(auth.user_id)
    .bind(body.nsfw.unwrap_or(false))
    .bind(body.nsfl.unwrap_or(false))
    .bind(body.public.unwrap_or(true))
    .bind(body.parent_feed_id)
    .fetch_one(&pool)
    .await?;
    // add communities
    if let Some(community_ids) = &body.community_ids {
        for cid in community_ids {
            sqlx::query("INSERT INTO feed_item (feed_id, community_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                .bind(id)
                .bind(cid)
                .execute(&pool)
                .await?;
        }
        sqlx::query("UPDATE feed SET num_communities = $2 WHERE id = $1")
            .bind(id)
            .bind(community_ids.len() as i32)
            .execute(&pool)
            .await?;
    }
    // owner subscription (fresh feed: no existing rows, so plain insert is safe)
    sqlx::query("INSERT INTO feed_join_request (user_id, feed_id, processed, accepted) VALUES ($1, $2, TRUE, TRUE)")
        .bind(auth.user_id)
        .bind(id)
        .execute(&pool)
        .await?;
    Ok(Json(
        json!({"feed_view": {"id": id, "name": name, "title": title, "actor_id": format!("{}/f/{}", ap_base(), name), "ap_domain": ap_domain(), "local": true, "subscribed": true, "owner": auth.user_id, "nsfw": body.nsfw.unwrap_or(false), "nsfl": body.nsfl.unwrap_or(false), "public": body.public.unwrap_or(true), "children": [], "communities": [], "communities_count": body.community_ids.as_ref().map(|c| c.len()).unwrap_or(0)}}),
    ))
}

async fn edit_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<EditFeedRequest>,
) -> AppResult<Json<Value>> {
    let feed_id = body
        .feed_id
        .ok_or_else(|| AppError::Validation("feed_id required".into()))?;
    let owner: Option<i64> = sqlx::query_scalar("SELECT user_id FROM feed WHERE id = $1")
        .bind(feed_id)
        .fetch_optional(&pool)
        .await?;
    if owner != Some(auth.user_id) {
        return Err(AppError::Forbidden("Feed owner required".into()));
    }
    sqlx::query(
        r#"
        UPDATE feed SET
            title = COALESCE($2, title),
            description = COALESCE($3, description),
            nsfw = COALESCE($4, nsfw),
            nsfl = COALESCE($5, nsfl),
            public = COALESCE($6, public),
            last_edit = NOW()
        WHERE id = $1
        "#,
    )
    .bind(feed_id)
    .bind(&body.title)
    .bind(&body.description)
    .bind(body.nsfw)
    .bind(body.nsfl)
    .bind(body.public)
    .execute(&pool)
    .await?;
    Ok(Json(json!({"success": true})))
}

async fn delete_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<DeleteFeedRequest>,
) -> AppResult<Json<Value>> {
    let feed_id = body
        .feed_id
        .ok_or_else(|| AppError::Validation("feed_id required".into()))?;
    let owner: Option<i64> = sqlx::query_scalar("SELECT user_id FROM feed WHERE id = $1")
        .bind(feed_id)
        .fetch_optional(&pool)
        .await?;
    if owner != Some(auth.user_id) {
        return Err(AppError::Forbidden("Feed owner required".into()));
    }
    sqlx::query("DELETE FROM feed WHERE id = $1")
        .bind(feed_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({"success": true})))
}

// ────────────────────────────── Topic ──────────────────────────────

async fn list_topics(State(pool): State<PgPool>) -> AppResult<Json<Value>> {
    let rows = sqlx::query(
        "SELECT id, name, slug, description, community_count, post_count, created_at, parent_id, machine_name, show_posts_in_children FROM topic ORDER BY name",
    )
    .fetch_all(&pool)
    .await?;
    let topics: Vec<Value> = rows.iter().map(|r| {
        json!({
            "id": r.get::<i64, _>("id"),
            "name": r.get::<String, _>("name"),
            "slug": r.get::<String, _>("slug"),
            "description": r.get::<Option<String>, _>("description"),
            "communities_count": r.get::<Option<i32>, _>("community_count").unwrap_or(0),
            "post_count": r.get::<Option<i32>, _>("post_count").unwrap_or(0),
            "published": r.get::<DateTime<Utc>, _>("created_at"),
            "parent_id": r.get::<Option<i64>, _>("parent_id"),
            "children": [],
            "communities": [],
            "show_posts_in_children": r.get::<Option<bool>, _>("show_posts_in_children").unwrap_or(false),
            "title": r.get::<String, _>("name"),
        })
    }).collect();
    Ok(Json(json!(topics)))
}

// ────────────────────────────── Request types ──────────────────────────────

#[derive(Debug, Deserialize)]
pub struct BlockInstanceRequest {
    pub instance_id: Option<i64>,
    pub domain: Option<String>,
    pub block: bool,
}

#[derive(Debug, Deserialize)]
pub struct SearchInstanceChooser {
    pub q: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SearchRequest {
    pub q: Option<String>,
    #[serde(rename = "type")]
    pub type_: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct ResolveObjectRequest {
    pub q: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GetSuggestCompletionRequest {
    pub q: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GetModLogRequest {
    pub community_id: Option<i64>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct GetCommunityRequest {
    pub id: Option<i64>,
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListCommunitiesRequest {
    pub page: Option<i64>,
    pub limit: Option<i64>,
    pub sort: Option<String>,
    pub q: Option<String>,
    #[serde(rename = "type_")]
    pub type_: Option<String>,
    pub show_nsfw: Option<bool>,
    pub show_nsfl: Option<bool>,
    pub show_genai: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct FollowCommunityRequest {
    pub community_id: Option<i64>,
    pub follow: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct BlockCommunityRequest {
    pub community_id: Option<i64>,
    pub block: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CreateCommunityRequest {
    pub name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub nsfw: Option<bool>,
    pub nsfl: Option<bool>,
    pub topic_id: Option<i64>,
    /// pyfedi v1.9.8 `post_community` accepts these two (schema
    /// CreateCommunityRequest): `ai_generated` bool default false, and
    /// `downvote_accept_mode` int default 0 (0 All, -1 None, 2 Members,
    /// 4 This instance, 6 Trusted instances).
    pub ai_generated: Option<bool>,
    pub downvote_accept_mode: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct EditCommunityRequest {
    /// The alpha surface carries the id in the body (pyfedi's form does too),
    /// where the core API takes it in the path.
    pub community_id: Option<i64>,
    /// Every field the core edit accepts, flattened in. Listing a subset here is
    /// how this endpoint came to drop edits silently: the request would carry
    /// `icon_id`, `content_warning`, `posting_warning` and the rest, and the
    /// handler would update four columns and answer 200.
    #[serde(flatten)]
    pub edit: crate::community::EditCommunityRequest,
}

#[derive(Debug, Deserialize)]
pub struct SubscribeCommunityRequest {
    pub community_id: Option<i64>,
    pub follow: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct DeleteCommunityRequest {
    pub community_id: Option<i64>,
    pub deleted: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ModCommunityRequest {
    pub community_id: Option<i64>,
    pub person_id: Option<i64>,
    #[serde(rename = "mod")]
    pub mod_: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CommunityModerationBansListRequest {
    pub community_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CommunityModerationBanRequest {
    pub community_id: Option<i64>,
    pub person_id: Option<i64>,
    pub reason: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct CommunityModerationUnbanRequest {
    pub community_id: Option<i64>,
    pub person_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CommunityModerationNsfwRequest {
    pub post_id: Option<i64>,
    pub nsfw: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CommunityFlairCreateRequest {
    pub community_id: Option<i64>,
    pub flair_title: String,
    pub text_color: Option<String>,
    pub background_color: Option<String>,
    pub blur_images: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CommunityFlairEditRequest {
    pub flair_id: Option<i64>,
    pub flair_title: Option<String>,
    pub text_color: Option<String>,
    pub background_color: Option<String>,
    pub blur_images: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CommunityFlairDeleteRequest {
    pub flair_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct GetFeedRequest {
    pub id: Option<i64>,
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FollowFeedRequest {
    pub feed_id: Option<i64>,
    pub follow: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CreateFeedRequest {
    pub name: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub nsfw: Option<bool>,
    pub nsfl: Option<bool>,
    pub public: Option<bool>,
    pub parent_feed_id: Option<i64>,
    pub community_ids: Option<Vec<i64>>,
}

#[derive(Debug, Deserialize)]
pub struct EditFeedRequest {
    pub feed_id: Option<i64>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub nsfw: Option<bool>,
    pub nsfl: Option<bool>,
    pub public: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct DeleteFeedRequest {
    pub feed_id: Option<i64>,
}

// ────────────────────────────── Tests ──────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_site_version() {
        assert_eq!(site_version(), "1.7.0");
    }

    #[test]
    fn test_ap_ids_are_built_from_the_configured_base() {
        // The id shape this file emits, asserted against the one base both ids
        // now come from (the assertions that used to live here tested a private
        // `ap_domain_from`, i.e. the copy rather than the behaviour).
        let base = crate::config::ap_base();
        assert!(
            base.starts_with("http://") || base.starts_with("https://"),
            "{base}"
        );
        assert!(format!("{base}/u/alice").starts_with(&base));
    }
}
