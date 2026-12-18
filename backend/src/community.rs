use axum::{
    extract::{Path, Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request / Query DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ListCommunitiesQuery {
    pub sort: Option<String>, // new | popular | alphabetical
    pub search: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateCommunityRequest {
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub nsfw: Option<bool>,
    pub topic_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct EditCommunityRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub rules: Option<String>,
    pub nsfw: Option<bool>,
    pub nsfl: Option<bool>,
    pub content_warning: Option<String>,
    pub theme: Option<String>,
    pub local_only: Option<bool>,
    pub private: Option<bool>,
    pub restricted_to_mods: Option<bool>,
    pub new_mods_wanted: Option<bool>,
    pub searchable: Option<bool>,
    pub topic_id: Option<Option<i64>>,
    pub icon_id: Option<Option<i64>>,
    pub image_id: Option<Option<i64>>,
    pub default_layout: Option<String>,
    pub default_post_type: Option<String>,
    /// The moderator's warning, resolved into `posting_warnings` and shown to
    /// anyone posting here. Readable since it was written, and until now not
    /// writable: no request field and no column in the UPDATE, so a moderator's
    /// only route to set it was SQL, and the resolved list could only ever be
    /// empty from the application's point of view.
    pub posting_warning: Option<String>,
    /// Replaces `posting_warning` while it is non-empty; `""` clears it, which is
    /// why the column is `NOT NULL DEFAULT ''` rather than nullable.
    pub posting_warning_override: Option<String>,
    /// The hashtag a post in this community is composed with (pyfedi:
    /// `form.tags.data = community.default_hashtag`).
    pub default_hashtag: Option<String>,
    /// pyfedi v1.9.8 `put_community` accepts both (schema EditCommunityRequest).
    pub ai_generated: Option<bool>,
    pub downvote_accept_mode: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct ListMembersQuery {
    pub role: Option<i32>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct BanUserRequest {
    pub reason: Option<String>,
    pub banned_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
pub struct ReportCommunityRequest {
    pub reasons: String,
    pub description: Option<String>,
}

// ---------------------------------------------------------------------------
// Response DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct CommunityListResponse {
    pub communities: Vec<CommunityResponse>,
    pub total: i64,
}

#[derive(Debug, Serialize)]
pub struct CommunityResponse {
    pub id: i64,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub icon_id: Option<i64>,
    pub image_id: Option<i64>,
    pub owner_id: Option<i64>,
    pub owner_name: Option<String>,
    pub subscriptions_count: i32,
    pub post_count: i32,
    pub active_weekly: i32,
    pub post_reply_count: i32,
    pub nsfw: bool,
    pub nsfl: bool,
    pub rules: Option<String>,
    pub content_warning: Option<String>,
    /// The moderator's warning for this community ('' = none). pyfedi stores
    /// this as text and shows it on the create-post page; see
    /// `effective_posting_warnings` for how it combines with the override and
    /// the instance's own warning.
    pub posting_warning: String,
    /// Replaces `posting_warning` when non-empty.
    pub posting_warning_override: String,
    /// Hashtag appended to new posts in this community, if the client wants to
    /// prefill one (pyfedi: `form.tags.data = community.default_hashtag`).
    pub default_hashtag: String,
    /// The warnings to show a poster *before* they post, in display order:
    /// the community's own (override wins), then the hosting instance's. Empty
    /// when there is nothing to warn about. Resolved here rather than left to
    /// each client so the order cannot be got wrong twice.
    pub posting_warnings: Vec<String>,
    pub theme: Option<String>,
    pub local_only: bool,
    pub private: bool,
    pub restricted_to_mods: bool,
    pub new_mods_wanted: bool,
    pub searchable: bool,
    pub topic_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub last_active: DateTime<Utc>,
    pub is_member: Option<bool>,
    pub user_role: Option<i32>,
    pub is_blocked: Option<bool>,
}

#[derive(Debug, sqlx::FromRow)]
struct CommunityRow {
    id: i64,
    name: String,
    /// Nullable **in upstream** too (`Community.title = db.Column(db.String(256))`, no
    /// `nullable=False`), so a remote actor that arrives without a `name` stores NULL —
    /// and a template renders that as empty, while a non-`Option` decode here returned
    /// **500 for the whole community list**. One nameless federated actor could take
    /// the listing down for everyone; observed exactly that way, as
    /// `ColumnDecode { index: "\"title\"", source: UnexpectedNullError }` in the server
    /// log with two NULL rows in the database. Decoded permissively on purpose: making
    /// the column NOT NULL would be a deviation, since upstream permits the value.
    title: Option<String>,
    description: Option<String>,
    icon_id: Option<i64>,
    image_id: Option<i64>,
    user_id: Option<i64>,
    subscriptions_count: i32,
    post_count: i32,
    /// Members seen in the last seven days — pyfedi's `community.active_weekly`,
    /// counted here because nothing in this port maintains the column.
    active_weekly: i32,
    /// Non-deleted replies in the community (`community.post_reply_count`).
    post_reply_count: i32,
    nsfw: bool,
    nsfl: bool,
    rules: Option<String>,
    content_warning: Option<String>,
    posting_warning: String,
    posting_warning_override: String,
    default_hashtag: Option<String>,
    theme: Option<String>,
    local_only: bool,
    private: bool,
    encrypted: bool,
    restricted_to_mods: bool,
    new_mods_wanted: bool,
    searchable: bool,
    topic_id: Option<i64>,
    created_at: DateTime<Utc>,
    last_active: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct MemberResponse {
    pub user_id: i64,
    pub username: String,
    pub role: i32,
    pub joined: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct MemberRow {
    user_id: i64,
    username: String,
    role: i32,
    joined: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct CountRow {
    count: i64,
}

#[derive(Debug, Serialize)]
pub struct BlockResponse {
    pub blocked: bool,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
    pub message: String,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Build the owner name from the user table given an optional user_id.
async fn fetch_owner_name(pool: &PgPool, user_id: Option<i64>) -> Option<String> {
    let uid = user_id?;
    sqlx::query_scalar::<_, String>(r#"SELECT user_name FROM "user" WHERE id = $1"#)
        .bind(uid)
        .fetch_optional(pool)
        .await
        .unwrap_or(None)
}

/// Fetch the full community row by id.
async fn fetch_community_by_id(pool: &PgPool, id: i64) -> AppResult<CommunityRow> {
    sqlx::query_as::<_, CommunityRow>(
        r#"
        SELECT id, name, title, description, icon_id, image_id, user_id,
               -- Counted, not read: neither stored column is maintained by any write
               -- path, so the numbers come from the rows they claim to describe.
               (SELECT COUNT(*) FROM community_member cm
                 WHERE cm.community_id = community.id)::int AS subscriptions_count,
               (SELECT COUNT(*) FROM post p
                 WHERE p.community_id = community.id AND p.deleted = FALSE)::int AS post_count,
               -- Same reasoning as above: `community.active_weekly` is filled by a
               -- job this port does not run, and `community.post_reply_count` is a
               -- counter that some write paths move and others do not. pyfedi shows
               -- `community.active_weekly` and `community.post_reply_count`
               -- (`list_communities.html:318-330`), so they are counted here: the
               -- number that appears is the one the rows support.
               (SELECT COUNT(DISTINCT cm.user_id) FROM community_member cm
                  JOIN "user" u ON u.id = cm.user_id
                 WHERE cm.community_id = community.id
                   AND u.last_seen > NOW() - INTERVAL '7 days')::int AS active_weekly,
               (SELECT COUNT(*) FROM post_reply pr
                 WHERE pr.community_id = community.id AND pr.deleted = FALSE)::int AS post_reply_count,
               nsfw, nsfl, rules,
               content_warning, posting_warning, posting_warning_override,
               default_hashtag, theme, local_only, private, encrypted,
               restricted_to_mods, new_mods_wanted, searchable,
               topic_id, created_at, last_active
        FROM community
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Community not found".into()))
}

/// The remote identity of a community, if it is a mirrored (remote) one.
///
/// Returns the actor url the peer published and the inbox to deliver to. A
/// **local** community has `ap_id IS NULL` and neither — there is nobody to
/// tell.
async fn community_remote_identity(
    pool: &PgPool,
    id: i64,
) -> AppResult<Option<(String, String)>> {
    let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        r#"
        SELECT ap_id, ap_profile_id, ap_inbox_url FROM community WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some((ap_id, profile, inbox)) = row else {
        return Ok(None);
    };
    if ap_id.is_none() {
        // A local community: membership is local bookkeeping, no peer to notify.
        return Ok(None);
    }
    let Some(inbox) = inbox.filter(|i| !i.is_empty()) else {
        return Ok(None);
    };
    // The url the peer published for itself is what a Follow must name back to
    // it. `ap_profile_id` is that url; `ap_public_url` is what this instance
    // computed for the peer, which is the same string in practice but is not
    // guaranteed to be.
    let object = profile
        .or(ap_id)
        .ok_or_else(|| anyhow::anyhow!("remote community has no actor url"))?;
    Ok(Some((object, inbox)))
}

/// Tell a remote community that a local user joined it, or left it.
///
/// Upstream sends a `Follow` when a local user joins a remote community
/// (`app/community/routes.py:884-893`) and an `Undo{Follow}` when they leave
/// (`app/community/routes.py:947-957`). Without these, the membership row
/// exists here and the remote community never learns of it — the peer's copy
/// of the subscriber list stays wrong, and the peer keeps delivering posts to
/// a user who has left.
///
/// A failure to enqueue is **not** a failure of the join: the local effect has
/// already happened and is committed. Upstream sends the activity *after*
/// committing the membership too (`app/community/routes.py:881-893`), and
/// treats a failed send as a delivery problem, not a request failure. So the
/// error is logged and the local action stands.
async fn announce_community_membership_change(
    pool: &PgPool,
    user_id: i64,
    community_id: i64,
    joined: bool,
) {
    let identity = match community_remote_identity(pool, community_id).await {
        Ok(Some(i)) => i,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(
                community_id,
                error = %e,
                "could not read the remote identity of the community to notify"
            );
            return;
        }
    };
    let (object, _inbox) = identity;
    let kind = crate::activitypub::TargetKind::Community;
    let result = if joined {
        crate::activitypub::enqueue_follow_to(pool, user_id, &object, kind).await
    } else {
        crate::activitypub::enqueue_undo_follow(pool, user_id, &object, kind).await
    };
    if let Err(e) = result {
        tracing::warn!(
            community_id,
            user_id,
            joined,
            error = %e,
            "membership change applied locally but its ActivityPub notice could not be queued"
        );
    }
}

/// Fetch the full community row by name.
async fn fetch_community_by_name(pool: &PgPool, name: &str) -> AppResult<CommunityRow> {
    sqlx::query_as::<_, CommunityRow>(
        r#"
        SELECT id, name, title, description, icon_id, image_id, user_id,
               -- Counted, not read: neither stored column is maintained by any write
               -- path, so the numbers come from the rows they claim to describe.
               (SELECT COUNT(*) FROM community_member cm
                 WHERE cm.community_id = community.id)::int AS subscriptions_count,
               (SELECT COUNT(*) FROM post p
                 WHERE p.community_id = community.id AND p.deleted = FALSE)::int AS post_count,
               -- Same reasoning as above: `community.active_weekly` is filled by a
               -- job this port does not run, and `community.post_reply_count` is a
               -- counter that some write paths move and others do not. pyfedi shows
               -- `community.active_weekly` and `community.post_reply_count`
               -- (`list_communities.html:318-330`), so they are counted here: the
               -- number that appears is the one the rows support.
               (SELECT COUNT(DISTINCT cm.user_id) FROM community_member cm
                  JOIN "user" u ON u.id = cm.user_id
                 WHERE cm.community_id = community.id
                   AND u.last_seen > NOW() - INTERVAL '7 days')::int AS active_weekly,
               (SELECT COUNT(*) FROM post_reply pr
                 WHERE pr.community_id = community.id AND pr.deleted = FALSE)::int AS post_reply_count,
               nsfw, nsfl, rules,
               content_warning, posting_warning, posting_warning_override,
               default_hashtag, theme, local_only, private, encrypted,
               restricted_to_mods, new_mods_wanted, searchable,
               topic_id, created_at, last_active
        FROM community
        WHERE name = $1
        "#,
    )
    .bind(name)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Community not found".into()))
}

/// Build a CommunityResponse from a CommunityRow, optionally enriching with
/// member status and block status for an authenticated user.
async fn build_community_response(
    pool: &PgPool,
    row: &CommunityRow,
    auth: Option<&AuthUser>,
) -> AppResult<CommunityResponse> {
    let owner_name = fetch_owner_name(pool, row.user_id).await;

    let (is_member, user_role, is_blocked) = if let Some(user) = auth {
        let member = sqlx::query_scalar::<_, Option<i32>>(
            r#"SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2"#,
        )
        .bind(user.user_id)
        .bind(row.id)
        .fetch_optional(pool)
        .await?;

        let blocked = sqlx::query_scalar::<_, bool>(
            r#"SELECT EXISTS(SELECT 1 FROM community_block WHERE user_id = $1 AND community_id = $2)"#,
        )
        .bind(user.user_id)
        .bind(row.id)
        .fetch_one(pool)
        .await
        .unwrap_or(false);

        (Some(member.is_some()), member.flatten(), Some(blocked))
    } else {
        (None, None, None)
    };

    // pyfedi reads `community.instance.posting_warning` on the create-post page.
    // Resolved per request rather than stored on the row so that an admin
    // changing the instance warning takes effect immediately.
    let instance_warning = posting_warning_for_community_instance(pool, row.id).await?;

    Ok(CommunityResponse {
        id: row.id,
        name: row.name.clone(),
        title: row.title.clone().unwrap_or_default(),
        description: row.description.clone(),
        icon_id: row.icon_id,
        image_id: row.image_id,
        owner_id: row.user_id,
        owner_name,
        subscriptions_count: row.subscriptions_count,
        post_count: row.post_count,
        active_weekly: row.active_weekly,
        post_reply_count: row.post_reply_count,
        nsfw: row.nsfw,
        nsfl: row.nsfl,
        rules: row.rules.clone(),
        content_warning: row.content_warning.clone(),
        posting_warning: row.posting_warning.clone(),
        posting_warning_override: row.posting_warning_override.clone(),
        default_hashtag: row.default_hashtag.clone().unwrap_or_default(),
        posting_warnings: effective_posting_warnings(
            &row.posting_warning_override,
            &row.posting_warning,
            &instance_warning,
        ),
        theme: row.theme.clone(),
        local_only: row.local_only,
        private: row.private,
        restricted_to_mods: row.restricted_to_mods,
        new_mods_wanted: row.new_mods_wanted,
        searchable: row.searchable,
        topic_id: row.topic_id,
        created_at: row.created_at,
        last_active: row.last_active,
        is_member,
        user_role,
        is_blocked,
    })
}

/// Determine a user's role in a community. Returns None if not a member.
async fn user_role(pool: &PgPool, user_id: i64, community_id: i64) -> AppResult<Option<i32>> {
    let role = sqlx::query_scalar::<_, Option<i32>>(
        r#"SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2"#,
    )
    .bind(user_id)
    .bind(community_id)
    .fetch_optional(pool)
    .await?;
    Ok(role.flatten())
}

/// The warnings a poster should see before posting in this community, in the
/// order pyfedi shows them.
///
/// pyfedi `app/community/routes.py`, on the create-post page: it flashes
/// `posting_warning_override or posting_warning` — the override *replaces* the
/// community's own warning rather than adding to it — and then, if the instance
/// hosting the community has its own warning, flashes that too. Both can be
/// shown at once, so this returns a list rather than one string.
///
/// Empty strings are dropped: an empty warning is not a warning, and returning
/// `[""]` would have every client render an empty banner. Nothing is trimmed or
/// otherwise rewritten — the moderator's text is shown as authored.
pub fn effective_posting_warnings(
    community_override: &str,
    community_warning: &str,
    instance_warning: &str,
) -> Vec<String> {
    let community = if community_override.is_empty() {
        community_warning
    } else {
        community_override
    };

    let mut warnings = Vec::new();
    if !community.is_empty() {
        warnings.push(community.to_string());
    }
    if !instance_warning.is_empty() {
        warnings.push(instance_warning.to_string());
    }
    warnings
}

/// The posting warning on the instance that hosts this community.
///
/// pyfedi reads `community.instance.posting_warning`. In this port a *local*
/// community has `instance_id IS NULL` (checked against the dev database: every
/// local community, and the only two instance rows are the local one and
/// `example.org`), so the local instance row — found by the configured `DOMAIN`,
/// exactly as the ActivityPub code finds it — is the fallback. That is what
/// makes an admin's site-wide warning reach posters in local communities, which
/// is the case pyfedi's own row exists to serve.
///
/// A community that *does* link an instance uses that instance's warning even
/// when it is empty: a remote instance's silence must not be filled in with the
/// local site's warning.
pub(crate) async fn posting_warning_for_community_instance(
    pool: &PgPool,
    community_id: i64,
) -> AppResult<String> {
    // `stored_domain`, not the published base: this is a lookup key. Reading the
    // environment here directly is how the alpha view came to answer the same
    // question differently.
    let domain = crate::config::stored_domain();

    let warning = sqlx::query_scalar::<_, Option<String>>(
        r#"
        SELECT COALESCE(
            (SELECT i.posting_warning FROM instance i WHERE i.id = c.instance_id),
            (SELECT i.posting_warning FROM instance i WHERE i.domain = $2)
        )
        FROM community c
        WHERE c.id = $1
        "#,
    )
    .bind(community_id)
    .bind(&domain)
    .fetch_optional(pool)
    .await?
    .flatten();

    Ok(warning.unwrap_or_default())
}

/// Ensure the user is owner (role=3) or moderator (role >= 2) of the community.
/// Returns the role on success.
async fn require_mod_or_owner(pool: &PgPool, user_id: i64, community_id: i64) -> AppResult<i32> {
    let role = user_role(pool, user_id, community_id)
        .await?
        .ok_or_else(|| AppError::Forbidden("Forbidden".to_string()))?;
    if role < 2 {
        return Err(AppError::Forbidden("Forbidden".to_string()));
    }
    Ok(role)
}

/// Ensure the user is owner (role=3) of the community.
async fn require_owner(pool: &PgPool, user_id: i64, community_id: i64) -> AppResult<()> {
    let role = user_role(pool, user_id, community_id)
        .await?
        .ok_or_else(|| AppError::Forbidden("Forbidden".to_string()))?;
    if role != 3 {
        return Err(AppError::Forbidden("Forbidden".to_string()));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. GET /api/communities — List communities
// ---------------------------------------------------------------------------
pub async fn list(
    State(pool): State<PgPool>,
    Query(params): Query<ListCommunitiesQuery>,
) -> AppResult<Json<CommunityListResponse>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1) * per_page;

    // `list_communities.html:200-285`: every column header is a submit button
    // whose value is `<column> <asc|desc>`, so the listing has to accept that
    // vocabulary. The names are the reference's; the whitelist is exhaustive, so
    // nothing from the query string reaches the SQL.
    let sort_clause = match params.sort.as_deref() {
        Some("title asc") => "name ASC",
        Some("title desc") => "name DESC",
        Some("active_weekly asc") => "active_weekly ASC",
        Some("active_weekly desc") => "active_weekly DESC",
        Some("post_count asc") => "post_count ASC",
        Some("post_count desc") => "post_count DESC",
        Some("post_reply_count asc") => "post_reply_count ASC",
        Some("post_reply_count desc") => "post_reply_count DESC",
        Some("last_active asc") => "last_active ASC",
        Some("last_active desc") => "last_active DESC",
        Some("created_at asc") => "created_at ASC",
        Some("created_at desc") => "created_at DESC",
        Some("popular") => "subscriptions_count DESC",
        Some("alphabetical") => "name ASC",
        _ => "created_at DESC", // default: new
    };

    // Count query
    let count_query = if let Some(ref search) = params.search {
        let pattern = format!("%{}%", search);
        sqlx::query_as::<_, CountRow>(
            r#"SELECT COUNT(*) as count FROM community WHERE name ILIKE $1 AND banned = FALSE AND searchable = TRUE"#,
        )
        .bind(&pattern)
        .fetch_one(&pool)
        .await?
    } else {
        sqlx::query_as::<_, CountRow>(
            r#"SELECT COUNT(*) as count FROM community WHERE banned = FALSE AND searchable = TRUE"#,
        )
        .fetch_one(&pool)
        .await?
    };

    // Data query
    let data_query = if let Some(ref search) = params.search {
        let _pattern = format!("%{}%", search);
        format!(
            r#"
            SELECT id, name, title, description, icon_id, image_id, user_id,
                   -- Counted, not read: neither stored column is maintained by any write
                   -- path, so the numbers come from the rows they claim to describe.
                   (SELECT COUNT(*) FROM community_member cm
                     WHERE cm.community_id = community.id)::int AS subscriptions_count,
                   (SELECT COUNT(*) FROM post p
                     WHERE p.community_id = community.id AND p.deleted = FALSE)::int AS post_count,
               -- Same reasoning as above: `community.active_weekly` is filled by a
               -- job this port does not run, and `community.post_reply_count` is a
               -- counter that some write paths move and others do not. pyfedi shows
               -- `community.active_weekly` and `community.post_reply_count`
               -- (`list_communities.html:318-330`), so they are counted here: the
               -- number that appears is the one the rows support.
               (SELECT COUNT(DISTINCT cm.user_id) FROM community_member cm
                  JOIN "user" u ON u.id = cm.user_id
                 WHERE cm.community_id = community.id
                   AND u.last_seen > NOW() - INTERVAL '7 days')::int AS active_weekly,
               (SELECT COUNT(*) FROM post_reply pr
                 WHERE pr.community_id = community.id AND pr.deleted = FALSE)::int AS post_reply_count,
               nsfw, nsfl, rules,
                   content_warning, posting_warning, posting_warning_override,
                   default_hashtag, theme, local_only, private, encrypted,
                   restricted_to_mods, new_mods_wanted, searchable,
                   topic_id, created_at, last_active
            FROM community
            WHERE name ILIKE $1 AND banned = FALSE AND searchable = TRUE
            ORDER BY {sort_clause}
            LIMIT $2 OFFSET $3
            "#,
        )
    } else {
        format!(
            r#"
            SELECT id, name, title, description, icon_id, image_id, user_id,
                   -- Counted, not read: neither stored column is maintained by any write
                   -- path, so the numbers come from the rows they claim to describe.
                   (SELECT COUNT(*) FROM community_member cm
                     WHERE cm.community_id = community.id)::int AS subscriptions_count,
                   (SELECT COUNT(*) FROM post p
                     WHERE p.community_id = community.id AND p.deleted = FALSE)::int AS post_count,
               -- Same reasoning as above: `community.active_weekly` is filled by a
               -- job this port does not run, and `community.post_reply_count` is a
               -- counter that some write paths move and others do not. pyfedi shows
               -- `community.active_weekly` and `community.post_reply_count`
               -- (`list_communities.html:318-330`), so they are counted here: the
               -- number that appears is the one the rows support.
               (SELECT COUNT(DISTINCT cm.user_id) FROM community_member cm
                  JOIN "user" u ON u.id = cm.user_id
                 WHERE cm.community_id = community.id
                   AND u.last_seen > NOW() - INTERVAL '7 days')::int AS active_weekly,
               (SELECT COUNT(*) FROM post_reply pr
                 WHERE pr.community_id = community.id AND pr.deleted = FALSE)::int AS post_reply_count,
               nsfw, nsfl, rules,
                   content_warning, posting_warning, posting_warning_override,
                   default_hashtag, theme, local_only, private, encrypted,
                   restricted_to_mods, new_mods_wanted, searchable,
                   topic_id, created_at, last_active
            FROM community
            WHERE banned = FALSE AND searchable = TRUE
            ORDER BY {sort_clause}
            LIMIT $1 OFFSET $2
            "#,
        )
    };

    let rows: Vec<CommunityRow> = if let Some(ref search) = params.search {
        let pattern = format!("%{}%", search);
        sqlx::query_as::<_, CommunityRow>(&data_query)
            .bind(&pattern)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&pool)
            .await?
    } else {
        sqlx::query_as::<_, CommunityRow>(&data_query)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&pool)
            .await?
    };

    let mut communities = Vec::with_capacity(rows.len());
    for row in &rows {
        let resp = build_community_response(&pool, row, None).await?;
        communities.push(resp);
    }

    Ok(Json(CommunityListResponse {
        communities,
        total: count_query.count,
    }))
}

// ---------------------------------------------------------------------------
// 2. GET /api/communities/:name — Get community by name
// ---------------------------------------------------------------------------
pub async fn get_by_name(
    State(pool): State<PgPool>,
    Path(name): Path<String>,
    auth: OptionalAuthUser,
) -> AppResult<Json<CommunityResponse>> {
    let row = fetch_community_by_name(&pool, &name).await?;
    let resp = build_community_response(&pool, &row, auth.0.as_ref()).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 3. POST /api/communities — Create community (REQUIRES AUTH)
// ---------------------------------------------------------------------------
pub async fn create(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<CreateCommunityRequest>,
) -> AppResult<Json<CommunityResponse>> {
    // Validate name
    if req.name.len() < 3 || req.name.len() > 255 {
        return Err(AppError::Validation(
            "Community name must be 3-255 characters".into(),
        ));
    }
    if req.name.contains(' ') {
        return Err(AppError::Validation(
            "Community name must not contain spaces".into(),
        ));
    }
    if req.title.is_empty() {
        return Err(AppError::Validation(
            "Community title must not be empty".into(),
        ));
    }

    // Check uniqueness
    let exists =
        sqlx::query_scalar::<_, bool>(r#"SELECT EXISTS(SELECT 1 FROM community WHERE name = $1)"#)
            .bind(&req.name)
            .fetch_one(&pool)
            .await?;
    if exists {
        return Err(AppError::Conflict("Community name already taken".into()));
    }

    // Insert community — user_id is the owner
    //
    // instance_id is stamped for the same reason as in the alpha route: the
    // community listing filters communities by instance, and upstream's filter
    // has no NULL allowance, so a community with no instance_id is one a
    // reader who blocked any instance cannot see.
    let local_instance = crate::post::stamp_local_instance(&mut *pool.acquire().await?).await?;
    let row = sqlx::query_as::<_, CommunityRow>(
        r#"
        INSERT INTO community (name, title, description, nsfw, topic_id, user_id, instance_id, created_at, last_active)
        VALUES ($1, $2, $3, $4, $5, $6, $7, NOW(), NOW())
        RETURNING id, name, title, description, icon_id, image_id, user_id,
                  -- Counted, not read: neither stored column is maintained by any write
                  -- path, so the numbers come from the rows they claim to describe.
                  (SELECT COUNT(*) FROM community_member cm
                    WHERE cm.community_id = community.id)::int AS subscriptions_count,
                  (SELECT COUNT(*) FROM post p
                    WHERE p.community_id = community.id AND p.deleted = FALSE)::int AS post_count,
               -- Same reasoning as above: `community.active_weekly` is filled by a
               -- job this port does not run, and `community.post_reply_count` is a
               -- counter that some write paths move and others do not. pyfedi shows
               -- `community.active_weekly` and `community.post_reply_count`
               -- (`list_communities.html:318-330`), so they are counted here: the
               -- number that appears is the one the rows support.
               (SELECT COUNT(DISTINCT cm.user_id) FROM community_member cm
                  JOIN "user" u ON u.id = cm.user_id
                 WHERE cm.community_id = community.id
                   AND u.last_seen > NOW() - INTERVAL '7 days')::int AS active_weekly,
               (SELECT COUNT(*) FROM post_reply pr
                 WHERE pr.community_id = community.id AND pr.deleted = FALSE)::int AS post_reply_count,
               nsfw, nsfl, rules,
                  content_warning, posting_warning, posting_warning_override,
                  default_hashtag, theme, local_only, private, encrypted,
                  restricted_to_mods, new_mods_wanted, searchable,
                  topic_id, created_at, last_active
        "#,
    )
    .bind(&req.name)
    .bind(&req.title)
    .bind(&req.description)
    .bind(req.nsfw.unwrap_or(false))
    .bind(req.topic_id)
    .bind(auth_user.user_id)
    .bind(local_instance)
    .fetch_one(&pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db_err) => {
            if db_err.constraint().map(|c| c.contains("unique")).unwrap_or(false) {
                AppError::Conflict("Community name already taken".into())
            } else {
                AppError::Database(e)
            }
        }
        _ => AppError::Database(e),
    })?;

    // Add creator as owner (role=3) in community_member
    sqlx::query(
        r#"
        INSERT INTO community_member (user_id, community_id, role, joined)
        VALUES ($1, $2, 3, NOW())
        "#,
    )
    .bind(auth_user.user_id)
    .bind(row.id)
    .execute(&pool)
    .await?;

    // subscriptions_count is already 0 from the default, which is correct
    // for the initial insert (owner membership is counted via community_member).

    // ── ActivityPub: provision a keypair + AP identity for the new community ──
    crate::activitypub::provision_local_actor(&pool, "community", row.id).await?;

    let resp = build_community_response(&pool, &row, Some(&auth_user)).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 4. PUT /api/communities/:id — Edit community (REQUIRES AUTH, owner or mod)
// ---------------------------------------------------------------------------
/// The width of `community.default_hashtag` (`VARCHAR(75)`), shared with the inbound
/// ActivityPub path so the two write directions cannot drift apart.
pub const DEFAULT_HASHTAG_MAX: usize = 75;

/// The three length-constrained columns this route writes, checked the way upstream's form
/// for **this** surface checks them.
///
/// The port has two community write routes and upstream has two forms, and the two disagree
/// in the same way — which is why this route accepts an empty `posting_warning` and
/// `/settings` refuses one shorter than three characters:
///
/// * `community/forms.py:27` (create) and `:88` (edit): `posting_warning` with
///   `Length(max=512)` alone, and `:119` with `default_hashtag` as
///   `Optional(), Length(max=75)`.
/// * `admin/forms.py:183-184`: `posting_warning` and `posting_warning_override` with
///   `Optional(), Length(min=3, max=512)` / `Length(min=0, max=512)`.
///
/// Counted in CHARACTERS, not bytes: the columns are `VARCHAR(n)`, which counts characters,
/// so a 500-character warning with accents fits the column and must not be refused here.
///
/// Reproduced before this existed: a 76-character `default_hashtag` POSTed to this route came
/// back `HTTP 500 {"error":"Database error"}` — Postgres refusing
/// `value too long for type character varying(75)` — so a moderator who pasted a long tag got
/// a server error where upstream's form shows them a message.
fn check_edit_limits(req: &EditCommunityRequest) -> AppResult<()> {
    if let Some(tag) = req.default_hashtag.as_deref() {
        if tag.chars().count() > DEFAULT_HASHTAG_MAX {
            return Err(AppError::Validation(format!(
                "default_hashtag must be at most {} characters",
                DEFAULT_HASHTAG_MAX
            )));
        }
    }
    if let Some(warning) = req.posting_warning.as_deref() {
        if warning.chars().count() > 512 {
            return Err(AppError::Validation(
                "posting_warning must be at most 512 characters".to_string(),
            ));
        }
    }
    if let Some(override_text) = req.posting_warning_override.as_deref() {
        if override_text.chars().count() > 512 {
            return Err(AppError::Validation(
                "posting_warning_override must be at most 512 characters".to_string(),
            ));
        }
    }
    Ok(())
}

pub async fn edit(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
    Json(req): Json<EditCommunityRequest>,
) -> AppResult<Json<CommunityResponse>> {
    require_mod_or_owner(&pool, auth_user.user_id, id).await?;
    // After authorisation, not before: a validation message is information about the request
    // and should not reach a caller who is not allowed to make it.
    check_edit_limits(&req)?;

    // Build dynamic UPDATE using COALESCE to preserve existing values
    let row = sqlx::query_as::<_, CommunityRow>(
        r#"
        UPDATE community SET
            title          = COALESCE($2, title),
            description    = COALESCE($3, description),
            rules          = COALESCE($4, rules),
            nsfw           = COALESCE($5, nsfw),
            nsfl           = COALESCE($6, nsfl),
            content_warning = COALESCE($7, content_warning),
            theme          = COALESCE($8, theme),
            local_only     = COALESCE($9, local_only),
            private        = COALESCE($10, private),
            restricted_to_mods = COALESCE($11, restricted_to_mods),
            new_mods_wanted = COALESCE($12, new_mods_wanted),
            searchable     = COALESCE($13, searchable),
            topic_id       = $14,
            icon_id        = $15,
            image_id       = $16,
            default_layout = COALESCE($17, default_layout),
            default_post_type = COALESCE($18, default_post_type),
            posting_warning = COALESCE($19, posting_warning),
            posting_warning_override = COALESCE($20, posting_warning_override),
            default_hashtag = COALESCE($21, default_hashtag),
            ai_generated = COALESCE($22, ai_generated),
            downvote_accept_mode = COALESCE($23, downvote_accept_mode),
            last_active    = NOW()
        WHERE id = $1
        RETURNING id, name, title, description, icon_id, image_id, user_id,
                  -- Counted, not read: neither stored column is maintained by any write
                  -- path, so the numbers come from the rows they claim to describe.
                  (SELECT COUNT(*) FROM community_member cm
                    WHERE cm.community_id = community.id)::int AS subscriptions_count,
                  (SELECT COUNT(*) FROM post p
                    WHERE p.community_id = community.id AND p.deleted = FALSE)::int AS post_count,
               -- Same reasoning as above: `community.active_weekly` is filled by a
               -- job this port does not run, and `community.post_reply_count` is a
               -- counter that some write paths move and others do not. pyfedi shows
               -- `community.active_weekly` and `community.post_reply_count`
               -- (`list_communities.html:318-330`), so they are counted here: the
               -- number that appears is the one the rows support.
               (SELECT COUNT(DISTINCT cm.user_id) FROM community_member cm
                  JOIN "user" u ON u.id = cm.user_id
                 WHERE cm.community_id = community.id
                   AND u.last_seen > NOW() - INTERVAL '7 days')::int AS active_weekly,
               (SELECT COUNT(*) FROM post_reply pr
                 WHERE pr.community_id = community.id AND pr.deleted = FALSE)::int AS post_reply_count,
               nsfw, nsfl, rules,
                  content_warning, posting_warning, posting_warning_override,
                  default_hashtag, theme, local_only, private, encrypted,
                  restricted_to_mods, new_mods_wanted, searchable,
                  topic_id, created_at, last_active
        "#,
    )
    .bind(id)
    .bind(&req.title)
    .bind(&req.description)
    .bind(&req.rules)
    .bind(req.nsfw)
    .bind(req.nsfl)
    .bind(&req.content_warning)
    .bind(&req.theme)
    .bind(req.local_only)
    .bind(req.private)
    .bind(req.restricted_to_mods)
    .bind(req.new_mods_wanted)
    .bind(req.searchable)
    .bind(req.topic_id)
    .bind(req.icon_id)
    .bind(req.image_id)
    .bind(&req.default_layout)
    .bind(&req.default_post_type)
    .bind(&req.posting_warning)
    .bind(&req.posting_warning_override)
    .bind(&req.default_hashtag)
    .bind(req.ai_generated)
    .bind(req.downvote_accept_mode)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Community not found".into()))?;

    // ── ActivityPub: an edited community must reach the followers that mirror it ──
    crate::activitypub::enqueue_community_update(&pool, id).await?;

    let resp = build_community_response(&pool, &row, Some(&auth_user)).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 5. DELETE /api/communities/:id — Delete community (REQUIRES AUTH, owner)
// ---------------------------------------------------------------------------
pub async fn delete_community(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    require_owner(&pool, auth_user.user_id, id).await?;

    // Check if community has posts — soft delete if so.
    //
    // This asked the *stored* `post_count`, which nothing maintains and so was
    // always 0: a community with posts took the hard-delete branch and lost
    // them. A stale counter stops being a display bug the moment a destructive
    // branch reads it.
    let post_count = sqlx::query_scalar::<_, i64>(
        r#"SELECT COUNT(*) FROM post WHERE community_id = $1 AND deleted = FALSE"#,
    )
    .bind(id)
    .fetch_one(&pool)
    .await?;

    // ── ActivityPub: tell the community's remote followers it is gone. Before the local delete,
    // not after: the hard-delete branch below removes the row, and the builder reads the
    // community's published id from it. ──
    crate::activitypub::enqueue_community_delete(&pool, id).await?;

    if post_count > 0 {
        // Soft delete: mark as banned/deleted, keep data for archival
        sqlx::query(
            r#"
            UPDATE community
            SET banned = TRUE,
                searchable = FALSE,
                name = name || '_deleted_' || EXTRACT(EPOCH FROM NOW())::BIGINT,
                last_active = NOW()
            WHERE id = $1
            "#,
        )
        .bind(id)
        .execute(&pool)
        .await?;
    } else {
        // Hard delete: no *live* content to preserve.
        //
        // The posts are deleted with the community rather than left behind:
        // `post.community_id` is `ON DELETE SET NULL`, so deleting the
        // community row would orphan every post that referenced it, and an
        // orphan post is a post with no community -- a row that no listing can
        // show and no moderation query can find. Upstream deletes them
        // together for the same reason (`Community.delete_dependencies`,
        // `app/models.py`).
        //
        // `post_count` above counts only undeleted posts, so soft-deleted
        // ones can still reference this community; they are removed here too,
        // for the same reason.
        sqlx::query("DELETE FROM post_reply WHERE post_id IN (SELECT id FROM post WHERE community_id = $1)")
            .bind(id)
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM post WHERE community_id = $1")
            .bind(id)
            .execute(&pool)
            .await?;
        sqlx::query(r#"DELETE FROM community WHERE id = $1"#)
            .bind(id)
            .execute(&pool)
            .await?;
    }

    Ok(Json(SuccessResponse {
        success: true,
        message: "Community deleted".into(),
    }))
}

// ---------------------------------------------------------------------------
// 6. POST /api/communities/:id/join — Join community (REQUIRES AUTH)
// ---------------------------------------------------------------------------
pub async fn join(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    // Verify community exists and is not banned
    let community = sqlx::query_as::<_, CommunityRow>(
        r#"
        SELECT id, name, title, description, icon_id, image_id, user_id,
               -- Counted, not read: neither stored column is maintained by any write
               -- path, so the numbers come from the rows they claim to describe.
               (SELECT COUNT(*) FROM community_member cm
                 WHERE cm.community_id = community.id)::int AS subscriptions_count,
               (SELECT COUNT(*) FROM post p
                 WHERE p.community_id = community.id AND p.deleted = FALSE)::int AS post_count,
               -- Same reasoning as above: `community.active_weekly` is filled by a
               -- job this port does not run, and `community.post_reply_count` is a
               -- counter that some write paths move and others do not. pyfedi shows
               -- `community.active_weekly` and `community.post_reply_count`
               -- (`list_communities.html:318-330`), so they are counted here: the
               -- number that appears is the one the rows support.
               (SELECT COUNT(DISTINCT cm.user_id) FROM community_member cm
                  JOIN "user" u ON u.id = cm.user_id
                 WHERE cm.community_id = community.id
                   AND u.last_seen > NOW() - INTERVAL '7 days')::int AS active_weekly,
               (SELECT COUNT(*) FROM post_reply pr
                 WHERE pr.community_id = community.id AND pr.deleted = FALSE)::int AS post_reply_count,
               nsfw, nsfl, rules,
               content_warning, posting_warning, posting_warning_override,
               default_hashtag, theme, local_only, private, encrypted,
               restricted_to_mods, new_mods_wanted, searchable,
               topic_id, created_at, last_active
        FROM community
        WHERE id = $1 AND banned = FALSE
        "#,
    )
    .bind(id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Community not found".into()))?;

    // Check if already a member
    let already_member = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM community_member WHERE user_id = $1 AND community_id = $2)"#,
    )
    .bind(auth_user.user_id)
    .bind(id)
    .fetch_one(&pool)
    .await?;

    if already_member {
        return Err(AppError::Conflict(
            "Already a member of this community".into(),
        ));
    }

    // Check if banned
    let ban = sqlx::query(
        r#"
        SELECT banned_until FROM community_ban
        WHERE user_id = $1 AND community_id = $2
        "#,
    )
    .bind(auth_user.user_id)
    .bind(id)
    .fetch_optional(&pool)
    .await?;

    if let Some(ban_row) = ban {
        // Check if ban has expired
        let banned_until: Option<DateTime<Utc>> = ban_row.get("banned_until");
        match banned_until {
            Some(until) if until > Utc::now() => {
                return Err(AppError::Forbidden("Forbidden".to_string()));
            }
            None => {
                // Permanent ban
                return Err(AppError::Forbidden("Forbidden".to_string()));
            }
            _ => {
                // Ban expired — clean it up
                sqlx::query(
                    r#"DELETE FROM community_ban WHERE user_id = $1 AND community_id = $2"#,
                )
                .bind(auth_user.user_id)
                .bind(id)
                .execute(&pool)
                .await?;
            }
        }
    }

    // Check invitation mode: invitations=0 means open, >0 means invite-only
    if community.private || community.encrypted {
        return Err(AppError::Forbidden("Forbidden".to_string()));
    }

    // Insert membership with role=1 (member)
    sqlx::query(
        r#"
        INSERT INTO community_member (user_id, community_id, role, joined)
        VALUES ($1, $2, 1, NOW())
        ON CONFLICT (user_id, community_id) DO NOTHING
        "#,
    )
    .bind(auth_user.user_id)
    .bind(id)
    .execute(&pool)
    .await?;

    // Increment subscriptions_count
    sqlx::query(
        r#"UPDATE community SET subscriptions_count = subscriptions_count + 1 WHERE id = $1"#,
    )
    .bind(id)
    .execute(&pool)
    .await?;

    // The membership is local bookkeeping; the peer needs to hear about it.
    // Upstream sends a `Follow` to a remote community here
    // (`app/community/routes.py:884-893`).
    announce_community_membership_change(&pool, auth_user.user_id, id, true).await;

    Ok(Json(SuccessResponse {
        success: true,
        message: "Joined community".into(),
    }))
}

// ---------------------------------------------------------------------------
// 7. POST /api/communities/:id/leave — Leave community (REQUIRES AUTH)
// ---------------------------------------------------------------------------
pub async fn leave(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    // Verify community exists
    fetch_community_by_id(&pool, id).await?;

    // Check membership
    let membership = sqlx::query(
        r#"SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2"#,
    )
    .bind(auth_user.user_id)
    .bind(id)
    .fetch_optional(&pool)
    .await?;

    let role = match membership {
        Some(row) => row.get::<i32, _>("role"),
        None => {
            return Err(AppError::BadRequest(
                "You are not a member of this community".into(),
            ));
        }
    };

    // Owners cannot leave — they must transfer ownership or delete
    if role == 3 {
        return Err(AppError::BadRequest(
            "Community owners cannot leave. Transfer ownership or delete the community.".into(),
        ));
    }

    // Remove membership
    sqlx::query(r#"DELETE FROM community_member WHERE user_id = $1 AND community_id = $2"#)
        .bind(auth_user.user_id)
        .bind(id)
        .execute(&pool)
        .await?;

    // Decrement subscriptions_count (clamp to 0)
    sqlx::query(
        r#"
        UPDATE community
        SET subscriptions_count = GREATEST(subscriptions_count - 1, 0)
        WHERE id = $1
        "#,
    )
    .bind(id)
    .execute(&pool)
    .await?;

    // The peer needs to hear that the subscription is withdrawn, or it keeps
    // delivering this community's posts to someone who left. Upstream sends
    // an `Undo{Follow}` here (`app/community/routes.py:947-957`).
    announce_community_membership_change(&pool, auth_user.user_id, id, false).await;

    Ok(Json(SuccessResponse {
        success: true,
        message: "Left community".into(),
    }))
}

// ---------------------------------------------------------------------------
// 8. GET /api/communities/:id/members — List community members
// ---------------------------------------------------------------------------
pub async fn members(
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
    Query(params): Query<ListMembersQuery>,
) -> AppResult<Json<serde_json::Value>> {
    // Verify community exists
    fetch_community_by_id(&pool, id).await?;

    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(20).clamp(1, 100);
    let offset = (page - 1) * per_page;

    let members: Vec<MemberRow> = if let Some(role) = params.role {
        sqlx::query_as::<_, MemberRow>(
            r#"
            SELECT cm.user_id, u.user_name as username, cm.role, cm.joined
            FROM community_member cm
            JOIN "user" u ON u.id = cm.user_id
            WHERE cm.community_id = $1 AND cm.role = $2
            ORDER BY cm.joined DESC
            LIMIT $3 OFFSET $4
            "#,
        )
        .bind(id)
        .bind(role)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&pool)
        .await?
    } else {
        sqlx::query_as::<_, MemberRow>(
            r#"
            SELECT cm.user_id, u.user_name as username, cm.role, cm.joined
            FROM community_member cm
            JOIN "user" u ON u.id = cm.user_id
            WHERE cm.community_id = $1
            ORDER BY cm.joined DESC
            LIMIT $2 OFFSET $3
            "#,
        )
        .bind(id)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&pool)
        .await?
    };

    let total: i64 = if let Some(role) = params.role {
        sqlx::query_scalar::<_, i64>(
            r#"SELECT COUNT(*) FROM community_member WHERE community_id = $1 AND role = $2"#,
        )
        .bind(id)
        .bind(role)
        .fetch_one(&pool)
        .await?
    } else {
        sqlx::query_scalar::<_, i64>(
            r#"SELECT COUNT(*) FROM community_member WHERE community_id = $1"#,
        )
        .bind(id)
        .fetch_one(&pool)
        .await?
    };

    let member_list: Vec<MemberResponse> = members
        .into_iter()
        .map(|m| MemberResponse {
            user_id: m.user_id,
            username: m.username,
            role: m.role,
            joined: m.joined,
        })
        .collect();

    Ok(Json(serde_json::json!({
        "members": member_list,
        "total": total,
    })))
}

// ---------------------------------------------------------------------------
// 9. POST /api/communities/:id/moderators/add/:user_id — Add moderator
// ---------------------------------------------------------------------------
pub async fn add_moderator(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path((id, target_user_id)): Path<(i64, i64)>,
) -> AppResult<Json<SuccessResponse>> {
    require_owner(&pool, auth_user.user_id, id).await?;

    // Verify target is a member
    let existing = sqlx::query_scalar::<_, Option<i32>>(
        r#"SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2"#,
    )
    .bind(target_user_id)
    .bind(id)
    .fetch_optional(&pool)
    .await?;

    match existing {
        Some(_) => {
            // Update to mod role
            sqlx::query(
                r#"UPDATE community_member SET role = 2 WHERE user_id = $1 AND community_id = $2"#,
            )
            .bind(target_user_id)
            .bind(id)
            .execute(&pool)
            .await?;
        }
        None => {
            // Add as mod directly
            sqlx::query(
                r#"
                INSERT INTO community_member (user_id, community_id, role, joined)
                VALUES ($1, $2, 2, NOW())
                "#,
            )
            .bind(target_user_id)
            .bind(id)
            .execute(&pool)
            .await?;

            // Increment subscription count since they're now a member too
            sqlx::query(
                r#"UPDATE community SET subscriptions_count = subscriptions_count + 1 WHERE id = $1"#,
            )
            .bind(id)
            .execute(&pool)
            .await?;
        }
    }

    Ok(Json(SuccessResponse {
        success: true,
        message: "Moderator added".into(),
    }))
}

// ---------------------------------------------------------------------------
// 10. POST /api/communities/:id/moderators/remove/:user_id — Remove moderator
// ---------------------------------------------------------------------------
pub async fn remove_moderator(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path((id, target_user_id)): Path<(i64, i64)>,
) -> AppResult<Json<SuccessResponse>> {
    require_owner(&pool, auth_user.user_id, id).await?;

    // Verify target is currently a mod
    let role = sqlx::query_scalar::<_, Option<i32>>(
        r#"SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2"#,
    )
    .bind(target_user_id)
    .bind(id)
    .fetch_optional(&pool)
    .await?
    .flatten()
    .ok_or_else(|| AppError::NotFound("User is not a member of this community".into()))?;

    if role == 3 {
        return Err(AppError::BadRequest(
            "Cannot remove owner's moderator status".into(),
        ));
    }

    // Demote to member
    sqlx::query(r#"UPDATE community_member SET role = 1 WHERE user_id = $1 AND community_id = $2"#)
        .bind(target_user_id)
        .bind(id)
        .execute(&pool)
        .await?;

    Ok(Json(SuccessResponse {
        success: true,
        message: "Moderator removed".into(),
    }))
}

// ---------------------------------------------------------------------------
// 11. POST /api/communities/:id/ban/:user_id — Ban user from community
// ---------------------------------------------------------------------------
pub async fn ban_user(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path((id, target_user_id)): Path<(i64, i64)>,
    Json(req): Json<BanUserRequest>,
) -> AppResult<Json<SuccessResponse>> {
    require_mod_or_owner(&pool, auth_user.user_id, id).await?;

    // Cannot ban yourself
    if target_user_id == auth_user.user_id {
        return Err(AppError::BadRequest("Cannot ban yourself".into()));
    }

    // Cannot ban the owner
    let target_role = user_role(&pool, target_user_id, id).await?;
    if target_role == Some(3) {
        return Err(AppError::BadRequest(
            "Cannot ban the community owner".into(),
        ));
    }

    // Check if already banned
    let already_banned = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM community_ban WHERE user_id = $1 AND community_id = $2)"#,
    )
    .bind(target_user_id)
    .bind(id)
    .fetch_one(&pool)
    .await?;

    if already_banned {
        return Err(AppError::Conflict(
            "User is already banned from this community".into(),
        ));
    }

    // Insert ban
    sqlx::query(
        r#"
        INSERT INTO community_ban (user_id, community_id, banned_until, initiator_id, reason, created_at)
        VALUES ($1, $2, $3, $4, $5, NOW())
        "#,
    )
    .bind(target_user_id)
    .bind(id)
    .bind(req.banned_until)
    .bind(auth_user.user_id)
    .bind(&req.reason)
    .execute(&pool)
    .await?;

    // Remove from community_member
    let deleted =
        sqlx::query(r#"DELETE FROM community_member WHERE user_id = $1 AND community_id = $2"#)
            .bind(target_user_id)
            .bind(id)
            .execute(&pool)
            .await?;

    // Decrement subscription count if they were a member
    if deleted.rows_affected() > 0 {
        sqlx::query(
            r#"
            UPDATE community
            SET subscriptions_count = GREATEST(subscriptions_count - 1, 0)
            WHERE id = $1
            "#,
        )
        .bind(id)
        .execute(&pool)
        .await?;
    }

    Ok(Json(SuccessResponse {
        success: true,
        message: "User banned from community".into(),
    }))
}

// ---------------------------------------------------------------------------
// 12. POST /api/communities/:id/unban/:user_id — Unban user
// ---------------------------------------------------------------------------
pub async fn unban_user(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path((id, target_user_id)): Path<(i64, i64)>,
) -> AppResult<Json<SuccessResponse>> {
    require_mod_or_owner(&pool, auth_user.user_id, id).await?;

    let deleted =
        sqlx::query(r#"DELETE FROM community_ban WHERE user_id = $1 AND community_id = $2"#)
            .bind(target_user_id)
            .bind(id)
            .execute(&pool)
            .await?;

    if deleted.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "User is not banned from this community".into(),
        ));
    }

    Ok(Json(SuccessResponse {
        success: true,
        message: "User unbanned from community".into(),
    }))
}

// ---------------------------------------------------------------------------
// 13. POST /api/communities/:id/block — Block/unblock community
// ---------------------------------------------------------------------------
pub async fn toggle_block(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> AppResult<Json<BlockResponse>> {
    // Verify community exists
    fetch_community_by_id(&pool, id).await?;

    let existing = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM community_block WHERE user_id = $1 AND community_id = $2)"#,
    )
    .bind(auth_user.user_id)
    .bind(id)
    .fetch_one(&pool)
    .await?;

    if existing {
        // Remove block
        sqlx::query(r#"DELETE FROM community_block WHERE user_id = $1 AND community_id = $2"#)
            .bind(auth_user.user_id)
            .bind(id)
            .execute(&pool)
            .await?;

        Ok(Json(BlockResponse { blocked: false }))
    } else {
        // Add block
        sqlx::query(
            r#"
            INSERT INTO community_block (user_id, community_id, created_at)
            VALUES ($1, $2, NOW())
            ON CONFLICT (user_id, community_id) DO NOTHING
            "#,
        )
        .bind(auth_user.user_id)
        .bind(id)
        .execute(&pool)
        .await?;

        // Also remove membership if they were a member
        let was_member =
            sqlx::query(r#"DELETE FROM community_member WHERE user_id = $1 AND community_id = $2"#)
                .bind(auth_user.user_id)
                .bind(id)
                .execute(&pool)
                .await?;

        if was_member.rows_affected() > 0 {
            sqlx::query(
                r#"
                UPDATE community
                SET subscriptions_count = GREATEST(subscriptions_count - 1, 0)
                WHERE id = $1
                "#,
            )
            .bind(id)
            .execute(&pool)
            .await?;
        }

        Ok(Json(BlockResponse { blocked: true }))
    }
}

// ---------------------------------------------------------------------------
// 14. POST /api/communities/:id/report — Report community
// ---------------------------------------------------------------------------
pub async fn report_community(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
    Json(req): Json<ReportCommunityRequest>,
) -> AppResult<Json<SuccessResponse>> {
    // Verify community exists
    fetch_community_by_id(&pool, id).await?;

    // Validate inputs
    if req.reasons.trim().is_empty() {
        return Err(AppError::Validation(
            "Report reasons must not be empty".into(),
        ));
    }

    // Check for duplicate report by same user in last 24 hours
    let duplicate = sqlx::query_scalar::<_, bool>(
        r#"
        SELECT EXISTS(
            SELECT 1 FROM report
            WHERE reporter_id = $1
              AND suspect_community_id = $2
              AND type = 3
              AND created_at > NOW() - INTERVAL '24 hours'
        )
        "#,
    )
    .bind(auth_user.user_id)
    .bind(id)
    .fetch_one(&pool)
    .await?;

    if duplicate {
        return Err(AppError::Conflict(
            "You have already reported this community recently".into(),
        ));
    }

    // Insert report with type=3 (community report)
    sqlx::query(
        r#"
        INSERT INTO report (reasons, description, type, reporter_id, suspect_community_id, status, created_at, updated)
        VALUES ($1, $2, 3, $3, $4, 0, NOW(), NOW())
        "#,
    )
    .bind(&req.reasons)
    .bind(&req.description)
    .bind(auth_user.user_id)
    .bind(id)
    .execute(&pool)
    .await?;

    Ok(Json(SuccessResponse {
        success: true,
        message: "Community reported".into(),
    }))
}

// ---------------------------------------------------------------------------
// Reports: who they reach, and who can read them
// ---------------------------------------------------------------------------
//
// Upstream has two halves of this and this port had neither. `process_report`
// (`app/activitypub/util.py:3278`) *routes* a report: a post or a reply report notifies the
// reported community's moderators (`:3366-3374`), and the site's admins as well when that
// community is local and un-moderated; a report about a *user* (`:3288`) has no community and
// goes to the admins alone. Nothing here did any of that — every report of a post or a comment
// went nowhere — and the only surface that could read one was the instance admin's queue, so a
// community's own moderators could neither be told nor look. A report that reaches nobody is
// not moderation.
//
// The other half is upstream's reports tab on a community's moderation page
// (`app/community/routes.py:1826-1845`): `status = 0 AND in_community_id = <community>`, newest
// first, gated on `is_moderator() or is_admin()`, with a `local_remote` filter
// (`'local'`/`'remote'`). That is `GET /communities/{id}/reports` below.
//
// Upstream's `Community` and `Conversation` branches of `process_report` are literal `...`
// no-ops (`util.py:3435-3438`) — a peer reporting a community or a conversation is dropped
// there — so neither does this port invent a recipient for those two. (The port's own
// conversation paths have their own, older rule: `private_message::notify_admins`.)

/// The report row as both listings render it: the admin queue and a community's own reports.
/// One definition, because the two differ only in their WHERE clause — and a moderator's copy
/// of a row that disagrees with the admin's is how two queues come to describe one report
/// differently.
pub const REPORT_ROW_SELECT: &str = r#"
        SELECT r.id, r.reasons, r.description, r.status, r.type,
               r.reporter_id,
               ru.user_name AS reporter_name,
               r.suspect_user_id,
               su.user_name AS suspect_user_name,
               r.suspect_post_id,
               sp.title AS suspect_post_title,
               r.suspect_post_reply_id,
               r.in_community_id,
               ic.name AS in_community_name,
               r.created_at
        FROM report r
        LEFT JOIN "user" ru ON ru.id = r.reporter_id
        LEFT JOIN "user" su ON su.id = r.suspect_user_id
        LEFT JOIN post sp ON sp.id = r.suspect_post_id
        LEFT JOIN community ic ON ic.id = r.in_community_id
"#;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ReportRow {
    pub id: i64,
    pub reasons: Option<String>,
    pub description: Option<String>,
    pub status: i32,
    // `report.type` is nullable in the schema, and two of the crate's own writers left it
    // NULL. This decoded as `i32`, so the moderators' queue answered 500 to the one account
    // allowed to open it — the report list had never been readable at all. The writers are
    // fixed; this tolerates the rows already written that way.
    #[sqlx(rename = "type")]
    pub report_type: Option<i32>,
    pub reporter_id: Option<i64>,
    pub reporter_name: Option<String>,
    pub suspect_user_id: Option<i64>,
    pub suspect_user_name: Option<String>,
    pub suspect_post_id: Option<i64>,
    pub suspect_post_title: Option<String>,
    pub suspect_post_reply_id: Option<i64>,
    pub in_community_id: Option<i64>,
    pub in_community_name: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct CommunityReportsResponse {
    pub reports: Vec<ReportRow>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Deserialize)]
pub struct CommunityReportsParams {
    /// `''` (all), `local` or `remote` — upstream's `local_remote` (`routes.py:1830`).
    pub local_remote: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

impl CommunityReportsParams {
    fn offset_limit(&self) -> (i64, i64) {
        // Upstream paginates this tab at a fixed `per_page=1000` (`routes.py:1839`). A page a
        // moderator opens by default should not be 1000 rows, so the port's own listing
        // defaults hold (25, cap 100) and the caller can ask for more.
        let per_page = self.per_page.unwrap_or(25).clamp(1, 100);
        let page = self.page.unwrap_or(1).max(1);
        ((page - 1) * per_page, per_page)
    }
}

/// Route a report to the people who can act on it. Returns how many notifications were written.
///
/// One writer for every report path — a local report of a post, a comment or a user, and an
/// inbound `Flag` — so that "who hears about this" has one answer in the code and cannot drift
/// between the paths that create reports.
///
/// Three deliberate divergences from upstream, all in the *admin* arm, all for the same reason:
/// upstream re-uses the user report's words for a post or comment report filed against an
/// un-moderated community — `title='Reported user'` and `subtype='user_reported'`
/// (`util.py:3317-3319`, `:3400-3402`) — so an admin reading their list is told the wrong thing
/// was reported, and a client filtering on `subtype` files it under the wrong type. The kind's
/// own title and subtype are used for every recipient here, and the admin's link is absolute
/// (`{base}/admin/reports`) where upstream's is relative (`'/admin/reports'`), because every
/// other notification this crate writes carries a link a client can open.
///
/// The reporter is *not* excluded, and that is upstream's behaviour, not an oversight: a
/// moderator who reports a post in their own community is told about it like any other
/// moderator. A recipient who is both a moderator and an admin is written **one** row, not two
/// (upstream's two loops can notify one person twice) — the rule `mentions::notify_locals`
/// already states for the same reason.
pub async fn notify_report(pool: &PgPool, report_id: i64) -> Result<usize, sqlx::Error> {
    let row = sqlx::query_as::<
        _,
        (
            i32,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            i64,
            Option<serde_json::Value>,
        ),
    >(
        "SELECT COALESCE(type, 0), in_community_id, suspect_post_id, suspect_post_reply_id, \
         reporter_id, targets FROM report WHERE id = $1",
    )
    .bind(report_id)
    .fetch_optional(pool)
    .await?;
    let Some((report_type, community_id, post_id, reply_id, reporter_id, targets)) = row else {
        return Ok(0);
    };
    let targets = targets.unwrap_or_else(|| serde_json::json!({ "gen": "0" }));

    // The community's moderators, by the same rule as `is_community_mod` below (`role >= 2`,
    // or the community's own owner) — the check and the recipient list have to agree, and a
    // test asserts that they do.
    let mut mods: Vec<i64> = Vec::new();
    let mut also_admins = community_id.is_none();
    if let Some(cid) = community_id {
        mods = sqlx::query_scalar(
            r#"
            SELECT user_id FROM community_member WHERE community_id = $1 AND role >= 2
            UNION
            SELECT user_id FROM community WHERE id = $1
            "#,
        )
        .bind(cid)
        .fetch_all(pool)
        .await?;

        // Upstream: admins are told too when a *local* community has no moderators
        // (`util.py:3360`, `:3394`) — there is nobody else who can act on the report.
        let unmoderated: Option<(bool, bool)> = sqlx::query_as(
            "SELECT ap_id IS NULL, COALESCE(un_moderated, FALSE) FROM community WHERE id = $1",
        )
        .bind(cid)
        .fetch_optional(pool)
        .await?;
        if let Some((local, un_moderated)) = unmoderated {
            also_admins = local && un_moderated;
        }
    }

    let (title, url, subtype) = match (post_id, reply_id) {
        (Some(post_id), _) => (
            "A post has been reported".to_string(),
            format!("{}/post/{}", crate::activitypub::base_url(), post_id),
            "post_reported",
        ),
        (None, Some(reply_id)) => (
            "A comment has been reported".to_string(),
            format!("{}/comment/{}", crate::activitypub::base_url(), reply_id),
            "comment_reported",
        ),
        (None, None) => (
            "Reported user".to_string(),
            "/admin/reports".to_string(),
            "user_reported",
        ),
    };
    let _ = report_type;

    let mods_seen: std::collections::HashSet<i64> = mods.iter().copied().collect();
    let mut recipients = mods;
    if also_admins {
        recipients.extend(crate::post::admin_ids(pool).await?);
    }
    recipients.sort_unstable();
    recipients.dedup();

    let admin_url = format!("{}/admin/reports", crate::activitypub::base_url());
    let mut written = 0usize;
    for user_id in recipients {
        // A moderator is sent to the reported object itself; anyone reached only as an admin is
        // sent to the queue, which is where they can act on it.
        let (url, subtype) = if mods_seen.contains(&user_id) {
            (url.clone(), subtype)
        } else {
            (admin_url.clone(), subtype)
        };
        sqlx::query(
            r#"
            INSERT INTO notification (user_id, author_id, title, url, notif_type, subtype, targets, read)
            VALUES ($1, $2, $3, $4, 20, $5, $6, FALSE)
            "#,
        )
        .bind(user_id)
        .bind(reporter_id)
        .bind(&title)
        .bind(&url)
        .bind(subtype)
        .bind(&targets)
        .execute(pool)
        .await?;
        sqlx::query("UPDATE \"user\" SET unread_notifications = unread_notifications + 1 WHERE id = $1")
            .bind(user_id)
            .execute(pool)
            .await?;
        written += 1;
    }
    Ok(written)
}

/// A community's open reports, for its moderators (upstream: `POST /community/{name}/moderate`,
/// the `reports` tab).
pub async fn community_reports(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
    Query(params): Query<CommunityReportsParams>,
) -> AppResult<Json<CommunityReportsResponse>> {
    // Upstream's gate is `community.is_moderator() or current_user.is_admin()`
    // (`routes.py:1827`), and the port's one moderator check is the moderator half.
    let allowed = is_community_mod(&pool, auth.user_id, id).await?
        || crate::post::is_admin_or_staff(&pool, auth.user_id).await?;
    if !allowed {
        return Err(AppError::Forbidden(
            "You do not moderate this community".into(),
        ));
    }

    // `status = 0` is upstream's own filter; the `status >= 0` beside it (`routes.py:1837`) is
    // the same set, since 0 is the only open status.
    // Upstream's `local_remote` filter (`routes.py:1830-1835`) splits on the local instance's
    // row id. The port's local writers leave `source_instance_id` NULL (upstream writes the
    // reporter's instance), so NULL is read as local — the same tolerance this port already
    // gives `report.type` — and the local id is *read*, not assumed to be 1
    // (`instance::ensure_local_instance` records why that guess was wrong).
    let local_id = crate::post::local_instance_id(&pool).await?;
    let mut where_sql = String::from(" WHERE r.status = 0 AND r.in_community_id = $1");
    let mut binds_local_id = false;
    match params.local_remote.as_deref() {
        Some("local") => match local_id {
            Some(_) => {
                where_sql.push_str(" AND (r.source_instance_id IS NULL OR r.source_instance_id = $2)");
                binds_local_id = true;
            }
            None => where_sql.push_str(" AND (r.source_instance_id IS NULL)"),
        },
        Some("remote") => match local_id {
            Some(_) => {
                where_sql.push_str(
                    " AND r.source_instance_id IS NOT NULL AND r.source_instance_id <> $2",
                );
                binds_local_id = true;
            }
            None => where_sql.push_str(" AND r.source_instance_id IS NOT NULL"),
        },
        _ => {}
    }

    let (offset, limit) = params.offset_limit();
    let count_sql = format!("SELECT COUNT(*) FROM report r{}", where_sql);
    let mut count_query = sqlx::query_scalar::<_, i64>(&count_sql).bind(id);
    if binds_local_id {
        count_query = count_query.bind(local_id);
    }
    let total: i64 = count_query.fetch_one(&pool).await?;

    let query_sql = format!(
        "{}{} ORDER BY r.created_at DESC LIMIT ${} OFFSET ${}",
        REPORT_ROW_SELECT,
        where_sql,
        if binds_local_id { 3 } else { 2 },
        if binds_local_id { 4 } else { 3 }
    );
    let mut data_query = sqlx::query_as::<_, ReportRow>(&query_sql).bind(id);
    if binds_local_id {
        data_query = data_query.bind(local_id);
    }
    let reports = data_query.bind(limit).bind(offset).fetch_all(&pool).await?;

    Ok(Json(CommunityReportsResponse {
        reports,
        total,
        page: params.page.unwrap_or(1).max(1),
        per_page: limit,
    }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    // ── the column list is not optional ──────────────────────────────────────

    /// Every query that decodes a `CommunityRow` must select the columns
    /// `CommunityRow` decodes. sqlx reports a missing one at **runtime** —
    /// `ColumnNotFound`, answered as "Database error" — never at compile time,
    /// which is how `body_html` took the comment thread down once.
    ///
    /// The projection that decodes a community always counts its subscribers, so
    /// that alias marks the sites worth checking.
    /// Does the projection name this column/alias as a whole word?
    ///
    /// A plain `contains` is not enough: renaming `AS active_weekly` to
    /// `AS active_weekly_x` keeps the substring and breaks the decode, and a
    /// guard that survives that rename guards nothing.
    fn mentions(projection: &str, name: &str) -> bool {
        projection.match_indices(name).any(|(i, _)| {
            projection[i + name.len()..]
                .chars()
                .next()
                .map(|c| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(true)
        })
    }

    #[test]
    fn every_community_select_selects_its_counted_columns() {
        let src = include_str!("community.rs");
        let mut offenders = Vec::new();
        let mut checked = 0;
        for (idx, _) in src.match_indices("FROM community") {
            // `community_member`, `community_block`, `community_favourite` … are
            // other tables; the character after the name tells them apart.
            if src[idx + "FROM community".len()..]
                .chars()
                .next()
                .map(|c| c.is_alphanumeric() || c == '_')
                .unwrap_or(false)
            {
                continue;
            }
            // The projection is the raw-string literal that holds this clause.
            // Backtracking to the nearest `SELECT` is not enough: these
            // projections contain their own sub-`SELECT`s, and the innermost one
            // would truncate the window.
            let start = src[..idx].rfind("r#\"").unwrap_or(0);
            let projection = &src[start..idx];
            // Prose comments inside the SQL literal name these columns too, and
            // a guard satisfied by a comment guards nothing: check the code.
            let code: String = projection
                .lines()
                .filter(|line| !line.trim_start().starts_with("--"))
                .collect::<Vec<_>>()
                .join("\n");
            if !mentions(&code, "subscriptions_count") {
                continue;
            }
            checked += 1;
            for field in ["active_weekly", "post_reply_count"] {
                if !mentions(&code, field) {
                    offenders.push(format!("missing {field} in:\n{projection}"));
                }
            }
        }
        assert!(checked >= 4, "expected the community projections; found {checked}");
        assert!(offenders.is_empty(), "{}", offenders.join("\n---\n"));
    }

    // ── effective_posting_warnings ───────────────────────────────────────────
    // pyfedi flashes `posting_warning_override or posting_warning`, then the
    // instance's warning. Each test pins one clause of that, because a mistake
    // here shows a poster the wrong text (or none) rather than failing loudly.

    #[test]
    fn warnings_empty_when_nothing_is_set() {
        assert!(effective_posting_warnings("", "", "").is_empty());
    }

    #[test]
    fn community_warning_is_shown_alone() {
        assert_eq!(
            effective_posting_warnings("", "Be nice", ""),
            vec!["Be nice".to_string()]
        );
    }

    #[test]
    fn override_replaces_the_community_warning() {
        // Not appended: pyfedi shows `override or warning`, one or the other.
        assert_eq!(
            effective_posting_warnings("Read the pinned rules", "Be nice", ""),
            vec!["Read the pinned rules".to_string()]
        );
    }

    #[test]
    fn override_alone_still_shows() {
        assert_eq!(
            effective_posting_warnings("Read the pinned rules", "", ""),
            vec!["Read the pinned rules".to_string()]
        );
    }

    #[test]
    fn instance_warning_follows_the_communitys_own() {
        assert_eq!(
            effective_posting_warnings("", "Be nice", "This instance is unmoderated"),
            vec![
                "Be nice".to_string(),
                "This instance is unmoderated".to_string()
            ]
        );
    }

    #[test]
    fn instance_warning_is_not_suppressed_by_an_override() {
        // The override replaces the community's warning only. pyfedi flashes the
        // instance warning on its own line whatever the community says.
        assert_eq!(
            effective_posting_warnings("Read the pinned rules", "Be nice", "Watch out"),
            vec!["Read the pinned rules".to_string(), "Watch out".to_string()]
        );
    }

    #[test]
    fn warning_text_is_shown_as_authored() {
        // Whitespace is the moderator's, not ours to tidy: a warning that ends
        // in a newline is still shown, and is not silently emptied.
        let w = effective_posting_warnings("", "  ", "");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0], "  ");
    }

    #[test]
    fn test_create_request_deserialize() {
        let json =
            r#"{"name": "test-community", "title": "Test Community", "description": "A test"}"#;
        let req: CreateCommunityRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.name, "test-community");
        assert_eq!(req.title, "Test Community");
        assert_eq!(req.description, Some("A test".to_string()));
        assert_eq!(req.nsfw, None);
        assert_eq!(req.topic_id, None);
    }

    #[test]
    fn test_create_request_minimal() {
        let json = r#"{"name": "my-community", "title": "My Community"}"#;
        let req: CreateCommunityRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.name, "my-community");
        assert_eq!(req.description, None);
    }

    #[test]
    fn test_edit_request_partial() {
        let json = r#"{"title": "Updated Title", "nsfw": true}"#;
        let req: EditCommunityRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title, Some("Updated Title".to_string()));
        assert_eq!(req.nsfw, Some(true));
        assert_eq!(req.description, None);
    }

    #[test]
    fn test_list_query_defaults() {
        let q: ListCommunitiesQuery = serde_json::from_str("{}").unwrap();
        assert!(q.sort.is_none());
        assert!(q.search.is_none());
        assert!(q.page.is_none());
        assert!(q.per_page.is_none());
    }

    #[test]
    fn test_ban_request() {
        let json = r#"{"reason": "Spamming", "banned_until": null}"#;
        let req: BanUserRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.reason, Some("Spamming".to_string()));
        assert!(req.banned_until.is_none());
    }

    #[test]
    fn test_report_request() {
        let json = r#"{"reasons": "Rule violation", "description": "Posting spam"}"#;
        let req: ReportCommunityRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.reasons, "Rule violation");
        assert_eq!(req.description, Some("Posting spam".to_string()));
    }

    #[test]
    fn test_success_response_serialize() {
        let resp = SuccessResponse {
            success: true,
            message: "Done".into(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("success"));
        assert!(json.contains("Done"));
    }

    #[test]
    fn test_block_response_serialize() {
        let resp = BlockResponse { blocked: true };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("blocked"));
    }

    #[test]
    fn test_list_members_query_deserialize() {
        let q: ListMembersQuery =
            serde_json::from_str(r#"{"role": 2, "page": 2, "per_page": 10}"#).unwrap();
        assert_eq!(q.role, Some(2));
        assert_eq!(q.page, Some(2));
        assert_eq!(q.per_page, Some(10));
    }
}

// --- The crate's ONE moderator check -------------------------------------------------
// It lives here, in a module BOTH crate roots declare (lib.rs is a partial, test-facing
// root: it declares a dozen modules, not the whole app). It used to live in comment.rs,
// which only main.rs declares, and that is how five copies of this decision came to
// exist: each was written where its first caller happened to be able to reach one.

/// The community is taken as `impl Into<Option<i64>>` so that a caller holding
/// a community id and a caller holding a nullable one both reach this one
/// definition -- `From<T> for Option<T>` makes `i64` and `Option<i64>` both
/// acceptable, so the nullable case cannot grow a second copy of the check.
///
/// A post or a reply can have no community: `post.community_id` and
/// `post_reply.community_id` are `ON DELETE SET NULL`, so a row whose
/// community was removed still exists and still has to be answerable. With no
/// community there is no membership to be a moderator of, and the answer is
/// false -- not an error, and not a moderator of community `-1`.
pub(crate) async fn is_community_mod(
    pool: &PgPool,
    user_id: i64,
    community_id: impl Into<Option<i64>>,
) -> AppResult<bool> {
    let Some(community_id) = community_id.into() else {
        return Ok(false);
    };
    let row = sqlx::query_as::<_, BoolRow>(
        r#"
        SELECT EXISTS(
            SELECT 1 FROM community_member
            WHERE user_id = $1 AND community_id = $2 AND role >= 2
        ) OR EXISTS(
            SELECT 1 FROM community WHERE id = $2 AND user_id = $1
        ) as exists
        "#,
    )
    .bind(user_id)
    .bind(community_id)
    .fetch_one(pool)
    .await?;

    Ok(row.exists)
}

// The row shape the check reads; it moved here with the check.
#[derive(Debug, sqlx::FromRow)]
pub(crate) struct BoolRow {
    pub(crate) exists: bool,
}

// ---------------------------------------------------------------------------
// Community bans — one definition of the effect
// ---------------------------------------------------------------------------

/// Ban a user from a community: the ban row, and the membership that goes with it.
///
/// The single definition of that effect. The alpha moderation route and the inbound `Block` both
/// call it, so the row's shape and the membership removal cannot drift apart — the same rule this
/// estate applies to `post::insert_post` and `markdown::to_html`.
///
/// `initiator_id` is whoever did it, and it is load-bearing for the *remote* case: an inbound
/// `Undo(Block)` must lift only the ban its own actor imposed, and upstream's comment at
/// `app/activitypub/routes.py:1789` says it wishes it could tell whose a ban was ("in future,
/// we'll need to know who banned a user, so this activity doesn't unban a user that was bannned by
/// a local admin"). This table has carried `initiator_id` all along, so the port can.
pub async fn ban_user_from_community(
    pool: &PgPool,
    user_id: i64,
    community_id: i64,
    initiator_id: i64,
    reason: Option<&str>,
    banned_until: Option<DateTime<Utc>>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO community_ban (user_id, community_id, initiator_id, reason, banned_until)
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT (user_id, community_id) DO UPDATE
        SET initiator_id = EXCLUDED.initiator_id,
            reason = EXCLUDED.reason,
            banned_until = EXCLUDED.banned_until
        "#,
    )
    .bind(user_id)
    .bind(community_id)
    .bind(initiator_id)
    .bind(reason)
    .bind(banned_until)
    .execute(pool)
    .await?;

    // A banned member is not a member: the moderator authority check, the members list and the
    // posting paths all read this table, so leaving the row would leave them a member in the API
    // and an outsider in the ban list.
    sqlx::query("DELETE FROM community_member WHERE user_id = $1 AND community_id = $2")
        .bind(user_id)
        .bind(community_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Lift a community ban, and say whether there was one to lift.
///
/// `only_by_initiator` is the remote case: an `Undo(Block)` may lift the ban its own actor imposed,
/// and nothing else. `None` is the local route's question — a moderator of this community may lift
/// any ban in it, whoever imposed it.
pub async fn lift_community_ban(
    pool: &PgPool,
    user_id: i64,
    community_id: i64,
    only_by_initiator: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let result = match only_by_initiator {
        Some(initiator_id) => {
            sqlx::query(
                "DELETE FROM community_ban WHERE user_id = $1 AND community_id = $2 AND initiator_id = $3",
            )
            .bind(user_id)
            .bind(community_id)
            .bind(initiator_id)
            .execute(pool)
            .await?
        }
        None => {
            sqlx::query("DELETE FROM community_ban WHERE user_id = $1 AND community_id = $2")
                .bind(user_id)
                .bind(community_id)
                .execute(pool)
                .await?
        }
    };
    Ok(result.rows_affected() > 0)
}
