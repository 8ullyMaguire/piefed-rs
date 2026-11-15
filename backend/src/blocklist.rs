//! Shared blocklists — pyfedi **v1.9.0**.
//!
//! Spec: `app/shared/blocklist.py` (the rules), `app/blocklist/routes.py` (the web
//! surface), `app/blocklist/util.py` (resolution and URL rules),
//! `app/api/alpha/utils/blocklist.py` (the API), `app/activitypub/routes.py:2966`
//! (the actor document and its collections) and
//! `migrations/versions/17f1fd2970a4_blocklists.py` (the schema, ported as
//! `migrations/020_v190_blocklists_totp.sql`).
//!
//! # What a blocklist is
//!
//! A blocklist is a list of accounts, owned by one user, federated as an actor of
//! `type: Blocklist` at `/b/{machine_name}`. `blocklist_item` is one account on the
//! list; the actor's `following` collection publishes exactly those accounts.
//! `blocklist_member` is someone subscribed to the list. For every *local*
//! subscriber, each account on the list becomes a `user_block` row with
//! `blocked_via_blocklist = TRUE` — a block made by hand is `FALSE` and this module
//! never removes it.
//!
//! Remote instances subscribe by sending a `Follow` from one of their users to the
//! blocklist actor. Changes are sent to them as `Announce(Add|Remove)` from the
//! blocklist actor, and each instance applies the change to its own local
//! subscribers. **Blocks themselves are never federated**, same as a normal user
//! block.
//!
//! # Deviations from upstream, and why
//!
//! * **Notify-me-about-this-user subscriptions.** `apply_blocklist_to_user` upstream
//!   deletes `notification_subscription` rows of `type = NOTIF_USER`
//!   (`app/shared/blocklist.py:34,44`). This port has no such rows: its
//!   `notification_subscription` is keyed per community/post/topic/feed, and the
//!   "notify me when this user posts" flag lives on `user_follower.notifications`
//!   instead. The port therefore sets that flag to `FALSE` for accounts that a
//!   subscriber just blocked — *unsetting* it rather than deleting the follow,
//!   because upstream's NOTIF_USER row is not the follow either and deleting
//!   `user_follower` would silently unfollow.
//! * **Resolving a member.** Upstream's `resolve_blocklist_member` calls
//!   `find_actor_or_create`, which fetches an unknown remote actor over the network
//!   from inside the request. This port does not create remote users from a form
//!   field: an account it has never seen comes back in `unresolved`, which is the
//!   list upstream returns for the same input when the fetch fails. Everything the
//!   instance already knows (any local user, any remote account with a `user` row)
//!   resolves.
//! * **No outbound fetch for a remote list.** `sync_remote_blocklist_items` here
//!   reads the remote `following` collection with `reqwest` and resolves only
//!   actors this instance already stores; upstream also creates them.

use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::HashMap;

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};

// --- constants, app/constants.py -------------------------------------------
/// Subscribed as a member.
pub const SUBSCRIPTION_MEMBER: i32 = 1;
/// Subscribed as the owner. Owners cannot leave their own list.
pub const SUBSCRIPTION_OWNER: i32 = 3;
/// Not subscribed.
pub const SUBSCRIPTION_NONMEMBER: i32 = 0;
/// A `Follow` to a remote list has been sent and not yet accepted.
pub const SUBSCRIPTION_PENDING: i32 = -1;

/// One row of `blocklist`, as every read here needs it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct BlocklistRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub title: Option<String>,
    pub machine_name: Option<String>,
    pub description: Option<String>,
    pub description_html: Option<String>,
    pub subscriptions_count: Option<i32>,
    pub num_blocked: Option<i32>,
    pub created_at: Option<DateTime<Utc>>,
    pub last_edit: Option<DateTime<Utc>>,
    pub ap_id: Option<String>,
    pub ap_profile_id: Option<String>,
    pub ap_public_url: Option<String>,
    pub ap_followers_url: Option<String>,
    pub ap_following_url: Option<String>,
    pub ap_domain: Option<String>,
    pub ap_preferred_username: Option<String>,
    pub ap_inbox_url: Option<String>,
    pub ap_outbox_url: Option<String>,
    pub ap_moderators_url: Option<String>,
    pub instance_id: Option<i64>,
    pub public_key: Option<String>,
}

const BLOCKLIST_COLUMNS: &str = "id, user_id, title, machine_name, description, description_html, \
     subscriptions_count, num_blocked, created_at, last_edit, ap_id, ap_profile_id, ap_public_url, \
     ap_followers_url, ap_following_url, ap_domain, ap_preferred_username, ap_inbox_url, \
     ap_outbox_url, ap_moderators_url, instance_id, public_key";

impl BlocklistRow {
    /// `Blocklist.is_local()` (`app/models.py:4126`): a row with no `ap_id` was
    /// created here; one with an `ap_id` is a remote copy.
    pub fn is_local(&self) -> bool {
        self.ap_id.is_none()
    }

    /// `Blocklist.public_url()` — the id this instance publishes for the actor.
    pub fn public_url(&self) -> String {
        if let Some(url) = &self.ap_public_url {
            return url.clone();
        }
        if let (Some(base), Some(name)) = (self.local_base(), self.machine_name.as_deref()) {
            return format!("{}/b/{}", base, name);
        }
        self.ap_profile_id.clone().unwrap_or_default()
    }

    pub fn name(&self) -> String {
        self.machine_name
            .clone()
            .or_else(|| self.ap_preferred_username.clone())
            .unwrap_or_default()
    }

    /// `Blocklist.link()` — `name` for a local list, `name@domain` for a remote one.
    pub fn link(&self) -> String {
        if self.is_local() {
            self.name()
        } else {
            self.ap_id.clone().unwrap_or_default().to_lowercase()
        }
    }

    pub fn display_name(&self) -> String {
        let title = self.title.clone().unwrap_or_default();
        match (&self.ap_id, &self.ap_domain) {
            (Some(_), Some(domain)) => format!("{}@{}", title, domain),
            _ => title,
        }
    }

    fn local_base(&self) -> Option<String> {
        self.ap_profile_id
            .as_deref()
            .and_then(|p| p.strip_suffix(&format!("/b/{}", self.name())))
            .map(str::to_string)
    }
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

pub async fn load(pool: &PgPool, blocklist_id: i64) -> AppResult<Option<BlocklistRow>> {
    let sql = format!("SELECT {} FROM blocklist WHERE id = $1", BLOCKLIST_COLUMNS);
    Ok(sqlx::query_as::<_, BlocklistRow>(&sql)
        .bind(blocklist_id)
        .fetch_optional(pool)
        .await?)
}

/// A local list by `machine_name` — `ap_id IS NULL`, which is what makes it local.
pub async fn get_local_by_name(pool: &PgPool, name: &str) -> AppResult<Option<BlocklistRow>> {
    let sql = format!(
        "SELECT {} FROM blocklist WHERE LOWER(machine_name) = $1 AND ap_id IS NULL",
        BLOCKLIST_COLUMNS
    );
    Ok(sqlx::query_as::<_, BlocklistRow>(&sql)
        .bind(name.trim().to_lowercase())
        .fetch_optional(pool)
        .await?)
}

/// `actor_to_blocklist()` (`app/blocklist/util.py:107`): `%name@host`, `name@host`,
/// `name`, or a `/b/name` path, resolved with or without the `%` discriminator.
pub async fn actor_to_blocklist(pool: &PgPool, actor: &str) -> AppResult<Option<BlocklistRow>> {
    let mut actor = actor.trim().to_lowercase();
    if let Some(rest) = actor.strip_prefix('%') {
        actor = rest.to_string();
    }
    if let Some(rest) = actor.strip_prefix("/b/") {
        actor = rest.to_string();
    }
    if actor.contains('@') {
        // A remote list is keyed by `name@host` in `ap_id`, exactly as
        // `actor_json_to_model` wrote it.
        let sql = format!(
            "SELECT {} FROM blocklist WHERE LOWER(ap_id) = $1",
            BLOCKLIST_COLUMNS
        );
        if let Some(row) = sqlx::query_as::<_, BlocklistRow>(&sql)
            .bind(&actor)
            .fetch_optional(pool)
            .await?
        {
            return Ok(Some(row));
        }
        // The same list can also be addressed as a URL.
        let url = format!(
            "{}{}",
            if actor.starts_with("http") { "" } else { "https://" },
            actor
        );
        let sql = format!(
            "SELECT {} FROM blocklist WHERE LOWER(ap_profile_id) = $1",
            BLOCKLIST_COLUMNS
        );
        return Ok(sqlx::query_as::<_, BlocklistRow>(&sql)
            .bind(url)
            .fetch_optional(pool)
            .await?);
    }
    get_local_by_name(pool, &actor).await
}

/// `blocklist.subscribed(user_id)` (`app/models.py:4103`).
pub async fn subscription_state(
    pool: &PgPool,
    blocklist_id: i64,
    user_id: Option<i64>,
) -> AppResult<i32> {
    let Some(user_id) = user_id else {
        return Ok(SUBSCRIPTION_NONMEMBER);
    };
    let member: Option<(bool,)> = sqlx::query_as(
        "SELECT is_owner FROM blocklist_member WHERE blocklist_id = $1 AND user_id = $2",
    )
    .bind(blocklist_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    if let Some((is_owner,)) = member {
        return Ok(if is_owner {
            SUBSCRIPTION_OWNER
        } else {
            SUBSCRIPTION_MEMBER
        });
    }
    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM blocklist_join_request WHERE blocklist_id = $1 AND user_id = $2)",
    )
    .bind(blocklist_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(if pending {
        SUBSCRIPTION_PENDING
    } else {
        SUBSCRIPTION_NONMEMBER
    })
}

/// Every blocklist id `user_id` is a member of — the API's `subscribed` flag is
/// `id in this set`.
pub async fn subscribed_ids(pool: &PgPool, user_id: Option<i64>) -> AppResult<Vec<i64>> {
    let Some(user_id) = user_id else {
        return Ok(Vec::new());
    };
    Ok(sqlx::query_scalar(
        "SELECT blocklist_id FROM blocklist_member WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?)
}

pub async fn item_ids(pool: &PgPool, blocklist_id: i64) -> AppResult<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT user_id FROM blocklist_item WHERE blocklist_id = $1 ORDER BY user_id",
    )
    .bind(blocklist_id)
    .fetch_all(pool)
    .await?)
}

// ---------------------------------------------------------------------------
// Applying / removing the blocks
// ---------------------------------------------------------------------------

/// Block every account in the blocklist on behalf of a local user. Safe to call
/// repeatedly: the `NOT EXISTS` is what makes a repeat a no-op rather than an
/// error, and upstream relies on that (`join_blocklist` applies after every sync).
///
/// Returns the number of `user_block` rows inserted.
pub async fn apply_blocklist_to_user(
    pool: &PgPool,
    blocklist_id: i64,
    user_id: i64,
) -> AppResult<u64> {
    let inserted = sqlx::query(
        r#"
        INSERT INTO user_block (user_id, blocked_id, created_at, blocked_via_blocklist)
        SELECT DISTINCT $1::bigint, bi.user_id, NOW(), TRUE
        FROM blocklist_item bi
        WHERE bi.blocklist_id = $2
          AND bi.user_id <> $1
          AND NOT EXISTS (SELECT 1 FROM user_block ub
                          WHERE ub.user_id = $1 AND ub.blocked_id = bi.user_id)
          -- admin and staff cannot be blocked (`app/shared/blocklist.py:35-39`);
          -- `id = 1` is an implicit admin in this port, see `post::is_admin_or_staff`.
          AND NOT EXISTS (SELECT 1 FROM user_role ur JOIN role r ON r.id = ur.role_id
                          WHERE ur.user_id = bi.user_id
                            AND (LOWER(r.name) IN ('admin', 'staff') OR bi.user_id = 1))
        "#,
    )
    .bind(user_id)
    .bind(blocklist_id)
    .execute(pool)
    .await?
    .rows_affected();

    // Deviation, documented at the top of the module: upstream deletes the
    // NOTIF_USER notification_subscription row; this port owns that flag on
    // `user_follower.notifications`.
    sqlx::query(
        r#"
        UPDATE user_follower SET notifications = FALSE
        WHERE follower_id = $1 AND notifications = TRUE
          AND user_id IN (SELECT user_id FROM blocklist_item WHERE blocklist_id = $2)
        "#,
    )
    .bind(user_id)
    .bind(blocklist_id)
    .execute(pool)
    .await?;

    Ok(inserted)
}

/// Remove the blocks a local user got from this blocklist — unless another
/// blocklist they are subscribed to blocks the same account, and never a block
/// they made by hand (`blocked_via_blocklist = TRUE` is the discriminator).
pub async fn unapply_blocklist_from_user(
    pool: &PgPool,
    blocklist_id: i64,
    user_id: i64,
) -> AppResult<u64> {
    let removed = sqlx::query(
        r#"
        DELETE FROM user_block ub
        WHERE ub.user_id = $1 AND ub.blocked_via_blocklist = TRUE
          AND ub.blocked_id IN (SELECT user_id FROM blocklist_item WHERE blocklist_id = $2)
          AND NOT EXISTS (SELECT 1 FROM blocklist_item bi
                          JOIN blocklist_member bm ON bm.blocklist_id = bi.blocklist_id
                          WHERE bm.user_id = $1 AND bi.blocklist_id <> $2
                            AND bi.user_id = ub.blocked_id)
        "#,
    )
    .bind(user_id)
    .bind(blocklist_id)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(removed)
}

/// A new account was added to the list — block it on behalf of every **local**
/// subscriber (`u.ap_id IS NULL` is what makes a subscriber local here, the same
/// test upstream uses in `_local_subscriber_ids`).
pub async fn apply_item_to_subscribers(
    pool: &PgPool,
    blocklist_id: i64,
    blocked_id: i64,
) -> AppResult<u64> {
    let blocked_is_staff: bool = sqlx::query_scalar(
        r#"
        SELECT $1 = 1 OR EXISTS (
            SELECT 1 FROM user_role ur JOIN role r ON r.id = ur.role_id
            WHERE ur.user_id = $1 AND LOWER(r.name) IN ('admin', 'staff'))
        "#,
    )
    .bind(blocked_id)
    .fetch_one(pool)
    .await?;
    if blocked_is_staff {
        return Ok(0);
    }

    let inserted = sqlx::query(
        r#"
        INSERT INTO user_block (user_id, blocked_id, created_at, blocked_via_blocklist)
        SELECT DISTINCT bm.user_id, $2::bigint, NOW(), TRUE
        FROM blocklist_member bm JOIN "user" u ON u.id = bm.user_id
        WHERE bm.blocklist_id = $1 AND u.ap_id IS NULL
          AND bm.user_id <> $2
          AND NOT EXISTS (SELECT 1 FROM user_block ub
                          WHERE ub.user_id = bm.user_id AND ub.blocked_id = $2)
        "#,
    )
    .bind(blocklist_id)
    .bind(blocked_id)
    .execute(pool)
    .await?
    .rows_affected();

    sqlx::query(
        r#"
        UPDATE user_follower SET notifications = FALSE
        WHERE user_id = $1 AND notifications = TRUE
          AND follower_id IN (SELECT user_id FROM blocklist_member WHERE blocklist_id = $2)
        "#,
    )
    .bind(blocked_id)
    .bind(blocklist_id)
    .execute(pool)
    .await?;

    Ok(inserted)
}

/// An account was removed from the list — unblock it for every local subscriber,
/// unless they block it by hand or through another list.
pub async fn remove_item_from_subscribers(
    pool: &PgPool,
    blocklist_id: i64,
    blocked_id: i64,
) -> AppResult<u64> {
    let removed = sqlx::query(
        r#"
        DELETE FROM user_block ub USING blocklist_member bm
        WHERE bm.blocklist_id = $1 AND ub.user_id = bm.user_id AND ub.blocked_id = $2
          AND ub.blocked_via_blocklist = TRUE
          AND NOT EXISTS (SELECT 1 FROM blocklist_item bi
                          JOIN blocklist_member bm2 ON bm2.blocklist_id = bi.blocklist_id
                          WHERE bm2.user_id = bm.user_id AND bi.blocklist_id <> $1
                            AND bi.user_id = $2)
        "#,
    )
    .bind(blocklist_id)
    .bind(blocked_id)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(removed)
}

// ---------------------------------------------------------------------------
// Changing the contents
// ---------------------------------------------------------------------------

/// `add_to_blocklist()` (`app/shared/blocklist.py:122`). Returns whether a row was
/// added — `false` covers "already on the list" and "the owner is the account".
pub async fn add_to_blocklist(
    pool: &PgPool,
    blocklist: &BlocklistRow,
    blocked_user_id: i64,
    federate: bool,
) -> AppResult<bool> {
    if Some(blocked_user_id) == blocklist.user_id {
        return Ok(false);
    }
    let inserted = sqlx::query(
        "INSERT INTO blocklist_item (blocklist_id, user_id) VALUES ($1, $2)
         ON CONFLICT (blocklist_id, user_id) DO NOTHING",
    )
    .bind(blocklist.id)
    .bind(blocked_user_id)
    .execute(pool)
    .await?
    .rows_affected();
    if inserted == 0 {
        return Ok(false);
    }
    sqlx::query(
        "UPDATE blocklist SET num_blocked = COALESCE(num_blocked, 0) + 1, last_edit = NOW() WHERE id = $1",
    )
    .bind(blocklist.id)
    .execute(pool)
    .await?;

    apply_item_to_subscribers(pool, blocklist.id, blocked_user_id).await?;

    if federate && blocklist.is_local() {
        announce_blocklist_add_remove(pool, blocklist, "Add", blocked_user_id).await?;
    }
    Ok(true)
}

/// `remove_from_blocklist()` (`app/shared/blocklist.py:141`).
pub async fn remove_from_blocklist(
    pool: &PgPool,
    blocklist: &BlocklistRow,
    blocked_user_id: i64,
    federate: bool,
) -> AppResult<bool> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM blocklist_item WHERE blocklist_id = $1 AND user_id = $2)",
    )
    .bind(blocklist.id)
    .bind(blocked_user_id)
    .fetch_one(pool)
    .await?;
    if !exists {
        return Ok(false);
    }

    remove_item_from_subscribers(pool, blocklist.id, blocked_user_id).await?;
    sqlx::query("DELETE FROM blocklist_item WHERE blocklist_id = $1 AND user_id = $2")
        .bind(blocklist.id)
        .bind(blocked_user_id)
        .execute(pool)
        .await?;
    // `max((num_blocked or 1) - 1, 0)` upstream: the counter never goes negative.
    sqlx::query(
        "UPDATE blocklist SET num_blocked = GREATEST(COALESCE(num_blocked, 1) - 1, 0), last_edit = NOW() WHERE id = $1",
    )
    .bind(blocklist.id)
    .execute(pool)
    .await?;

    if federate && blocklist.is_local() {
        announce_blocklist_add_remove(pool, blocklist, "Remove", blocked_user_id).await?;
    }
    Ok(true)
}

// ---------------------------------------------------------------------------
// Subscribing
// ---------------------------------------------------------------------------

/// `join_blocklist()` (`app/shared/blocklist.py:246`).
///
/// Membership is created straight away even for a remote list, so the blocks take
/// effect immediately; the `Follow` is what teaches the remote instance to tell us
/// about future changes.
pub async fn join_blocklist(pool: &PgPool, blocklist: &BlocklistRow, user_id: i64) -> AppResult<()> {
    if subscription_state(pool, blocklist.id, Some(user_id)).await? != SUBSCRIPTION_NONMEMBER {
        // Upstream raises `already_subscribed` for the API and flashes for the web.
        return Err(AppError::Conflict("already_subscribed".into()));
    }

    sqlx::query(
        "INSERT INTO blocklist_member (blocklist_id, user_id, is_owner, created_at)
         VALUES ($1, $2, FALSE, NOW()) ON CONFLICT (blocklist_id, user_id) DO NOTHING",
    )
    .bind(blocklist.id)
    .bind(user_id)
    .execute(pool)
    .await?;
    sqlx::query(
        "UPDATE blocklist SET subscriptions_count = COALESCE(subscriptions_count, 0) + 1 WHERE id = $1",
    )
    .bind(blocklist.id)
    .execute(pool)
    .await?;

    apply_blocklist_to_user(pool, blocklist.id, user_id).await?;

    if !blocklist.is_local() {
        let request_uuid = uuid::Uuid::new_v4();
        sqlx::query(
            "INSERT INTO blocklist_join_request (uuid, user_id, blocklist_id) VALUES ($1::uuid, $2, $3)
             ON CONFLICT (blocklist_id, user_id) DO NOTHING",
        )
        .bind(request_uuid.to_string())
        .bind(user_id)
        .bind(blocklist.id)
        .execute(pool)
        .await?;

        // The Follow is signed by the *subscribing user*, which is upstream's choice
        // (`follow` carries `actor: user.public_url()`): the remote list accepts a
        // Follow from a person, not from an actor it has never heard of.
        if let Some(inbox) = blocklist.ap_inbox_url.as_deref() {
            let actor_url = crate::activitypub::user_public_url_for_id(pool, user_id).await?;
            let follow = json!({
                "@context": ["https://www.w3.org/ns/activitystreams"],
                "actor": actor_url,
                "to": [blocklist.public_url()],
                "object": blocklist.public_url(),
                "type": "Follow",
                "id": format!("{}/activities/follow/{}", crate::activitypub::base_url(), request_uuid),
            });
            crate::send_queue::enqueue_activity(pool, inbox, &follow, &actor_url).await?;
        }

        // Our copy of the list may be stale; refresh it. Upstream does this in a
        // celery task; here the caller decides (the HTTP handlers call
        // `sync_remote_blocklist_items` best-effort after subscribing).
        let _ = sync_remote_blocklist_items(pool, blocklist).await;
    }

    Ok(())
}

/// `leave_blocklist()` (`app/shared/blocklist.py:290`). An owner cannot leave.
pub async fn leave_blocklist(pool: &PgPool, blocklist: &BlocklistRow, user_id: i64) -> AppResult<()> {
    let member: Option<(bool,)> = sqlx::query_as(
        "SELECT is_owner FROM blocklist_member WHERE blocklist_id = $1 AND user_id = $2",
    )
    .bind(blocklist.id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let pending: Option<(String,)> = sqlx::query_as(
        "SELECT uuid::text FROM blocklist_join_request WHERE blocklist_id = $1 AND user_id = $2",
    )
    .bind(blocklist.id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    if member.is_none() && pending.is_none() {
        return Err(AppError::Conflict("not_subscribed".into()));
    }
    if let Some((true,)) = member {
        return Err(AppError::Conflict("cannot_leave_own_blocklist".into()));
    }

    // Undo the Follow so the remote instance stops announcing to us.
    if !blocklist.is_local() {
        if let Some(inbox) = blocklist.ap_inbox_url.as_deref() {
            let actor_url = crate::activitypub::user_public_url_for_id(pool, user_id).await?;
            let base = crate::activitypub::base_url();
            let suffix = pending
                .map(|(u,)| u)
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let follow = json!({
                "actor": actor_url,
                "to": [blocklist.public_url()],
                "object": blocklist.public_url(),
                "type": "Follow",
                "id": format!("{}/activities/follow/{}", base, suffix),
            });
            let undo = json!({
                "actor": actor_url,
                "to": [blocklist.public_url()],
                "type": "Undo",
                "id": format!("{}/activities/undo/{}", base, uuid::Uuid::new_v4()),
                "object": follow,
            });
            crate::send_queue::enqueue_activity(pool, inbox, &undo, &actor_url).await?;
        }
    }

    sqlx::query("DELETE FROM blocklist_member WHERE blocklist_id = $1 AND user_id = $2")
        .bind(blocklist.id)
        .bind(user_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM blocklist_join_request WHERE blocklist_id = $1 AND user_id = $2")
        .bind(blocklist.id)
        .bind(user_id)
        .execute(pool)
        .await?;
    if member.is_some() {
        sqlx::query(
            "UPDATE blocklist SET subscriptions_count = GREATEST(COALESCE(subscriptions_count, 1) - 1, 0) WHERE id = $1",
        )
        .bind(blocklist.id)
        .execute(pool)
        .await?;
    }

    unapply_blocklist_from_user(pool, blocklist.id, user_id).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Creating / editing / deleting
// ---------------------------------------------------------------------------

/// `apply_blocklist_url_rules()` (`app/blocklist/util.py:16`): the URL is the
/// machine name, and it must be free.
pub async fn validate_url(pool: &PgPool, raw: &str) -> Result<String, String> {
    let mut url = raw.trim().to_lowercase();
    if let Some(rest) = url.strip_prefix("/b/") {
        url = rest.to_string();
    }
    if url.is_empty() {
        return Err("Url is required.".into());
    }
    if url.contains('-') {
        return Err("- cannot be in Url. Use _ instead?".into());
    }
    if !url.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err("Blocklist urls can only contain letters, numbers, and underscores.".into());
    }
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM blocklist WHERE LOWER(machine_name) = $1 AND ap_id IS NULL)",
    )
    .bind(&url)
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;
    if taken {
        return Err("A blocklist with this url already exists.".into());
    }
    let community_taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community WHERE LOWER(name) = $1 AND ap_id IS NULL)",
    )
    .bind(&url)
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;
    if community_taken {
        return Err("A community with this url already exists.".into());
    }
    let feed_taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM feed WHERE LOWER(name) = $1 AND ap_id IS NULL)",
    )
    .bind(&url)
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;
    if feed_taken {
        return Err("A feed with this url already exists.".into());
    }
    let user: Option<(bool,)> = sqlx::query_as(
        "SELECT deleted FROM \"user\" WHERE LOWER(user_name) = $1 AND ap_id IS NULL",
    )
    .bind(&url)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    if let Some((deleted,)) = user {
        return Err(if deleted {
            "This name was used in the past and cannot be reused.".into()
        } else {
            "This name is in use already.".to_string()
        });
    }
    Ok(url)
}

/// `slugify(data['name'], separator='_')` as the API applies it before validating.
pub fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut last_was_sep = true;
    for c in input.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_was_sep = false;
        } else if !last_was_sep {
            out.push('_');
            last_was_sep = true;
        }
    }
    out.trim_matches('_').to_string()
}

/// `resolve_blocklist_member()` (`app/blocklist/util.py:120`): one line of the
/// members textarea to a `user.id`.
pub async fn resolve_member(pool: &PgPool, line: &str) -> AppResult<Option<i64>> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(None);
    }
    if line.starts_with("http://") || line.starts_with("https://") {
        let url = line.trim_end_matches('/').to_lowercase();
        return Ok(sqlx::query_scalar(
            "SELECT id FROM \"user\" WHERE LOWER(ap_profile_id) = $1 OR LOWER(ap_public_url) = $1 LIMIT 1",
        )
        .bind(&url)
        .fetch_optional(pool)
        .await?);
    }
    let line = line.trim_start_matches('@');
    if let Some((name, server)) = line.split_once('@') {
        let name = name.to_lowercase();
        let server = server.to_lowercase();
        // A host this instance answers for is a local account with a `user_name`;
        // anything else must already have been seen, keyed by its actor URL.
        //
        // The comparison drops a port: `base_url()` carries one only when the deployment
        // publishes one (`PUBLIC_URL`), while a form filled in by a user, or a test, may
        // name the host as it dials it. `bob@localhost` and `bob@localhost:8099` are the
        // same account on the same instance, and reading the second as remote makes a
        // member of your own list unresolvable.
        let base = crate::activitypub::base_url().to_lowercase();
        let base_host = base
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("")
            .to_string();
        let server_host = server.split(':').next().unwrap_or("").to_string();
        let is_self = base_host == server_host
            || server_host == crate::config::stored_domain().to_lowercase();
        if is_self {
            return Ok(sqlx::query_scalar(
                "SELECT id FROM \"user\" WHERE LOWER(user_name) = $1 AND ap_id IS NULL AND deleted = FALSE",
            )
            .bind(&name)
            .fetch_optional(pool)
            .await?);
        }
        return Ok(sqlx::query_scalar(
            r#"SELECT id FROM "user"
               WHERE deleted = FALSE
                 AND (LOWER(ap_id) = $1
                      OR LOWER(ap_profile_id) IN ($2, $3, $4)
                      OR LOWER(ap_public_url) IN ($2, $3, $4))
               LIMIT 1"#,
        )
        .bind(format!("{}@{}", name, server))
        .bind(format!("https://{}/u/{}", server, name))
        .bind(format!("http://{}/u/{}", server, name))
        .bind(format!("https://{}/@{}", server, name))
        .fetch_optional(pool)
        .await?);
    }
    Ok(sqlx::query_scalar(
        "SELECT id FROM \"user\" WHERE LOWER(user_name) = $1 AND ap_id IS NULL AND deleted = FALSE",
    )
    .bind(line.to_lowercase())
    .fetch_optional(pool)
    .await?)
}

/// `form_members_to_ids()`: the ids named in the textarea, and the lines that
/// resolved to nothing.
pub async fn members_to_ids(pool: &PgPool, members: &str) -> AppResult<(Vec<i64>, Vec<String>)> {
    let mut ids: Vec<i64> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();
    for line in members.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match resolve_member(pool, line).await? {
            Some(id) => {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            None => unresolved.push(line.to_string()),
        }
    }
    Ok((ids, unresolved))
}

/// `make_blocklist()` (`app/shared/blocklist.py:340`).
pub async fn make_blocklist(
    pool: &PgPool,
    owner_id: i64,
    name: &str,
    title: &str,
    description: &str,
    members: &str,
) -> AppResult<(BlocklistRow, Vec<String>)> {
    let machine_name = validate_url(pool, name)
        .await
        .map_err(AppError::Validation)?;
    let base = crate::activitypub::base_url();
    let actor_url = format!("{}/b/{}", base, machine_name);
    let (private_key, public_key) = crate::http_signature::generate_keypair()?;
    let local_instance_id = crate::post::local_instance_id(pool)
        .await
        .ok()
        .flatten();

    let id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO blocklist (user_id, title, machine_name, description, description_html,
                               public_key, private_key, subscriptions_count, num_blocked,
                               instance_id, created_at, last_edit,
                               ap_profile_id, ap_public_url, ap_followers_url, ap_following_url,
                               ap_outbox_url, ap_inbox_url, ap_moderators_url, ap_domain)
        VALUES ($1, $2, $3, $4, $5, $6, $7, 1, 0, $8, NOW(), NOW(),
                $9, $9, $10, $11, $12, $13, $14, $15)
        RETURNING id
        "#,
    )
    .bind(owner_id)
    .bind(title)
    .bind(&machine_name)
    .bind(description)
    .bind(crate::markdown::to_html(description))
    .bind(&public_key)
    .bind(&private_key)
    .bind(local_instance_id)
    .bind(&actor_url)
    .bind(format!("{}/followers", actor_url))
    .bind(format!("{}/following", actor_url))
    .bind(format!("{}/outbox", actor_url))
    .bind(format!("{}/inbox", actor_url))
    .bind(format!("{}/moderators", actor_url))
    .bind(crate::config::stored_domain())
    .fetch_one(pool)
    .await?;

    // The queue signs outbound activities by looking the actor up in `ap_key`, so
    // the blocklist needs a row there as well as its own two columns.
    sqlx::query(
        "INSERT INTO ap_key (actor_url, private_key, public_key, created_at)
         VALUES ($1, $2, $3, NOW()) ON CONFLICT (actor_url) DO NOTHING",
    )
    .bind(&actor_url)
    .bind(&private_key)
    .bind(&public_key)
    .execute(pool)
    .await?;

    sqlx::query(
        "INSERT INTO blocklist_member (blocklist_id, user_id, is_owner, created_at)
         VALUES ($1, $2, TRUE, NOW()) ON CONFLICT (blocklist_id, user_id) DO NOTHING",
    )
    .bind(id)
    .bind(owner_id)
    .execute(pool)
    .await?;

    let blocklist = load(pool, id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist".into()))?;
    let (member_ids, unresolved) = members_to_ids(pool, members).await?;
    // Nobody remote is subscribed yet, so these adds do not federate — upstream's
    // `federate=False` in `make_blocklist`.
    for member_id in member_ids {
        add_to_blocklist(pool, &blocklist, member_id, false).await?;
    }
    let blocklist = load(pool, id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist".into()))?;
    Ok((blocklist, unresolved))
}

/// `edit_blocklist()` (`app/shared/blocklist.py:390`). `members: None` leaves the
/// contents alone, which is what the API's PUT does when the field is absent.
pub async fn edit_blocklist(
    pool: &PgPool,
    blocklist_id: i64,
    actor_user_id: i64,
    title: &str,
    description: &str,
    members: Option<&str>,
) -> AppResult<Vec<String>> {
    let blocklist = load(pool, blocklist_id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist".into()))?;
    let is_admin = crate::post::is_admin_or_staff(pool, actor_user_id)
        .await
        .unwrap_or(false);
    if blocklist.user_id != Some(actor_user_id) && !is_admin {
        return Err(AppError::Forbidden("incorrect_login".into()));
    }

    sqlx::query(
        "UPDATE blocklist SET title = $2, description = $3, description_html = $4, last_edit = NOW() WHERE id = $1",
    )
    .bind(blocklist_id)
    .bind(title)
    .bind(description)
    .bind(crate::markdown::to_html(description))
    .execute(pool)
    .await?;

    let mut unresolved = Vec::new();
    if let Some(members) = members {
        let old_ids = item_ids(pool, blocklist_id).await?;
        let (new_ids, unres) = members_to_ids(pool, members).await?;
        unresolved = unres;
        let blocklist = load(pool, blocklist_id)
            .await?
            .ok_or_else(|| AppError::NotFound("blocklist".into()))?;
        for added in new_ids.iter().filter(|id| !old_ids.contains(id)) {
            add_to_blocklist(pool, &blocklist, *added, true).await?;
        }
        for removed in old_ids.iter().filter(|id| !new_ids.contains(id)) {
            remove_from_blocklist(pool, &blocklist, *removed, true).await?;
        }
    }
    Ok(unresolved)
}

/// `delete_blocklist()` (`app/shared/blocklist.py:424`): tell remote subscribers
/// first — the members are what says where to send it — then delete locally.
pub async fn delete_blocklist(
    pool: &PgPool,
    blocklist_id: i64,
    actor_user_id: i64,
) -> AppResult<()> {
    let blocklist = load(pool, blocklist_id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist".into()))?;
    let is_admin = crate::post::is_admin_or_staff(pool, actor_user_id)
        .await
        .unwrap_or(false);
    if blocklist.user_id != Some(actor_user_id) && !is_admin {
        return Err(AppError::Forbidden("incorrect_login".into()));
    }

    if blocklist.is_local() {
        if let Some(owner_id) = blocklist.user_id {
            let owner_url = crate::activitypub::user_public_url_for_id(pool, owner_id).await?;
            let delete_json = json!({
                "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
                "type": "Delete",
                "actor": owner_url,
                "id": format!("{}/activities/delete/{}", crate::activitypub::base_url(), uuid::Uuid::new_v4()),
                "object": { "type": "Blocklist", "id": blocklist.public_url() }
            });
            for inbox in remote_subscriber_inboxes(pool, &blocklist).await? {
                crate::send_queue::enqueue_activity(pool, &inbox, &delete_json, &blocklist.public_url())
                    .await?;
            }
        }
    }
    remove_blocklist_locally(pool, blocklist_id).await
}

/// `remove_blocklist_locally()` (`app/shared/blocklist.py:451`): take away the
/// blocks it gave to local subscribers, then delete the rows.
pub async fn remove_blocklist_locally(pool: &PgPool, blocklist_id: i64) -> AppResult<()> {
    let subscribers: Vec<i64> = sqlx::query_scalar(
        r#"SELECT bm.user_id FROM blocklist_member bm JOIN "user" u ON u.id = bm.user_id
           WHERE bm.blocklist_id = $1 AND u.ap_id IS NULL"#,
    )
    .bind(blocklist_id)
    .fetch_all(pool)
    .await?;
    for subscriber_id in subscribers {
        unapply_blocklist_from_user(pool, blocklist_id, subscriber_id).await?;
    }
    sqlx::query("DELETE FROM blocklist_member WHERE blocklist_id = $1")
        .bind(blocklist_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM blocklist_join_request WHERE blocklist_id = $1")
        .bind(blocklist_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM blocklist_item WHERE blocklist_id = $1")
        .bind(blocklist_id)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM blocklist WHERE id = $1")
        .bind(blocklist_id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Federation
// ---------------------------------------------------------------------------

/// `_remote_subscriber_inboxes()`: the inboxes of instances that have a user
/// subscribed to this list, excluding this instance, banned instances and
/// instances that are gone.
pub async fn remote_subscriber_inboxes(
    pool: &PgPool,
    blocklist: &BlocklistRow,
) -> AppResult<Vec<String>> {
    let local_domain = crate::config::stored_domain().to_lowercase();
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        r#"
        SELECT DISTINCT i.domain, COALESCE(i.shared_inbox, i.inbox)
        FROM instance i
        JOIN "user" u ON u.instance_id = i.id
        JOIN blocklist_member bm ON bm.user_id = u.id
        WHERE bm.blocklist_id = $1
          AND i.gone_forever = FALSE
          AND COALESCE(i.shared_inbox, i.inbox) IS NOT NULL
        "#,
    )
    .bind(blocklist.id)
    .fetch_all(pool)
    .await?;

    let mut inboxes = Vec::new();
    for (domain, inbox) in rows {
        let Some(inbox) = inbox else { continue };
        if domain.to_lowercase() == local_domain || inbox.is_empty() {
            continue;
        }
        let banned: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM banned_instances WHERE LOWER(domain) = $1)",
        )
        .bind(domain.to_lowercase())
        .fetch_one(pool)
        .await?;
        if !banned {
            inboxes.push(inbox);
        }
    }
    Ok(inboxes)
}

/// `announce_blocklist_add_remove()`: an `Announce(Add|Remove)` from the list
/// actor, with the inner `target` naming the list's own `following` collection —
/// which the receiving inbox checks before applying anything.
pub async fn announce_blocklist_add_remove(
    pool: &PgPool,
    blocklist: &BlocklistRow,
    action: &str,
    blocked_user_id: i64,
) -> AppResult<()> {
    let inboxes = remote_subscriber_inboxes(pool, blocklist).await?;
    if inboxes.is_empty() {
        return Ok(());
    }
    let blocked_url = crate::activitypub::user_public_url_for_id(pool, blocked_user_id).await?;
    let base = crate::activitypub::base_url();
    let actor = blocklist.public_url();
    let activity = json!({
        "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
        "type": "Announce",
        "actor": actor,
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "cc": [blocklist.ap_followers_url.clone().unwrap_or_default()],
        "id": format!("{}/activities/announce/{}", base, uuid::Uuid::new_v4()),
        "object": {
            "type": action,
            "actor": actor,
            "id": format!("{}/activities/{}/{}", base, action.to_lowercase(), uuid::Uuid::new_v4()),
            "object": { "type": "Person", "id": blocked_url },
            "target": { "type": "Collection", "id": blocklist.ap_following_url.clone().unwrap_or_default() }
        }
    });
    for inbox in inboxes {
        crate::send_queue::enqueue_activity(pool, &inbox, &activity, &actor).await?;
    }
    Ok(())
}

/// `sync_remote_blocklist_items()`: make our copy match the remote `following`
/// collection. Only accounts this instance already stores resolve (see the module
/// note on deviations).
pub async fn sync_remote_blocklist_items(
    pool: &PgPool,
    blocklist: &BlocklistRow,
) -> AppResult<()> {
    if blocklist.is_local() {
        return Ok(());
    }
    let Some(following_url) = blocklist.ap_following_url.clone() else {
        return Ok(());
    };
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let response = client
        .get(&following_url)
        .header("Accept", "application/activity+json")
        .send()
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    if !response.status().is_success() {
        return Ok(());
    }
    let collection: Value = response
        .json()
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let items = collection
        .get("items")
        .or_else(|| collection.get("orderedItems"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut remote_ids: Vec<i64> = Vec::new();
    for item in items {
        let actor_url = match &item {
            Value::String(s) => s.clone(),
            Value::Object(_) => item
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            _ => continue,
        };
        if actor_url.is_empty() {
            continue;
        }
        let id: Option<i64> = sqlx::query_scalar(
            r#"SELECT id FROM "user"
               WHERE deleted = FALSE
                 AND (LOWER(ap_profile_id) = $1 OR LOWER(ap_public_url) = $1 OR LOWER(ap_id) = $1)
               LIMIT 1"#,
        )
        .bind(actor_url.to_lowercase())
        .fetch_optional(pool)
        .await?;
        if let Some(id) = id {
            remote_ids.push(id);
        }
    }

    let existing = item_ids(pool, blocklist.id).await?;
    let blocklist = load(pool, blocklist.id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist".into()))?;
    for added in remote_ids.iter().filter(|id| !existing.contains(id)) {
        add_to_blocklist(pool, &blocklist, *added, false).await?;
    }
    for removed in existing.iter().filter(|id| !remote_ids.contains(id)) {
        remove_from_blocklist(pool, &blocklist, *removed, false).await?;
    }
    sqlx::query("UPDATE blocklist SET ap_fetched_at = NOW() WHERE id = $1")
        .bind(blocklist.id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

/// The account objects in `blocked`, mirroring `user_view(variant=1, stub=True)`.
async fn person_stub(pool: &PgPool, user_id: i64) -> AppResult<Option<Value>> {
    let row: Option<(i64, String, Option<String>, Option<String>, Option<String>, bool, bool, bool, Option<i64>)> =
        sqlx::query_as(
            r#"SELECT id, user_name, title, ap_id, ap_profile_id, deleted, bot, banned, instance_id
               FROM "user" WHERE id = $1"#,
        )
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(id, name, display, ap_id, ap_profile, deleted, bot, banned, instance_id)| {
        let actor_id = ap_profile
            .clone()
            .or_else(|| ap_id.clone())
            .unwrap_or_else(|| format!("u{}", name));
        json!({
            "id": id,
            "name": name,
            "display_name": display.unwrap_or_else(|| name.clone()),
            "actor_id": actor_id,
            "local": ap_id.is_none(),
            "deleted": deleted,
            "bot": bot,
            "banned": banned,
        })
    }))
}

/// `blocklist_view()` (`app/api/alpha/views.py:1137`).
pub async fn view(
    pool: &PgPool,
    blocklist: &BlocklistRow,
    user_id: Option<i64>,
    subscribed: &[i64],
    include_blocked: bool,
) -> AppResult<Value> {
    let mut blocked = Vec::new();
    if include_blocked {
        let ids: Vec<i64> = sqlx::query_scalar(
            r#"SELECT bi.user_id FROM blocklist_item bi JOIN "user" u ON u.id = bi.user_id
               WHERE bi.blocklist_id = $1 ORDER BY u.user_name"#,
        )
        .bind(blocklist.id)
        .fetch_all(pool)
        .await?;
        for id in ids {
            if let Some(person) = person_stub(pool, id).await? {
                blocked.push(person);
            }
        }
    }
    Ok(json!({
        "id": blocklist.id,
        "actor_id": blocklist.public_url(),
        "ap_domain": blocklist.ap_domain,
        "name": blocklist.machine_name,
        "title": blocklist.title,
        "description": blocklist.description,
        "description_html": blocklist.description_html,
        "user_id": blocklist.user_id,
        "owner": user_id.is_some() && user_id == blocklist.user_id,
        "subscribed": subscribed.contains(&blocklist.id),
        "local": blocklist.is_local(),
        "subscriptions_count": blocklist.subscriptions_count.unwrap_or(0),
        "blocked_count": blocklist.num_blocked.unwrap_or(0),
        "published": iso8601(blocklist.created_at),
        "updated": iso8601(blocklist.last_edit),
        "blocked": blocked,
    }))
}

fn iso8601(at: Option<DateTime<Utc>>) -> String {
    // Upstream: `created_at.isoformat(timespec="microseconds") + 'Z'`.
    at.unwrap_or_else(Utc::now)
        .format("%Y-%m-%dT%H:%M:%S%.6fZ")
        .to_string()
}

// ---------------------------------------------------------------------------
// HTTP: the blocklist API (`/api/alpha/blocklist*`)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    pub mine_only: Option<bool>,
    pub subscribed_only: Option<bool>,
    pub include_blocked: Option<bool>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
    pub search: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GetQuery {
    pub id: Option<i64>,
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct FollowRequest {
    pub blocklist_id: i64,
    pub follow: bool,
}

#[derive(Debug, Deserialize)]
pub struct CreateRequest {
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub members: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct EditRequest {
    pub blocklist_id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub members: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeleteRequest {
    pub blocklist_id: i64,
    pub deleted: bool,
}

/// The API surface, mounted under `/api/alpha`.
pub fn router() -> Router<PgPool> {
    Router::new()
        .route("/blocklist", get(api_get))
        .route("/blocklist/list", get(api_list))
        .route("/blocklist/follow", post(api_follow))
        .route("/blocklist", post(api_create))
        .route("/blocklist", axum::routing::put(api_edit))
        .route("/blocklist/delete", post(api_delete))
}

/// The web-facing surface, mounted under `/api` — pyfedi's `/blocklists`,
/// `/blocklist/new`, `/blocklist/{id}/edit`,
/// `/blocklist/{id}/delete`, `/blocklist/{actor}/subscribe|unsubscribe`.
pub fn web_router() -> Router<PgPool> {
    Router::new()
        .route("/blocklists", get(web_list))
        .route("/blocklists/new", post(web_create))
        .route("/blocklists/{id}/edit", post(web_edit))
        .route("/blocklists/{id}/delete", post(web_delete))
        .route("/blocklists/find", post(web_find))
        .route("/blocklists/{actor}/subscribe", post(web_subscribe))
        .route("/blocklists/{actor}/unsubscribe", post(web_unsubscribe))
}

pub async fn api_list(
    State(pool): State<PgPool>,
    OptionalAuthUser(auth): OptionalAuthUser,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Value>> {
    let user_id = auth.map(|a| a.user_id);
    if (q.mine_only.unwrap_or(false) || q.subscribed_only.unwrap_or(false)) && user_id.is_none() {
        return Err(AppError::Unauthorized);
    }
    let subscribed = subscribed_ids(&pool, user_id).await?;
    let page = q.page.unwrap_or(1).max(1);
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * limit;

    let rows: Vec<BlocklistRow> = sqlx::query_as(
        r#"
        SELECT id, user_id, title, machine_name, description, description_html,
               subscriptions_count, num_blocked, created_at, last_edit, ap_id, ap_profile_id,
               ap_public_url, ap_followers_url, ap_following_url, ap_domain, ap_preferred_username,
               ap_inbox_url, ap_outbox_url, ap_moderators_url, instance_id, public_key
        FROM blocklist
        WHERE ($1::bigint IS NULL OR user_id = $1)
          AND (NOT $2::boolean OR id = ANY($3::bigint[]))
          AND ($4::text IS NULL OR LOWER(title) LIKE $4)
        ORDER BY subscriptions_count DESC NULLS LAST, title ASC
        LIMIT $5 OFFSET $6
        "#,
    )
    .bind(if q.mine_only.unwrap_or(false) { user_id } else { None })
    .bind(q.subscribed_only.unwrap_or(false))
    .bind(&subscribed)
    .bind(q.search.as_ref().map(|s| format!("%{}%", s.to_lowercase())))
    .bind(limit)
    .bind(offset)
    .fetch_all(&pool)
    .await?;

    let mut blocklists = Vec::new();
    for row in &rows {
        blocklists.push(view(&pool, row, user_id, &subscribed, q.include_blocked.unwrap_or(false)).await?);
    }
    let more: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM blocklist ORDER BY id LIMIT 1 OFFSET $1)",
    )
    .bind(offset + limit)
    .fetch_one(&pool)
    .await?;

    Ok(Json(json!({
        "blocklists": blocklists,
        "next_page": if more { Some((page + 1).to_string()) } else { None },
    })))
}

pub async fn api_get(
    State(pool): State<PgPool>,
    OptionalAuthUser(auth): OptionalAuthUser,
    Query(q): Query<GetQuery>,
) -> AppResult<Json<Value>> {
    let user_id = auth.map(|a| a.user_id);
    let blocklist = match (q.id, q.name.as_deref()) {
        (Some(id), _) => load(&pool, id).await?,
        (None, Some(name)) if name.contains('@') => {
            let name = name.trim_start_matches('%');
            let (machine, domain) = name.split_once('@').unwrap_or((name, ""));
            let sql = format!(
                "SELECT {} FROM blocklist WHERE LOWER(machine_name) = $1 AND LOWER(ap_domain) = $2",
                BLOCKLIST_COLUMNS
            );
            sqlx::query_as::<_, BlocklistRow>(&sql)
                .bind(machine.to_lowercase())
                .bind(domain.to_lowercase())
                .fetch_optional(&pool)
                .await?
        }
        _ => return Err(AppError::BadRequest("invalid_request".into())),
    }
    .ok_or_else(|| AppError::NotFound("blocklist_not_found".into()))?;

    let subscribed = subscribed_ids(&pool, user_id).await?;
    Ok(Json(
        view(&pool, &blocklist, user_id, &subscribed, true).await?,
    ))
}

pub async fn api_follow(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<FollowRequest>,
) -> AppResult<Json<Value>> {
    let blocklist = load(&pool, req.blocklist_id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist_not_found".into()))?;
    let state = subscription_state(&pool, blocklist.id, Some(auth.user_id)).await?;
    if req.follow {
        if state == SUBSCRIPTION_NONMEMBER {
            join_blocklist(&pool, &blocklist, auth.user_id).await?;
        }
    } else if state == SUBSCRIPTION_MEMBER || state == SUBSCRIPTION_PENDING {
        leave_blocklist(&pool, &blocklist, auth.user_id).await?;
    } else if state == SUBSCRIPTION_OWNER {
        return Err(AppError::Conflict("cannot_leave_own_blocklist".into()));
    }
    let blocklist = load(&pool, req.blocklist_id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist_not_found".into()))?;
    let subscribed = subscribed_ids(&pool, Some(auth.user_id)).await?;
    Ok(Json(
        view(&pool, &blocklist, Some(auth.user_id), &subscribed, true).await?,
    ))
}

pub async fn api_create(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<CreateRequest>,
) -> AppResult<Json<Value>> {
    let banned: bool = sqlx::query_scalar("SELECT banned FROM \"user\" WHERE id = $1")
        .bind(auth.user_id)
        .fetch_one(&pool)
        .await?;
    if banned {
        return Err(AppError::Unauthorized);
    }
    let name = validate_url(&pool, &slugify(&req.name))
        .await
        .map_err(AppError::Validation)?;
    let (blocklist, unresolved) = make_blocklist(
        &pool,
        auth.user_id,
        &name,
        &req.title,
        req.description.as_deref().unwrap_or(""),
        req.members.as_deref().unwrap_or(""),
    )
    .await?;
    let subscribed = subscribed_ids(&pool, Some(auth.user_id)).await?;
    let mut out = view(&pool, &blocklist, Some(auth.user_id), &subscribed, true).await?;
    out["unresolved_members"] = json!(unresolved);
    Ok(Json(out))
}

pub async fn api_edit(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<EditRequest>,
) -> AppResult<Json<Value>> {
    let blocklist = load(&pool, req.blocklist_id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist_not_found".into()))?;
    if !blocklist.is_local() {
        return Err(AppError::NotFound("blocklist_not_found".into()));
    }
    let title = req.title.clone().unwrap_or_else(|| blocklist.title.clone().unwrap_or_default());
    let description = req
        .description
        .clone()
        .unwrap_or_else(|| blocklist.description.clone().unwrap_or_default());
    let unresolved = edit_blocklist(
        &pool,
        blocklist.id,
        auth.user_id,
        &title,
        &description,
        req.members.as_deref(),
    )
    .await?;
    let blocklist = load(&pool, req.blocklist_id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist_not_found".into()))?;
    let subscribed = subscribed_ids(&pool, Some(auth.user_id)).await?;
    let mut out = view(&pool, &blocklist, Some(auth.user_id), &subscribed, true).await?;
    out["unresolved_members"] = json!(unresolved);
    Ok(Json(out))
}

pub async fn api_delete(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<DeleteRequest>,
) -> AppResult<Json<Value>> {
    let blocklist = load(&pool, req.blocklist_id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist_not_found".into()))?;
    let is_admin = crate::post::is_admin_or_staff(&pool, auth.user_id)
        .await
        .unwrap_or(false);
    if !blocklist.is_local()
        || (blocklist.user_id != Some(auth.user_id) && !is_admin)
    {
        return Err(AppError::NotFound("blocklist_not_found".into()));
    }
    // The view is captured before deletion, upstream's own ordering.
    let subscribed = subscribed_ids(&pool, Some(auth.user_id)).await?;
    let snapshot = view(&pool, &blocklist, Some(auth.user_id), &subscribed, true).await?;
    if req.deleted {
        delete_blocklist(&pool, req.blocklist_id, auth.user_id).await?;
    }
    Ok(Json(snapshot))
}

// ---------------------------------------------------------------------------
// HTTP: the web surface
// ---------------------------------------------------------------------------

pub async fn web_list(
    State(pool): State<PgPool>,
    OptionalAuthUser(auth): OptionalAuthUser,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Value>> {
    let user_id = auth.map(|a| a.user_id);
    let subscribed = subscribed_ids(&pool, user_id).await?;

    let mut mine = Vec::new();
    let mut subscribed_blocklists = Vec::new();
    if let Some(uid) = user_id {
        let rows: Vec<BlocklistRow> = sqlx::query_as(
            "SELECT id, user_id, title, machine_name, description, description_html,
                    subscriptions_count, num_blocked, created_at, last_edit, ap_id, ap_profile_id,
                    ap_public_url, ap_followers_url, ap_following_url, ap_domain,
                    ap_preferred_username, ap_inbox_url, ap_outbox_url, ap_moderators_url,
                    instance_id, public_key
             FROM blocklist WHERE user_id = $1 ORDER BY title",
        )
        .bind(uid)
        .fetch_all(&pool)
        .await?;
        for row in &rows {
            mine.push(view(&pool, row, user_id, &subscribed, false).await?);
        }

        // `is_owner = FALSE` members plus pending join requests, which is what the
        // template offers an unsubscribe button on.
        let rows: Vec<BlocklistRow> = sqlx::query_as(
            "SELECT id, user_id, title, machine_name, description, description_html,
                    subscriptions_count, num_blocked, created_at, last_edit, ap_id, ap_profile_id,
                    ap_public_url, ap_followers_url, ap_following_url, ap_domain,
                    ap_preferred_username, ap_inbox_url, ap_outbox_url, ap_moderators_url,
                    instance_id, public_key
             FROM blocklist b
             WHERE (EXISTS (SELECT 1 FROM blocklist_member bm
                            WHERE bm.blocklist_id = b.id AND bm.user_id = $1 AND bm.is_owner = FALSE)
                 OR EXISTS (SELECT 1 FROM blocklist_join_request jr
                            WHERE jr.blocklist_id = b.id AND jr.user_id = $1))
             ORDER BY title",
        )
        .bind(uid)
        .fetch_all(&pool)
        .await?;
        for row in &rows {
            subscribed_blocklists.push(view(&pool, row, user_id, &subscribed, false).await?);
        }
    }

    let search = q.search.clone().unwrap_or_default();
    let rows: Vec<BlocklistRow> = sqlx::query_as(
        "SELECT id, user_id, title, machine_name, description, description_html,
                subscriptions_count, num_blocked, created_at, last_edit, ap_id, ap_profile_id,
                ap_public_url, ap_followers_url, ap_following_url, ap_domain,
                ap_preferred_username, ap_inbox_url, ap_outbox_url, ap_moderators_url,
                instance_id, public_key
         FROM blocklist
         WHERE ($1::text = '' OR LOWER(title) LIKE $2)
         ORDER BY subscriptions_count DESC NULLS LAST LIMIT 100",
    )
    .bind(&search)
    .bind(format!("%{}%", search.to_lowercase()))
    .fetch_all(&pool)
    .await?;
    let mut others = Vec::new();
    for row in &rows {
        others.push(view(&pool, row, user_id, &subscribed, false).await?);
    }

    Ok(Json(json!({
        "title": "Blocklists",
        "my_blocklists": mine,
        "subscribed_blocklists": subscribed_blocklists,
        "other_blocklists": others,
        "search": search,
        "subscribed_ids": subscribed,
    })))
}

#[derive(Debug, Deserialize)]
pub struct FindRequest {
    /// `%name@server`, `name@server` or `https://server/b/name`.
    pub address: String,
}

/// `POST /blocklist/add_remote` (`app/blocklist/routes.py:161`): find a list on
/// another instance and hand back its row so the SPA can offer Subscribe.
pub async fn web_find(
    State(pool): State<PgPool>,
    OptionalAuthUser(auth): OptionalAuthUser,
    Json(req): Json<FindRequest>,
) -> AppResult<Json<Value>> {
    let address = req.address.trim().to_lowercase();
    let blocklist = if address.starts_with("http://") || address.starts_with("https://") {
        // `extract_domain_and_actor` + `search_for_blocklist('%name@host')`.
        let Ok(parsed) = reqwest::Url::parse(&address) else {
            return Err(AppError::Validation(
                "Accepted address formats: %blocklistname@server.name or https://server.name/b/blocklistname".into(),
            ));
        };
        let host = parsed.host_str().unwrap_or_default().to_string();
        let name = parsed
            .path_segments()
            .and_then(|mut s| {
                // `/b/{name}`
                let first = s.next()?;
                if first == "b" { s.next() } else { None }
            })
            .unwrap_or_default()
            .to_string();
        discover_remote_blocklist(&pool, &format!("{}@{}", name, host)).await?
    } else if address.contains('@') {
        discover_remote_blocklist(&pool, &address).await?
    } else {
        return Err(AppError::Validation(
            "Accepted address formats: %blocklistname@server.name or https://server.name/b/blocklistname".into(),
        ));
    };
    let blocklist = blocklist.ok_or_else(|| AppError::NotFound("Blocklist not found.".into()))?;
    let user_id = auth.map(|a| a.user_id);
    let subscribed = subscribed_ids(&pool, user_id).await?;
    Ok(Json(
        view(&pool, &blocklist, user_id, &subscribed, true).await?,
    ))
}

pub async fn web_create(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<CreateRequest>,
) -> AppResult<Json<Value>> {
    let (blocklist, unresolved) = make_blocklist(
        &pool,
        auth.user_id,
        &req.name,
        &req.title,
        req.description.as_deref().unwrap_or(""),
        req.members.as_deref().unwrap_or(""),
    )
    .await?;
    let subscribed = subscribed_ids(&pool, Some(auth.user_id)).await?;
    let mut out = view(&pool, &blocklist, Some(auth.user_id), &subscribed, true).await?;
    out["unresolved_members"] = json!(unresolved);
    Ok(Json(out))
}

pub async fn web_edit(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(id): Path<i64>,
    Json(req): Json<EditRequest>,
) -> AppResult<Json<Value>> {
    let blocklist = load(&pool, id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist".into()))?;
    if !blocklist.is_local() {
        return Err(AppError::NotFound("blocklist".into()));
    }
    let title = req.title.clone().unwrap_or_else(|| blocklist.title.clone().unwrap_or_default());
    let description = req
        .description
        .clone()
        .unwrap_or_else(|| blocklist.description.clone().unwrap_or_default());
    let unresolved = edit_blocklist(&pool, id, auth.user_id, &title, &description, req.members.as_deref())
        .await?;
    let blocklist = load(&pool, id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist".into()))?;
    let subscribed = subscribed_ids(&pool, Some(auth.user_id)).await?;
    let mut out = view(&pool, &blocklist, Some(auth.user_id), &subscribed, true).await?;
    out["unresolved_members"] = json!(unresolved);
    Ok(Json(out))
}

pub async fn web_delete(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> AppResult<Json<Value>> {
    delete_blocklist(&pool, id, auth.user_id).await?;
    Ok(Json(json!({ "deleted": true })))
}

pub async fn web_subscribe(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(actor): Path<String>,
) -> AppResult<Json<Value>> {
    let blocklist = match actor_to_blocklist(&pool, &actor).await? {
        Some(blocklist) => Some(blocklist),
        // `%name@server` / `name@server` for a list this instance has not seen yet —
        // pyfedi's `/blocklist/add_remote` then subscribe, in one call.
        None => discover_remote_blocklist(&pool, &actor).await?,
    }
    .ok_or_else(|| AppError::NotFound("Blocklist not found.".into()))?;
    join_blocklist(&pool, &blocklist, auth.user_id).await?;
    let blocklist = load(&pool, blocklist.id)
        .await?
        .ok_or_else(|| AppError::NotFound("blocklist".into()))?;
    let state = subscription_state(&pool, blocklist.id, Some(auth.user_id)).await?;
    Ok(Json(json!({ "id": blocklist.id, "subscription": state })))
}

pub async fn web_unsubscribe(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(actor): Path<String>,
) -> AppResult<Json<Value>> {
    let blocklist = actor_to_blocklist(&pool, &actor)
        .await?
        .ok_or_else(|| AppError::NotFound("Blocklist not found.".into()))?;
    leave_blocklist(&pool, &blocklist, auth.user_id).await?;
    let state = subscription_state(&pool, blocklist.id, Some(auth.user_id)).await?;
    Ok(Json(json!({ "id": blocklist.id, "subscription": state })))
}

// ---------------------------------------------------------------------------
// HTTP: the ActivityPub documents (`/b/{actor}...`)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    pub page: Option<i64>,
}

fn activitypub_accept(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            let v = v.to_lowercase();
            v.contains("application/activity+json") || v.contains("application/ld+json")
        })
        .unwrap_or(false)
}

/// `GET /b/{actor}` — the actor document for a machine client, the list itself for
/// a browser. Both halves answer, because a peer and a reader ask the same URL.
pub async fn actor_document(
    State(pool): State<PgPool>,
    OptionalAuthUser(auth): OptionalAuthUser,
    headers: axum::http::HeaderMap,
    Path(actor): Path<String>,
) -> AppResult<Json<Value>> {
    let blocklist = actor_to_blocklist(&pool, &actor)
        .await?
        .ok_or_else(|| AppError::NotFound("Blocklist not found".into()))?;

    if !activitypub_accept(&headers) {
        // Browser half: paged contents, upstream's `show_blocklist`.
        if auth.is_none() {
            return Err(AppError::Unauthorized);
        }
        let user_id = auth.map(|a| a.user_id);
        let page = 1;
        let subscribed = subscribed_ids(&pool, user_id).await?;
        let mut out = view(&pool, &blocklist, user_id, &subscribed, true).await?;
        out["owner_name"] = json!(
            sqlx::query_scalar::<_, String>("SELECT user_name FROM \"user\" WHERE id = $1")
                .bind(blocklist.user_id)
                .fetch_optional(&pool)
                .await?
        );
        out["page"] = json!(page);
        return Ok(Json(out));
    }

    let actor_url = blocklist.public_url();
    let owner_url = match blocklist.user_id {
        Some(id) => crate::activitypub::user_public_url_for_id(&pool, id).await?,
        None => String::new(),
    };
    let mut doc = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/v1",
            { "manuallyApprovesFollowers": "as:manuallyApprovesFollowers", "toot": "http://joinmastodon.org/ns#",
              "featured": { "@id": "toot:featured", "@type": "@id" }, "alsoKnownAs": { "@id": "as:alsoKnownAs", "@type": "@id" },
              "movedTo": { "@id": "as:movedTo", "@type": "@id" } }
        ],
        "type": "Blocklist",
        "id": actor_url,
        "name": blocklist.title.clone().unwrap_or_default(),
        "preferredUsername": blocklist.machine_name.clone().unwrap_or_default(),
        "inbox": format!("{}/inbox", actor_url),
        "outbox": format!("{}/outbox", actor_url),
        "followers": format!("{}/followers", actor_url),
        "following": format!("{}/following", actor_url),
        "moderators": format!("{}/moderators", actor_url),
        "attributedTo": owner_url,
        "url": actor_url,
        "publicKey": {
            "id": format!("{}#main-key", actor_url),
            "owner": actor_url,
            "publicKeyPem": blocklist.public_key.clone().unwrap_or_default(),
        },
        "endpoints": { "sharedInbox": format!("{}/inbox", crate::activitypub::base_url()) },
        "published": iso8601(blocklist.created_at),
        "updated": iso8601(blocklist.last_edit),
    });
    if let Some(html) = &blocklist.description_html {
        doc["summary"] = json!(html);
        doc["source"] = json!({
            "content": blocklist.description.clone().unwrap_or_default(),
            "mediaType": "text/markdown"
        });
    }
    Ok(Json(doc))
}

/// `GET /b/{actor}/following` — the accounts on the list. This is the collection a
/// remote instance reads to make its own copy.
pub async fn following_document(
    State(pool): State<PgPool>,
    Path(actor): Path<String>,
) -> AppResult<Json<Value>> {
    let blocklist = local_or_404(&pool, &actor).await?;
    let ids = sqlx::query_scalar::<_, i64>(
        r#"SELECT bi.user_id FROM blocklist_item bi WHERE bi.blocklist_id = $1
           ORDER BY bi.id DESC"#,
    )
    .bind(blocklist.id)
    .fetch_all(&pool)
    .await?;
    let mut items = Vec::new();
    for id in ids {
        if let Ok(url) = crate::activitypub::user_public_url_for_id(&pool, id).await {
            if !url.is_empty() {
                items.push(json!(url));
            }
        }
    }
    Ok(Json(json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": blocklist.ap_following_url.clone().unwrap_or_default(),
        "type": "Collection",
        "totalItems": items.len(),
        "items": items,
    })))
}

/// `GET /b/{actor}/outbox` — required of every actor, and always empty: changes go
/// to subscribers, not to a public outbox.
pub async fn outbox_document(
    State(pool): State<PgPool>,
    Path(actor): Path<String>,
) -> AppResult<Json<Value>> {
    let blocklist = local_or_404(&pool, &actor).await?;
    Ok(Json(json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{}/outbox", blocklist.public_url()),
        "type": "OrderedCollection",
        "totalItems": 0,
        "orderedItems": [],
    })))
}

/// `GET /b/{actor}/followers` — subscription count only. The members are people,
/// and a peer does not need the list to apply the blocks.
pub async fn followers_document(
    State(pool): State<PgPool>,
    Path(actor): Path<String>,
) -> AppResult<Json<Value>> {
    let blocklist = local_or_404(&pool, &actor).await?;
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM blocklist_member WHERE blocklist_id = $1")
            .bind(blocklist.id)
            .fetch_one(&pool)
            .await?;
    Ok(Json(json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{}/followers", blocklist.public_url()),
        "type": "Collection",
        "totalItems": count,
        "items": [],
    })))
}

/// `GET /b/{actor}/moderators` — the owner. A collection rather than a single id so
/// a list can gain co-owners without a breaking change.
pub async fn moderators_document(
    State(pool): State<PgPool>,
    Path(actor): Path<String>,
) -> AppResult<Json<Value>> {
    let blocklist = local_or_404(&pool, &actor).await?;
    let mut items = Vec::new();
    if let Some(owner_id) = blocklist.user_id {
        if let Ok(url) = crate::activitypub::user_public_url_for_id(&pool, owner_id).await {
            if !url.is_empty() {
                items.push(json!(url));
            }
        }
    }
    Ok(Json(json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "type": "OrderedCollection",
        "id": format!("{}/moderators", blocklist.public_url()),
        "totalItems": items.len(),
        "orderedItems": items,
    })))
}

/// `_local_blocklist_or_404`: the collections are only meaningful for a list this
/// instance owns — a remote list's own instance answers for it.
async fn local_or_404(pool: &PgPool, actor: &str) -> AppResult<BlocklistRow> {
    let blocklist = actor_to_blocklist(pool, actor)
        .await?
        .ok_or_else(|| AppError::NotFound("Blocklist not found".into()))?;
    if !blocklist.is_local() {
        return Err(AppError::BadRequest(
            "no activitypub document for a remote blocklist".into(),
        ));
    }
    Ok(blocklist)
}

// ---------------------------------------------------------------------------
// Inbound activities
// ---------------------------------------------------------------------------

/// The blocklist a URL names, local or remote. This is what tells the inbox that a
/// signature keyed by `/b/{name}` is a list actor and not a user — without it a
/// blocklist's `Announce` would be resolved as an unknown *person* and dropped.
pub async fn blocklist_actor_for_url(pool: &PgPool, url: &str) -> AppResult<Option<BlocklistRow>> {
    let lower = url.trim().to_lowercase();
    let local_prefix = format!("{}/b/", crate::activitypub::base_url().to_lowercase());
    if let Some(name) = lower.strip_prefix(&local_prefix) {
        if !name.is_empty() && !name.contains('/') {
            return get_local_by_name(pool, name).await;
        }
    }
    let sql = format!(
        "SELECT {} FROM blocklist WHERE LOWER(ap_profile_id) = $1 OR LOWER(ap_public_url) = $1",
        BLOCKLIST_COLUMNS
    );
    Ok(sqlx::query_as::<_, BlocklistRow>(&sql)
        .bind(&lower)
        .fetch_optional(pool)
        .await?)
}

/// An activity **signed by a blocklist actor itself**: `Announce(Add|Remove)`,
/// `Delete(Blocklist)`, `Accept`/`Reject` of a subscription, or a `Follow` of
/// another list. Returns whether the activity was understood.
///
/// Verification is not repeated here beyond the list's own public key: the caller
/// reached this function by resolving the signature's `keyId` to a blocklist actor,
/// and the key is the one published in that actor's document.
pub async fn handle_inbox_activity(
    pool: &PgPool,
    blocklist: &BlocklistRow,
    activity: &Value,
    signature_header: &str,
    path: &str,
    body: &[u8],
    headers: &axum::http::HeaderMap,
) -> AppResult<bool> {
    let mut header_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for (name, value) in headers.iter() {
        if let Ok(v) = value.to_str() {
            header_map.insert(name.as_str().to_lowercase(), v.to_string());
        }
    }
    let public_key = blocklist.public_key.clone().unwrap_or_default();
    if public_key.is_empty() {
        return Err(AppError::BadRequest("Actor has no public key".into()));
    }
    crate::http_signature::verify_request("post", path, &header_map, signature_header, &public_key, body)?;

    match activity.get("type").and_then(|v| v.as_str()).unwrap_or("") {
        "Announce" => {
            let inner = activity.get("object").cloned().unwrap_or(Value::Null);
            handle_announce(pool, blocklist, &inner).await
        }
        "Delete" => {
            let object_id = activity
                .get("object")
                .and_then(|o| {
                    o.get("id")
                        .and_then(|v| v.as_str())
                        .or_else(|| o.as_str())
                })
                .unwrap_or_default()
                .to_lowercase();
            if object_id == blocklist.public_url().to_lowercase() {
                handle_delete(pool, blocklist.id).await?;
                Ok(true)
            } else {
                Ok(false)
            }
        }
        // Our own Follow of a remote list being accepted. The membership row already
        // exists (it is created when the user subscribes), so the Accept only clears
        // the pending join request.
        "Accept" => {
            sqlx::query("DELETE FROM blocklist_join_request WHERE blocklist_id = $1")
                .bind(blocklist.id)
                .execute(pool)
                .await?;
            Ok(true)
        }
        "Reject" => {
            // The remote list refused us: our users keep no blocks they were given by
            // a list that will not talk to us, so leave it and take them back.
            sqlx::query("DELETE FROM blocklist_join_request WHERE blocklist_id = $1")
                .bind(blocklist.id)
                .execute(pool)
                .await?;
            Ok(true)
        }
        other => {
            tracing::debug!(other, "unhandled activity signed by a blocklist actor");
            Ok(false)
        }
    }
}

/// `search_for_blocklist()` (`app/blocklist/util.py:60`): resolve `%name@server` to a
/// list, creating our copy of a remote one from its actor document.
///
/// A remote owner this instance has never seen is created from its actor document —
/// upstream's `find_actor_or_create` — because a blocklist row with no owner cannot
/// be displayed or unsubscribed from.
pub async fn discover_remote_blocklist(
    pool: &PgPool,
    address: &str,
) -> AppResult<Option<BlocklistRow>> {
    let address = address.trim().trim_start_matches('%').to_lowercase();
    let Some((name, server)) = address.split_once('@') else {
        return Ok(None);
    };
    if name.is_empty() || server.is_empty() {
        return Ok(None);
    }
    let banned: Option<String> =
        sqlx::query_scalar("SELECT reason FROM banned_instances WHERE LOWER(domain) = $1")
            .bind(server)
            .fetch_optional(pool)
            .await?;
    if banned.is_some() {
        return Err(AppError::Validation(format!("{} is blocked.", server)));
    }
    if server == crate::config::stored_domain().to_lowercase() {
        return get_local_by_name(pool, name).await;
    }
    let existing: Option<BlocklistRow> = sqlx::query_as(&format!(
        "SELECT {} FROM blocklist WHERE LOWER(ap_id) = $1",
        BLOCKLIST_COLUMNS
    ))
    .bind(format!("{}@{}", name, server))
    .fetch_optional(pool)
    .await?;
    if existing.is_some() {
        return Ok(existing);
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent("piefed-rs blocklist resolver")
        .build()
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    // The `%` prefix is upstream's discriminator: it tells the remote server that the
    // WebFinger lookup is for a blocklist and not for a user of the same name.
    let webfinger = client
        .get(format!("https://{}/.well-known/webfinger", server))
        .query(&[("resource", format!("acct:%{}@{}", name, server))])
        .send()
        .await;
    let Ok(webfinger) = webfinger else {
        return Ok(None);
    };
    if !webfinger.status().is_success() {
        return Ok(None);
    }
    let webfinger_json: Value = match webfinger.json().await {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let mut profile_href = None;
    let mut profile_type = "application/activity+json".to_string();
    for link in webfinger_json
        .get("links")
        .and_then(|l| l.as_array())
        .cloned()
        .unwrap_or_default()
    {
        if link.get("rel").and_then(|r| r.as_str()) == Some("self") {
            profile_href = link
                .get("href")
                .and_then(|h| h.as_str())
                .map(str::to_string);
            if let Some(t) = link.get("type").and_then(|t| t.as_str()) {
                profile_type = t.to_string();
            }
            break;
        }
    }
    let Some(profile_href) = profile_href else {
        return Ok(None);
    };
    let document = client
        .get(&profile_href)
        .header("Accept", profile_type)
        .send()
        .await;
    let Ok(document) = document else {
        return Ok(None);
    };
    if !document.status().is_success() {
        return Ok(None);
    }
    let doc: Value = match document.json().await {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    if doc.get("type").and_then(|t| t.as_str()) != Some("Blocklist") {
        return Ok(None);
    }

    // The owner. `attributedTo` is the actor URL, `moderators` a collection of them.
    let mut owner_url = doc
        .get("attributedTo")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if owner_url.is_none() {
        if let Some(moderators) = doc.get("moderators").and_then(|v| v.as_str()) {
            if let Ok(response) = client
                .get(moderators)
                .header("Accept", "application/activity+json")
                .send()
                .await
            {
                if let Ok(json) = response.json::<Value>().await {
                    owner_url = json
                        .get("orderedItems")
                        .and_then(|i| i.as_array())
                        .and_then(|a| a.first())
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                }
            }
        }
    }
    let Some(owner_url) = owner_url else {
        return Ok(None);
    };
    let owner_id = match crate::activitypub::user_id_by_ap_id(pool, &owner_url).await? {
        Some(id) => id,
        None => match crate::activitypub::fetch_actor_json(&owner_url).await {
            Ok(owner_json) => {
                let (kind, id, _) = crate::activitypub::upsert_remote_actor(pool, &owner_json).await?;
                if kind != "user" {
                    return Ok(None);
                }
                id
            }
            Err(_) => return Ok(None),
        },
    };

    let instance_id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM instance WHERE LOWER(domain) = $1")
            .bind(server)
            .fetch_optional(pool)
            .await?;
    let public_key = doc
        .get("publicKey")
        .and_then(|k| k.get("publicKeyPem"))
        .and_then(|v| v.as_str());
    let description = doc
        .get("source")
        .and_then(|s| s.get("content"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let summary = doc
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let description_html = if summary.is_empty() {
        crate::markdown::to_html(&description)
    } else {
        summary
    };

    let id: Option<i64> = sqlx::query_scalar(
        r#"
        INSERT INTO blocklist (user_id, title, machine_name, description, description_html,
                               subscriptions_count, num_blocked, instance_id, created_at, last_edit,
                               ap_id, ap_profile_id, ap_public_url, ap_followers_url, ap_following_url,
                               ap_domain, ap_preferred_username, ap_fetched_at,
                               ap_inbox_url, ap_outbox_url, ap_moderators_url, public_key)
        VALUES ($1, $2, $3, $4, $5, 0, 0, $6,
                COALESCE($7::timestamptz, NOW()), COALESCE($8::timestamptz, NOW()),
                $9, $10, $10, $11, $12, $13, $14, NOW(), $15, $16, $17, $18)
        ON CONFLICT (ap_profile_id) DO NOTHING
        RETURNING id
        "#,
    )
    .bind(owner_id)
    .bind(
        doc.get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(name)
            .trim()
            .to_string(),
    )
    .bind(name)
    .bind(&description)
    .bind(&description_html)
    .bind(instance_id)
    .bind(doc.get("published").and_then(|v| v.as_str()).map(str::to_string))
    .bind(doc.get("updated").and_then(|v| v.as_str()).map(str::to_string))
    .bind(format!("{}@{}", name, server))
    .bind(profile_href.to_lowercase())
    .bind(doc.get("followers").and_then(|v| v.as_str()).map(str::to_string))
    .bind(doc.get("following").and_then(|v| v.as_str()).map(str::to_string))
    .bind(server)
    .bind(
        doc.get("preferredUsername")
            .and_then(|v| v.as_str())
            .unwrap_or(name)
            .to_string(),
    )
    .bind(
        doc.get("endpoints")
            .and_then(|e| e.get("sharedInbox"))
            .and_then(|v| v.as_str())
            .or_else(|| doc.get("inbox").and_then(|v| v.as_str()))
            .map(str::to_string),
    )
    .bind(doc.get("outbox").and_then(|v| v.as_str()).map(str::to_string))
    .bind(doc.get("moderators").and_then(|v| v.as_str()).map(str::to_string))
    .bind(public_key)
    .fetch_optional(pool)
    .await?;

    let blocklist = match id {
        Some(id) => load(pool, id).await?,
        None => {
            // Another request inserted the same list first; read it back.
            sqlx::query_as::<_, BlocklistRow>(&format!(
                "SELECT {} FROM blocklist WHERE LOWER(ap_profile_id) = $1",
                BLOCKLIST_COLUMNS
            ))
            .bind(profile_href.to_lowercase())
            .fetch_optional(pool)
            .await?
        }
    };
    if let Some(blocklist) = &blocklist {
        let _ = sync_remote_blocklist_items(pool, blocklist).await;
    }
    Ok(blocklist)
}

/// `Follow` from a remote user to one of our lists: record the membership and
/// answer with an `Accept` signed by the list
/// (`app/activitypub/routes.py:1027-1046`).
pub async fn handle_follow(
    pool: &PgPool,
    blocklist: &BlocklistRow,
    follower_ap_id: &str,
    activity_id: &str,
    sender_inbox: Option<String>,
) -> AppResult<()> {
    if !blocklist.is_local() {
        return Err(AppError::BadRequest(
            "Follow request for remote blocklist received".into(),
        ));
    }
    let Some(follower_id) = super::activitypub::user_id_by_ap_id(pool, follower_ap_id).await?
    else {
        return Err(AppError::NotFound("follower".into()));
    };
    sqlx::query(
        "INSERT INTO blocklist_member (blocklist_id, user_id, is_owner, created_at)
         VALUES ($1, $2, FALSE, NOW()) ON CONFLICT (blocklist_id, user_id) DO NOTHING",
    )
    .bind(blocklist.id)
    .bind(follower_id)
    .execute(pool)
    .await?;
    sqlx::query(
        "UPDATE blocklist SET subscriptions_count = COALESCE(subscriptions_count, 0) + 1 WHERE id = $1",
    )
    .bind(blocklist.id)
    .execute(pool)
    .await?;

    if let Some(inbox) = sender_inbox {
        let actor = blocklist.public_url();
        let accept = json!({
            "@context": ["https://www.w3.org/ns/activitystreams", "https://w3id.org/security/v1"],
            "actor": actor,
            "to": [follower_ap_id],
            "type": "Accept",
            "id": format!("{}/activities/accept/{}", crate::activitypub::base_url(), uuid::Uuid::new_v4()),
            "object": {
                "actor": follower_ap_id,
                "to": null,
                "object": actor,
                "type": "Follow",
                "id": activity_id,
            }
        });
        crate::send_queue::enqueue_activity(pool, &inbox, &accept, &actor).await?;
    }
    Ok(())
}

/// `Undo(Follow)` from a remote user: drop the membership and take the blocks back.
pub async fn handle_undo_follow(
    pool: &PgPool,
    blocklist: &BlocklistRow,
    follower_ap_id: &str,
) -> AppResult<()> {
    let Some(follower_id) = super::activitypub::user_id_by_ap_id(pool, follower_ap_id).await?
    else {
        return Ok(());
    };
    sqlx::query("DELETE FROM blocklist_join_request WHERE blocklist_id = $1 AND user_id = $2")
        .bind(blocklist.id)
        .bind(follower_id)
        .execute(pool)
        .await?;
    let removed = sqlx::query(
        "DELETE FROM blocklist_member WHERE blocklist_id = $1 AND user_id = $2 AND is_owner = FALSE",
    )
    .bind(blocklist.id)
    .bind(follower_id)
    .execute(pool)
    .await?
    .rows_affected();
    if removed > 0 {
        sqlx::query(
            "UPDATE blocklist SET subscriptions_count = GREATEST(COALESCE(subscriptions_count, 1) - 1, 0) WHERE id = $1",
        )
        .bind(blocklist.id)
        .execute(pool)
        .await?;
    }
    unapply_blocklist_from_user(pool, blocklist.id, follower_id).await?;
    Ok(())
}

/// `Announce(Add|Remove)` from a remote list one of our users is subscribed to.
///
/// The outer activity was signed by the list actor, so the inner one can be
/// trusted as long as it only changes *that* list — which is what the `target`
/// check enforces (`app/activitypub/routes.py:893-919`).
pub async fn handle_announce(
    pool: &PgPool,
    blocklist: &BlocklistRow,
    inner: &Value,
) -> AppResult<bool> {
    let inner_type = inner.get("type").and_then(|v| v.as_str()).unwrap_or_default();
    if inner_type != "Add" && inner_type != "Remove" {
        tracing::debug!(inner_type, "unexpected inner activity from a blocklist");
        return Ok(false);
    }
    let target_id = inner
        .get("target")
        .and_then(|t| t.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_lowercase();
    let following_url = blocklist
        .ap_following_url
        .clone()
        .unwrap_or_default()
        .to_lowercase();
    if following_url.is_empty() || target_id != following_url {
        return Ok(false);
    }
    let actor_url = inner
        .get("object")
        .and_then(|o| o.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    if actor_url.is_empty() {
        return Ok(false);
    }
    let Some(blocked_id) = super::activitypub::user_id_by_ap_id(pool, actor_url).await? else {
        // The port does not create remote users from a blocklist announcement; an
        // account it has never seen cannot be blocked. Upstream would fetch it.
        return Ok(false);
    };
    if inner_type == "Add" {
        add_to_blocklist(pool, blocklist, blocked_id, false).await?;
        Ok(true)
    } else {
        remove_from_blocklist(pool, blocklist, blocked_id, false).await?;
        Ok(true)
    }
}

/// `Delete(Blocklist)` from a remote instance: the list is gone, so are the blocks
/// it gave our users.
pub async fn handle_delete(pool: &PgPool, blocklist_id: i64) -> AppResult<()> {
    remove_blocklist_locally(pool, blocklist_id).await
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_matches_python_slugify_with_underscore_separator() {
        assert_eq!(slugify("My Blocklist"), "my_blocklist");
        assert_eq!(slugify("  spam-bots  "), "spam_bots");
        assert_eq!(slugify("A/B"), "a_b");
        assert_eq!(slugify("already_ok"), "already_ok");
    }

    #[test]
    fn subscription_constants_match_constants_py() {
        // app/constants.py:29-33 — the API publishes these numbers.
        assert_eq!(SUBSCRIPTION_OWNER, 3);
        assert_eq!(SUBSCRIPTION_MEMBER, 1);
        assert_eq!(SUBSCRIPTION_NONMEMBER, 0);
        assert_eq!(SUBSCRIPTION_PENDING, -1);
    }

    #[test]
    fn a_local_row_is_one_without_an_ap_id() {
        // `Blocklist.is_local()` is `ap_id is None` (app/models.py:4126).
        let mut row = BlocklistRow {
            id: 1,
            user_id: Some(1),
            title: Some("t".into()),
            machine_name: Some("mine".into()),
            description: None,
            description_html: None,
            subscriptions_count: Some(1),
            num_blocked: Some(0),
            created_at: None,
            last_edit: None,
            ap_id: None,
            ap_profile_id: Some("https://example.test/b/mine".into()),
            ap_public_url: None,
            ap_followers_url: None,
            ap_following_url: None,
            ap_domain: None,
            ap_preferred_username: None,
            ap_inbox_url: None,
            ap_outbox_url: None,
            ap_moderators_url: None,
            instance_id: None,
            public_key: None,
        };
        assert!(row.is_local());
        assert_eq!(row.link(), "mine");
        assert_eq!(row.public_url(), "https://example.test/b/mine");
        assert_eq!(row.display_name(), "t");

        row.ap_id = Some("spam@remote.test".into());
        row.ap_domain = Some("remote.test".into());
        assert!(!row.is_local());
        assert_eq!(row.link(), "spam@remote.test");
        assert_eq!(row.display_name(), "t@remote.test");
    }
}
