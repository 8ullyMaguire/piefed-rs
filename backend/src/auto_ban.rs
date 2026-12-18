//! Auto-ban — pyfedi **v1.9.0**, `/admin/users/auto_ban`.
//!
//! Spec: `app/activitypub/routes.py:1712-1742` (where a ban is accepted),
//! `app/activitypub/routes.py:1952-1958` (where a reversal is offered),
//! `app/admin/routes.py:2848-2868` and `app/admin/util.py:439` (the form and its
//! translation to instance ids), `app/templates/admin/users_auto_ban.html`.
//!
//! # The rule
//!
//! An admin follows a list of instances. When one of them bans somebody **who is not
//! one of its own users** — which upstream calls "a remote admin banning a user of a
//! different instance from their site" — this instance normally takes no local action,
//! because one instance's moderation is not another's. An admin who follows that
//! instance is saying: *its judgement is my judgement, when the reason says the things
//! I care about*.
//!
//! * **No keywords configured → every ban from a followed instance is accepted.** A
//!   keyword list that accepts nothing is indistinguishable from an empty follow list
//!   and would be a switch that silently does nothing.
//! * **Keywords are matched as substrings of the lowercased reason, one per line.**
//!   Upstream: `if kw.strip() != '' and kw.strip() in reason.lower()`. A blank line is
//!   not a keyword that matches everything.
//! * **A ban accepted this way is recorded in `instance_ban`** — the marker that lets
//!   the instance's later `Undo` reverse exactly the ban it caused, and nothing else.
//!
//! # Storage
//!
//! Upstream keeps both values in its key/value `settings` table via `set_setting`
//! (`auto_ban_instances` a JSON array of instance ids, `auto_ban_instances_keywords` a
//! newline-separated string). This port's `settings` is one wide row, so the same two
//! values live in `settings.auto_ban_instances` (JSONB array) and
//! `settings.auto_ban_instances_keywords` (TEXT) — same values, same shapes to the
//! reader, a different place to keep them.

use axum::{
    extract::State,
    routing::get,
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::error::AppResult;

/// The settings row, as the two auto-ban fields. `settings` is a singleton here —
/// `id = 1` for a database with one row, so every read is `ORDER BY id LIMIT 1`.
pub async fn config(pool: &PgPool) -> AppResult<(Vec<i64>, String)> {
    let row: Option<(Option<Value>, Option<String>)> = sqlx::query_as(
        "SELECT auto_ban_instances, auto_ban_instances_keywords FROM settings ORDER BY id LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    let Some((instances, keywords)) = row else {
        return Ok((Vec::new(), String::new()));
    };
    let ids = instances
        .and_then(|value| value.as_array().cloned())
        .map(|values| values.iter().filter_map(|v| v.as_i64()).collect())
        .unwrap_or_default();
    Ok((ids, keywords.unwrap_or_default()))
}

/// Whether a ban from `blocker_instance_id`, with `reason`, is one this instance adopts.
pub async fn accepts(
    pool: &PgPool,
    blocker_instance_id: i64,
    reason: Option<&str>,
) -> AppResult<bool> {
    let (instances, keywords) = config(pool).await?;
    if !instances.contains(&blocker_instance_id) {
        return Ok(false);
    }
    if keywords.trim().is_empty() {
        // Upstream: "if no keywords specified, accept all bans".
        return Ok(true);
    }
    let reason = reason.unwrap_or("").to_lowercase();
    Ok(keywords
        .lines()
        .map(str::trim)
        .filter(|kw| !kw.is_empty())
        .any(|kw| reason.contains(&kw.to_lowercase())))
}

/// Apply an accepted ban: the local ban, then the marker that a later `Undo` looks for.
///
/// Split from `accepts` because upstream's order is load-bearing for the reversal —
/// the marker is written only when this instance was not already banned, so an `Undo`
/// can never lift a ban that predated the instance's decision.
pub async fn apply(
    pool: &PgPool,
    user_id: i64,
    blocker_instance_id: i64,
    banned_until: Option<DateTime<Utc>>,
    already_banned: bool,
) -> AppResult<bool> {
    if already_banned {
        // Upstream: `if not already_banned: blocked.banned = True`, and the marker is
        // written under the same condition. A pre-existing ban is somebody's earlier
        // decision and this activity does not get to claim it.
        return Ok(false);
    }
    sqlx::query("UPDATE \"user\" SET banned = TRUE, banned_until = COALESCE($2, banned_until) WHERE id = $1")
        .bind(user_id)
        .bind(banned_until)
        .execute(pool)
        .await?;
    sqlx::query(
        r#"
        INSERT INTO instance_ban (user_id, instance_id, banned_until, auto_ban)
        VALUES ($1, $2, $3, TRUE)
        ON CONFLICT (user_id, instance_id) DO UPDATE
            SET banned_until = EXCLUDED.banned_until, auto_ban = TRUE
        "#,
    )
    .bind(user_id)
    .bind(blocker_instance_id)
    .bind(banned_until)
    .execute(pool)
    .await?;
    Ok(true)
}

/// The reversal half (`app/activitypub/routes.py:1952-1958`): an `Undo` from the
/// instance whose ban was adopted removes the marker and lifts the ban — but only if
/// the marker is there, which is what makes `auto_ban_instances` reversible at all.
///
/// Returns `true` when a marker was removed and the user was unbanned.
pub async fn reverse(pool: &PgPool, user_id: i64, blocker_instance_id: i64) -> AppResult<bool> {
    // pyfedi v1.9.8: only an auto-ban marker is reversible; a manual ban's
    // instance_ban row (auto_ban NULL/false) is not a marker this Undo may remove.
    let removed = sqlx::query(
        "DELETE FROM instance_ban WHERE user_id = $1 AND instance_id = $2 AND auto_ban = TRUE",
    )
    .bind(user_id)
    .bind(blocker_instance_id)
    .execute(pool)
    .await?
    .rows_affected();
    if removed == 0 {
        return Ok(false);
    }
    sqlx::query("UPDATE \"user\" SET banned = FALSE, banned_until = NULL WHERE id = $1")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// HTTP — GET/POST /api/admin/users/auto_ban
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct AutoBanConfigResponse {
    /// The domains the form shows, one per line — the same shape the textarea takes.
    pub instances: String,
    pub keywords: String,
    pub instance_ids: Vec<i64>,
}

#[derive(Debug, Deserialize)]
pub struct AutoBanConfigRequest {
    /// Instance domains, one per line (`AutoBanForm.instances`).
    #[serde(default)]
    pub instances: String,
    /// Keywords, one per line (`AutoBanForm.keywords`).
    #[serde(default)]
    pub keywords: String,
}

pub fn router() -> axum::Router<PgPool> {
    axum::Router::new().route("/users/auto_ban", get(get_auto_ban).post(set_auto_ban))
}

/// `get_mass_ban_ids()` as auto-ban uses it (`app/admin/util.py:439`): the domains in the
/// textarea that this instance actually holds rows for, as ids.
async fn instance_ids_for(pool: &PgPool, domains: &str) -> AppResult<Vec<i64>> {
    let wanted: Vec<String> = domains
        .lines()
        .map(|l| l.trim().to_lowercase())
        .filter(|l| !l.is_empty())
        .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_scalar(
        "SELECT id FROM instance WHERE LOWER(domain) = ANY($1) ORDER BY domain",
    )
    .bind(&wanted)
    .fetch_all(pool)
    .await?)
}

pub async fn get_auto_ban(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<Value>> {
    crate::admin::require_admin(&pool, auth.user_id).await?;
    let (ids, keywords) = config(&pool).await?;
    let domains: Vec<String> = if ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_scalar("SELECT domain FROM instance WHERE id = ANY($1) ORDER BY domain")
            .bind(&ids)
            .fetch_all(&pool)
            .await?
    };
    Ok(Json(json!(AutoBanConfigResponse {
        instances: domains.join("\n"),
        keywords,
        instance_ids: ids,
    })))
}

/// `admin_users_auto_ban` POST: `set_setting('auto_ban_instances', ids)` and
/// `set_setting('auto_ban_instances_keywords', lowercased textarea)`.
pub async fn set_auto_ban(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<AutoBanConfigRequest>,
) -> AppResult<Json<Value>> {
    crate::admin::require_admin(&pool, auth.user_id).await?;
    let ids = instance_ids_for(&pool, &req.instances.to_lowercase()).await?;
    let keywords = req.keywords.to_lowercase();

    let updated = sqlx::query(
        "UPDATE settings SET auto_ban_instances = $1, auto_ban_instances_keywords = $2",
    )
    .bind(serde_json::json!(ids))
    .bind(&keywords)
    .execute(&pool)
    .await?
    .rows_affected();
    if updated == 0 {
        // No settings row at all: create the singleton with these two values and the
        // defaults every other column already carries.
        sqlx::query(
            "INSERT INTO settings (auto_ban_instances, auto_ban_instances_keywords) VALUES ($1, $2)",
        )
        .bind(serde_json::json!(ids))
        .bind(&keywords)
        .execute(&pool)
        .await?;
    }

    let domains: Vec<String> = if ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query_scalar("SELECT domain FROM instance WHERE id = ANY($1) ORDER BY domain")
            .bind(&ids)
            .fetch_all(&pool)
            .await?
    };
    Ok(Json(json!(AutoBanConfigResponse {
        instances: domains.join("\n"),
        keywords,
        instance_ids: ids,
    })))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    /// The keyword rule, isolated from the database: upstream's
    /// `if kw.strip() != '' and kw.strip() in reason.lower()`.
    fn matches(keywords: &str, reason: &str) -> bool {
        if keywords.trim().is_empty() {
            return true;
        }
        let reason = reason.to_lowercase();
        keywords
            .lines()
            .map(str::trim)
            .filter(|kw| !kw.is_empty())
            .any(|kw| reason.contains(&kw.to_lowercase()))
    }

    #[test]
    fn an_empty_keyword_list_accepts_every_ban() {
        assert!(matches("", "spam"));
        assert!(matches("   \n\n ", "anything at all"));
    }

    #[test]
    fn a_keyword_matches_as_a_substring_of_the_lowercased_reason() {
        assert!(matches("spam", "Posting SPAM links"));
        assert!(matches("spam\nhate", "repeated hate speech"));
        assert!(!matches("spam", "off-topic posting"));
    }

    #[test]
    fn a_blank_line_is_not_a_keyword_that_matches_everything() {
        // Upstream's first test is `get_setting('auto_ban_instances_keywords', '').strip()
        // == ''`, so a textarea holding only newlines IS an empty keyword list and accepts
        // every ban — that arm is upstream's, not a bug here.
        assert!(matches("\n", "off-topic"));
        assert!(matches("  \n \n", "off-topic"));
        // The `kw.strip() != ''` filter is what stops a trailing newline inside an
        // otherwise non-empty list from matching reasons nobody asked about.
        assert!(!matches("spam\n\n", "off-topic"));
        assert!(matches("spam\n\n", "this is spam"));
    }
}
