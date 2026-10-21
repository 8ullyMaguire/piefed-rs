//! Feeds — curated groupings of communities (pyfedi `app/feed/`).
//!
//! A Feed groups communities (`feed_item` rows). `/feeds/:id/items` lists the
//! posts from those communities. Users subscribe via `feed_join_request`
//! (pending requests) and a `feed_member`-equivalent is emulated with the
//! `feed_join_request.accepted` flag (the port schema has no `feed_member`
//! table; upstream keeps membership in `FeedMember`). Owners manage the feed
//! communities. Notification toggle uses `notification_subscription` with
//! `notif_type = 5` (NOTIF_FEED).

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ListFeedsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Search by title / name / description (ILIKE).
    pub search: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateFeedRequest {
    /// Human readable name.
    pub title: String,
    /// URL-ish slug (name) for the feed.
    pub name: String,
    pub description: Option<String>,
    pub public: Option<bool>,
    pub nsfw: Option<bool>,
    pub nsfl: Option<bool>,
    pub show_posts_in_children: Option<bool>,
    pub parent_feed_id: Option<i64>,
    /// Community ids to add to the feed on creation.
    pub community_ids: Option<Vec<i64>>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateFeedRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub public: Option<bool>,
    pub nsfw: Option<bool>,
    pub nsfl: Option<bool>,
    pub show_posts_in_children: Option<bool>,
    pub parent_feed_id: Option<Option<i64>>,
    /// If provided, replaces the feed's community set entirely.
    pub community_ids: Option<Vec<i64>>,
}

#[derive(Debug, Deserialize)]
pub struct FeedCommunitiesRequest {
    /// Community ids to add to the feed.
    pub community_ids: Vec<i64>,
}

#[derive(Debug, Serialize)]
pub struct FeedResponse {
    pub id: i64,
    pub title: String,
    pub name: String,
    pub machine_name: Option<String>,
    pub description: Option<String>,
    pub description_html: Option<String>,
    pub nsfw: bool,
    pub nsfl: bool,
    pub public: bool,
    pub is_instance_feed: bool,
    pub show_posts_in_children: bool,
    pub subscriptions_count: i32,
    pub num_communities: i32,
    pub parent_feed_id: Option<i64>,
    pub user_id: Option<i64>,
    pub created_at: Option<DateTime<Utc>>,
    pub last_edit: Option<DateTime<Utc>>,
    pub is_local: bool,
    pub subscribed: bool,
    pub subscription_status: String,
    pub notify_new_posts: bool,
}

#[derive(Debug, Serialize)]
pub struct FeedListResponse {
    pub feeds: Vec<FeedResponse>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Serialize)]
pub struct FeedCommunityItem {
    pub community_id: i64,
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub nsfw: bool,
    pub nsfl: bool,
    pub post_count: i32,
    pub subscriptions_count: i32,
    pub banned: bool,
    pub topic_id: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct FeedItemsResponse {
    pub posts: Vec<serde_json::Value>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct ToggleResponse {
    pub enabled: bool,
}

#[derive(Debug, Serialize)]
pub struct FeedMemberRow {
    pub user_id: i64,
    pub username: String,
    pub is_owner: bool,
    pub joined: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct FeedMembersResponse {
    pub members: Vec<FeedMemberRow>,
    pub total: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct FeedJoinRequestRow {
    pub id: i64,
    pub user_id: Option<i64>,
    pub username: Option<String>,
    pub message: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub processed: bool,
    pub accepted: bool,
}

#[derive(Debug, Serialize)]
pub struct FeedJoinRequestsResponse {
    pub requests: Vec<FeedJoinRequestRow>,
    pub total: i64,
}

#[derive(Debug, Deserialize)]
pub struct JoinFeedRequest {
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DecideJoinRequest {
    pub accept: bool,
}

// ---------------------------------------------------------------------------
// Internal row types
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct FeedRow {
    id: i64,
    title: Option<String>,
    name: Option<String>,
    machine_name: Option<String>,
    description: Option<String>,
    description_html: Option<String>,
    nsfw: Option<bool>,
    nsfl: Option<bool>,
    public: Option<bool>,
    is_instance_feed: Option<bool>,
    show_posts_in_children: Option<bool>,
    subscriptions_count: Option<i32>,
    num_communities: Option<i32>,
    parent_feed_id: Option<i64>,
    user_id: Option<i64>,
    created_at: Option<DateTime<Utc>>,
    last_edit: Option<DateTime<Utc>>,
    ap_id: Option<String>,
    ap_profile_id: Option<String>,
    ap_public_url: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct FeedCommunityRow {
    community_id: i64,
    name: String,
    title: Option<String>,
    description: Option<String>,
    nsfw: bool,
    nsfl: bool,
    post_count: i32,
    subscriptions_count: i32,
    banned: bool,
    topic_id: Option<i64>,
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// NOTIF_FEED = 5 (pyfedi constants.py)
const NOTIF_FEED: i32 = 5;
/// Role values for feed membership (upstream SUBSCRIPTION_*):
/// 0 = non-member, 1 = member, 2 = owner.
const SUBSCRIPTION_NONMEMBER: i32 = 0;
const SUBSCRIPTION_MEMBER: i32 = 1;
const SUBSCRIPTION_OWNER: i32 = 2;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn slugify_name(name: &str) -> String {
    name.trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
}

async fn feed_row_by_id(pool: &PgPool, feed_id: i64) -> AppResult<FeedRow> {
    sqlx::query_as::<_, FeedRow>(
        r#"
        SELECT id, title, name, machine_name, description, description_html,
               nsfw, nsfl, public, is_instance_feed, show_posts_in_children,
               subscriptions_count, num_communities, parent_feed_id, user_id,
               created_at, last_edit, ap_id, ap_profile_id, ap_public_url
        FROM feed
        WHERE id = $1
        "#,
    )
    .bind(feed_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Feed {} not found", feed_id)))
}

/// Returns (status, is_owner) for the user in the feed.
/// Membership is stored in `feed_join_request` (accepted=true). The feed
/// creator/owner is the `feed.user_id`. Pending (unprocessed) requests mean
/// the user is awaiting approval.
async fn feed_subscription_status(
    pool: &PgPool,
    feed: &FeedRow,
    user_id: Option<i64>,
) -> AppResult<(i32, bool)> {
    let Some(uid) = user_id else {
        return Ok((SUBSCRIPTION_NONMEMBER, false));
    };
    if feed.user_id == Some(uid) {
        return Ok((SUBSCRIPTION_OWNER, true));
    }
    let req = sqlx::query_as::<_, (bool, bool)>(
        r#"
        SELECT processed, accepted
        FROM feed_join_request
        WHERE user_id = $1 AND feed_id = $2
        ORDER BY id DESC
        LIMIT 1
        "#,
    )
    .bind(uid)
    .bind(feed.id)
    .fetch_optional(pool)
    .await?;

    match req {
        Some((true, true)) => Ok((SUBSCRIPTION_MEMBER, false)),
        Some((true, false)) => Ok((SUBSCRIPTION_NONMEMBER, false)),
        Some((false, _)) => Ok((3, false)), // pending
        None => Ok((SUBSCRIPTION_NONMEMBER, false)),
    }
}

async fn feed_notify_enabled(pool: &PgPool, feed_id: i64, user_id: i64) -> AppResult<bool> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM notification_subscription WHERE user_id = $1 AND feed_id = $2 AND notif_type = $3)",
    )
    .bind(user_id)
    .bind(feed_id)
    .bind(NOTIF_FEED)
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

async fn build_feed_response(
    pool: &PgPool,
    row: &FeedRow,
    auth: Option<&AuthUser>,
) -> AppResult<FeedResponse> {
    let (status, is_owner) = feed_subscription_status(pool, row, auth.map(|a| a.user_id)).await?;
    let notify_new_posts = match auth {
        Some(u) => feed_notify_enabled(pool, row.id, u.user_id).await?,
        None => false,
    };
    let subscription_status = match status {
        SUBSCRIPTION_OWNER => "owner".to_string(),
        SUBSCRIPTION_MEMBER => "member".to_string(),
        3 => "pending".to_string(),
        _ => "nonmember".to_string(),
    };
    Ok(FeedResponse {
        id: row.id,
        title: row.title.clone().unwrap_or_default(),
        name: row.name.clone().unwrap_or_default(),
        machine_name: row.machine_name.clone(),
        description: row.description.clone(),
        description_html: row.description_html.clone(),
        nsfw: row.nsfw.unwrap_or(false),
        nsfl: row.nsfl.unwrap_or(false),
        public: row.public.unwrap_or(true),
        is_instance_feed: row.is_instance_feed.unwrap_or(false),
        show_posts_in_children: row.show_posts_in_children.unwrap_or(false),
        subscriptions_count: row.subscriptions_count.unwrap_or(0),
        num_communities: row.num_communities.unwrap_or(0),
        parent_feed_id: row.parent_feed_id,
        user_id: row.user_id,
        created_at: row.created_at,
        last_edit: row.last_edit,
        is_local: row.ap_id.is_none(),
        subscribed: status >= SUBSCRIPTION_MEMBER,
        subscription_status,
        notify_new_posts,
    })
}

/// Recursively gather a feed's own id plus all child feed ids (upstream
/// `get_all_child_feed_ids`).
async fn feed_and_child_ids(pool: &PgPool, feed_id: i64) -> AppResult<Vec<i64>> {
    let mut ids = vec![feed_id];
    let children: Vec<i64> = sqlx::query_scalar("SELECT id FROM feed WHERE parent_feed_id = $1")
        .bind(feed_id)
        .fetch_all(pool)
        .await?;
    // Box the recursive future to keep the async fn's size finite.
    let child_ids: Vec<i64> = Box::pin(async move {
        let mut acc = Vec::new();
        for child in children {
            acc.extend(feed_and_child_ids(pool, child).await?);
        }
        Ok::<_, AppError>(acc)
    })
    .await?;
    ids.extend(child_ids);
    Ok(ids)
}

/// All community ids belonging to the feed (including children when
/// show_posts_in_children is set).
async fn feed_community_ids(
    pool: &PgPool,
    feed: &FeedRow,
    include_children: bool,
) -> AppResult<Vec<i64>> {
    let feed_ids = if include_children && feed.show_posts_in_children.unwrap_or(false) {
        feed_and_child_ids(pool, feed.id).await?
    } else {
        vec![feed.id]
    };
    let community_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT community_id FROM feed_item WHERE feed_id = ANY($1) ORDER BY community_id",
    )
    .bind(&feed_ids)
    .fetch_all(pool)
    .await?;
    Ok(community_ids)
}

// ---------------------------------------------------------------------------
// 1. GET /feeds — list feeds (public + subscribed)
// ---------------------------------------------------------------------------

pub async fn list_feeds(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(params): Query<ListFeedsQuery>,
) -> AppResult<Json<FeedListResponse>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(25).clamp(1, 100);
    let offset = (page - 1) * per_page;

    let mut where_clauses: Vec<String> = Vec::new();
    if let Some(ref search) = params.search {
        if !search.trim().is_empty() {
            where_clauses.push(format!(
                "AND (f.title ILIKE '%' || $1 || '%' OR f.name ILIKE '%' || $1 || '%' OR COALESCE(f.description,'') ILIKE '%' || $1 || '%')"
            ));
        }
    }
    if let Some(ref auth_user) = auth.0 {
        where_clauses.push(format!(
            "AND (f.public = TRUE OR f.user_id = {} OR EXISTS (SELECT 1 FROM feed_join_request fjr WHERE fjr.feed_id = f.id AND fjr.user_id = {} AND fjr.processed = TRUE AND fjr.accepted = TRUE))",
            auth_user.user_id, auth_user.user_id
        ));
    } else {
        where_clauses.push("AND f.public = TRUE".to_string());
    }
    let where_sql = where_clauses.join(" ");

    let count_sql = format!("SELECT COUNT(*) FROM feed f WHERE 1=1 {}", where_sql);
    let total: i64 = if let Some(ref search) = params.search {
        if search.trim().is_empty() {
            sqlx::query_scalar(&count_sql).fetch_one(&pool).await?
        } else {
            sqlx::query_scalar(&count_sql)
                .bind(search)
                .fetch_one(&pool)
                .await?
        }
    } else {
        sqlx::query_scalar(&count_sql).fetch_one(&pool).await?
    };

    let data_sql = format!(
        r#"
        SELECT id, title, name, machine_name, description, description_html,
               nsfw, nsfl, public, is_instance_feed, show_posts_in_children,
               subscriptions_count, num_communities, parent_feed_id, user_id,
               created_at, last_edit, ap_id, ap_profile_id, ap_public_url
        FROM feed f
        WHERE 1=1 {}
        ORDER BY f.title ASC
        LIMIT {} OFFSET {}
        "#,
        where_sql, per_page, offset
    );

    let rows: Vec<FeedRow> = if let Some(ref search) = params.search {
        if search.trim().is_empty() {
            sqlx::query_as::<_, FeedRow>(&data_sql)
                .fetch_all(&pool)
                .await?
        } else {
            sqlx::query_as::<_, FeedRow>(&data_sql)
                .bind(search)
                .fetch_all(&pool)
                .await?
        }
    } else {
        sqlx::query_as::<_, FeedRow>(&data_sql)
            .fetch_all(&pool)
            .await?
    };

    let mut feeds = Vec::with_capacity(rows.len());
    for row in &rows {
        feeds.push(build_feed_response(&pool, row, auth.0.as_ref()).await?);
    }

    Ok(Json(FeedListResponse {
        feeds,
        total,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// 2. GET /feeds/:id — get a single feed
// ---------------------------------------------------------------------------

pub async fn get_feed(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Path(feed_id): Path<i64>,
) -> AppResult<Json<FeedResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    // Private feeds: only owner / members / pending can see
    if !row.public.unwrap_or(true) {
        let uid = auth.0.as_ref().map(|a| a.user_id);
        let (status, _) = feed_subscription_status(&pool, &row, uid).await?;
        if status == SUBSCRIPTION_NONMEMBER {
            return Err(AppError::NotFound(format!("Feed {} not found", feed_id)));
        }
    }
    let resp = build_feed_response(&pool, &row, auth.0.as_ref()).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 3. POST /feeds — create a feed (local)
// ---------------------------------------------------------------------------

pub async fn create_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<CreateFeedRequest>,
) -> AppResult<Json<FeedResponse>> {
    let title = req.title.trim().to_string();
    if title.is_empty() {
        return Err(AppError::Validation("Feed title must not be empty".into()));
    }
    let name = if req.name.trim().is_empty() {
        slugify_name(&title)
    } else {
        slugify_name(&req.name)
    };
    if name.is_empty() {
        return Err(AppError::Validation("Feed name must not be empty".into()));
    }
    if name.contains('-') {
        return Err(AppError::Validation(
            "Feed name may only contain letters, numbers and underscores".into(),
        ));
    }

    // Name must be unique
    let exists = sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM feed WHERE name = $1)")
        .bind(&name)
        .fetch_one(&pool)
        .await?;
    if exists {
        return Err(AppError::Conflict(format!(
            "A feed named '{}' already exists",
            name
        )));
    }

    let row = sqlx::query_as::<_, FeedRow>(
        r#"
        INSERT INTO feed (
            user_id, title, name, machine_name, description, description_html,
            nsfw, nsfl, public, is_instance_feed, show_posts_in_children,
            subscriptions_count, num_communities, created_at, last_edit
        )
        VALUES ($1, $2, $3, $3, $4, $4, $5, $6, $7, FALSE, $8, 1, 0, NOW(), NOW())
        RETURNING id, title, name, machine_name, description, description_html,
                  nsfw, nsfl, public, is_instance_feed, show_posts_in_children,
                  subscriptions_count, num_communities, parent_feed_id, user_id,
                  created_at, last_edit, ap_id, ap_profile_id, ap_public_url
        "#,
    )
    .bind(auth.user_id)
    .bind(&title)
    .bind(&name)
    .bind(&req.description)
    .bind(req.nsfw.unwrap_or(false))
    .bind(req.nsfl.unwrap_or(false))
    .bind(req.public.unwrap_or(true))
    .bind(req.show_posts_in_children.unwrap_or(false))
    .fetch_one(&pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db_err) => {
            if db_err
                .constraint()
                .map(|c| c.contains("unique"))
                .unwrap_or(false)
            {
                AppError::Conflict(format!("A feed named '{}' already exists", name))
            } else {
                AppError::Database(e)
            }
        }
        _ => AppError::Database(e),
    })?;

    // Parent feed
    if let Some(parent) = req.parent_feed_id {
        sqlx::query("UPDATE feed SET parent_feed_id = $1 WHERE id = $2")
            .bind(parent)
            .bind(row.id)
            .execute(&pool)
            .await?;
    }

    // Add initial communities
    if let Some(community_ids) = req.community_ids {
        add_communities_to_feed(&pool, row.id, &community_ids).await?;
    }

    // Owner join request (accepted)
    sqlx::query(
        r#"
        INSERT INTO feed_join_request (user_id, feed_id, message, processed, accepted)
        VALUES ($1, $2, 'owner', TRUE, TRUE)
        "#,
    )
    .bind(auth.user_id)
    .bind(row.id)
    .execute(&pool)
    .await?;

    let full = feed_row_by_id(&pool, row.id).await?;
    let resp = build_feed_response(&pool, &full, Some(&auth)).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 4. POST /feeds/remote — add a remote feed (stores metadata; no live fetch)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct AddRemoteFeedRequest {
    /// e.g. `https://server.name/f/feedname` or `~feedname@server.name`
    pub address: String,
    pub title: Option<String>,
    pub description: Option<String>,
}

pub async fn add_remote_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<AddRemoteFeedRequest>,
) -> AppResult<Json<FeedResponse>> {
    let address = req.address.trim().to_lowercase();
    if address.is_empty() {
        return Err(AppError::Validation(
            "Feed address must not be empty".into(),
        ));
    }
    // Parse the remote actor name + server from the address.
    // Accepts `~feed@server` or `https://server/f/feed`.
    let (feed_name, server) = if address.starts_with("https://") || address.starts_with("http://") {
        let rest = address
            .strip_prefix("https://")
            .or_else(|| address.strip_prefix("http://"))
            .unwrap_or("");
        let mut parts = rest.splitn(2, '/');
        let host = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("");
        let last = path.rsplit('/').next().unwrap_or("");
        (last.to_string(), host.to_string())
    } else if let Some(stripped) = address.strip_prefix('~') {
        let mut parts = stripped.splitn(2, '@');
        let name = parts.next().unwrap_or("").to_string();
        let server = parts.next().unwrap_or("").to_string();
        (name, server)
    } else {
        return Err(AppError::Validation(
            "Feed address must look like ~feedname@server.name or https://server.name/f/feedname"
                .into(),
        ));
    };
    if feed_name.is_empty() || server.is_empty() {
        return Err(AppError::Validation("Invalid feed address".into()));
    }

    // Look for an existing remote feed by ap_id
    let ap_id = format!("{}@{}", feed_name, server);
    if let Some(existing_id) = sqlx::query_scalar::<_, i64>(
        "SELECT id FROM feed WHERE ap_id = $1 OR LOWER(name) = LOWER($2)",
    )
    .bind(&ap_id)
    .bind(&feed_name)
    .fetch_optional(&pool)
    .await?
    {
        let row = feed_row_by_id(&pool, existing_id).await?;
        let resp = build_feed_response(&pool, &row, Some(&auth)).await?;
        return Ok(Json(resp));
    }

    // Upsert the instance row for the remote server
    let instance_id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO instance (domain, software) VALUES ($1, 'unknown') \
         ON CONFLICT (domain) DO UPDATE SET domain = EXCLUDED.domain RETURNING id",
    )
    .bind(&server)
    .fetch_optional(&pool)
    .await?;

    let row = sqlx::query_as::<_, FeedRow>(
        r#"
        INSERT INTO feed (
            user_id, title, name, machine_name, description,
            nsfw, nsfl, public, is_instance_feed, show_posts_in_children,
            subscriptions_count, num_communities, instance_id,
            created_at, last_edit, ap_id, ap_profile_id, ap_public_url, ap_domain
        )
        VALUES (
            $1, $2, $3, $3, $4,
            FALSE, FALSE, TRUE, FALSE, FALSE,
            0, 0, $5,
            NOW(), NOW(), $6, $6, $7, $8
        )
        RETURNING id, title, name, machine_name, description, description_html,
                  nsfw, nsfl, public, is_instance_feed, show_posts_in_children,
                  subscriptions_count, num_communities, parent_feed_id, user_id,
                  created_at, last_edit, ap_id, ap_profile_id, ap_public_url
        "#,
    )
    .bind(auth.user_id)
    .bind(req.title.clone().unwrap_or_else(|| feed_name.clone()))
    .bind(&feed_name)
    .bind(&req.description)
    .bind(instance_id)
    .bind(&ap_id)
    .bind(format!("https://{}/f/{}", server, feed_name))
    .bind(&server)
    .fetch_one(&pool)
    .await?;

    let full = feed_row_by_id(&pool, row.id).await?;
    let resp = build_feed_response(&pool, &full, Some(&auth)).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 5. PUT /feeds/:id — edit feed (owner only)
// ---------------------------------------------------------------------------

pub async fn edit_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(feed_id): Path<i64>,
    Json(req): Json<UpdateFeedRequest>,
) -> AppResult<Json<FeedResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    if row.user_id != Some(auth.user_id) {
        return Err(AppError::Forbidden(
            "Only the feed owner can edit it".into(),
        ));
    }

    // If community_ids supplied, replace the set
    if let Some(community_ids) = &req.community_ids {
        let mut txn = pool.begin().await?;
        sqlx::query("DELETE FROM feed_item WHERE feed_id = $1")
            .bind(feed_id)
            .execute(&mut *txn)
            .await?;
        sqlx::query("UPDATE feed SET num_communities = 0 WHERE id = $1")
            .bind(feed_id)
            .execute(&mut *txn)
            .await?;
        txn.commit().await?;
        add_communities_to_feed(&pool, feed_id, community_ids).await?;
    }

    // Parent feed id: explicit None means clear it
    let parent_id: Option<i64> = req.parent_feed_id.unwrap_or(row.parent_feed_id);
    // Avoid self-referencing
    if parent_id == Some(feed_id) {
        return Err(AppError::Validation(
            "A feed cannot be its own parent".into(),
        ));
    }

    sqlx::query(
        r#"
        UPDATE feed SET
            title = COALESCE($2, title),
            description = COALESCE($3, description),
            description_html = COALESCE($3, description_html),
            public = COALESCE($4, public),
            nsfw = COALESCE($5, nsfw),
            nsfl = COALESCE($6, nsfl),
            show_posts_in_children = COALESCE($7, show_posts_in_children),
            parent_feed_id = $8,
            last_edit = NOW()
        WHERE id = $1
        "#,
    )
    .bind(feed_id)
    .bind(&req.title)
    .bind(&req.description)
    .bind(req.public)
    .bind(req.nsfw)
    .bind(req.nsfl)
    .bind(req.show_posts_in_children)
    .bind(parent_id)
    .execute(&pool)
    .await?;

    let full = feed_row_by_id(&pool, feed_id).await?;
    let resp = build_feed_response(&pool, &full, Some(&auth)).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 6. DELETE /feeds/:id — delete feed (owner only)
// ---------------------------------------------------------------------------

pub async fn delete_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(feed_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    if row.user_id != Some(auth.user_id) {
        return Err(AppError::Forbidden(
            "Only the feed owner can delete it".into(),
        ));
    }

    let mut txn = pool.begin().await?;
    sqlx::query("DELETE FROM feed_item WHERE feed_id = $1")
        .bind(feed_id)
        .execute(&mut *txn)
        .await?;
    sqlx::query("DELETE FROM feed_join_request WHERE feed_id = $1")
        .bind(feed_id)
        .execute(&mut *txn)
        .await?;
    sqlx::query("DELETE FROM notification_subscription WHERE feed_id = $1")
        .bind(feed_id)
        .execute(&mut *txn)
        .await?;
    sqlx::query("DELETE FROM feed WHERE id = $1")
        .bind(feed_id)
        .execute(&mut *txn)
        .await?;
    txn.commit().await?;

    Ok(Json(SuccessResponse {
        success: true,
        message: "Feed deleted".into(),
    }))
}

// ---------------------------------------------------------------------------
// 7. GET /feeds/:id/items — posts from the feed's communities
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct FeedItemsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub sort: Option<String>,
}

pub async fn feed_items(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Path(feed_id): Path<i64>,
    Query(params): Query<FeedItemsQuery>,
) -> AppResult<Json<FeedItemsResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    if !row.public.unwrap_or(true) {
        let uid = auth.0.as_ref().map(|a| a.user_id);
        let (status, _) = feed_subscription_status(&pool, &row, uid).await?;
        if status == SUBSCRIPTION_NONMEMBER {
            return Err(AppError::NotFound(format!("Feed {} not found", feed_id)));
        }
    }

    let include_children = true;
    let community_ids = feed_community_ids(&pool, &row, include_children).await?;
    if community_ids.is_empty() {
        return Ok(Json(FeedItemsResponse {
            posts: vec![],
            total: 0,
            page: 1,
            per_page: 25,
        }));
    }

    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(25).clamp(1, 100);
    let offset = (page - 1) * per_page;
    let order_clause = match params.sort.as_deref() {
        Some("new") => "p.posted_at DESC",
        Some("top") => "p.score DESC, p.posted_at DESC",
        Some("old") => "p.posted_at ASC",
        _ => "p.posted_at DESC",
    };

    // Feed items are posts, so the viewer's bot/reposter settings apply here as
    // they do on the main listing: pyfedi's feeds are paginated through the same
    // `get_deduped_post_ids` helper (`app/utils.py`) that filters them.
    let visibility =
        crate::post::viewer_visibility(&pool, auth.0.as_ref().map(|u| u.user_id)).await?;
    let post_filter = visibility.predicates().join(" ");

    let total: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM post p \
         WHERE p.community_id = ANY($1) AND p.deleted = FALSE {}",
        post_filter
    ))
    .bind(&community_ids)
    .fetch_one(&pool)
    .await?;

    let sql = format!(
        r#"
        SELECT
            p.id,
            p.title,
            p.body,
            p.body_html,
            p.url,
            p.slug,
            p.community_id,
            c.name AS community_name,
            p.user_id,
            u.user_name AS author_username,
            p.created_at,
            p.posted_at,
            p.edited_at,
            p.score,
            p.up_votes,
            p.down_votes,
            p.reply_count,
            p.comments_enabled,
            p.nsfw,
            p.nsfl,
            p.sticky,
            p.instance_sticky,
            p.deleted,
            p.ai_generated,
            p.type
        FROM post p
        LEFT JOIN community c ON c.id = p.community_id
        LEFT JOIN "user" u ON u.id = p.user_id
        WHERE p.community_id = ANY($1) AND p.deleted = FALSE {}
        ORDER BY {}
        LIMIT {} OFFSET {}
        "#,
        post_filter, order_clause, per_page, offset
    );

    let rows: Vec<serde_json::Value> = sqlx::query(&sql)
        .bind(&community_ids)
        .fetch_all(&pool)
        .await?
        .into_iter()
        .map(|r| {
            serde_json::json!({
                "id": r.get::<i64, _>("id"),
                "title": r.get::<String, _>("title"),
                "body": r.get::<Option<String>, _>("body"),
                "body_html": r.get::<Option<String>, _>("body_html"),
                "url": r.get::<Option<String>, _>("url"),
                "slug": r.get::<Option<String>, _>("slug"),
                "community_id": r.get::<Option<i64>, _>("community_id"),
                "community_name": r.get::<Option<String>, _>("community_name"),
                "user_id": r.get::<Option<i64>, _>("user_id"),
                "author_username": r.get::<Option<String>, _>("author_username"),
                "created_at": r.get::<chrono::DateTime<Utc>, _>("created_at"),
                "posted_at": r.get::<chrono::DateTime<Utc>, _>("posted_at"),
                "edited_at": r.get::<Option<chrono::DateTime<Utc>>, _>("edited_at"),
                "score": r.get::<i32, _>("score"),
                "up_votes": r.get::<i32, _>("up_votes"),
                "down_votes": r.get::<i32, _>("down_votes"),
                "reply_count": r.get::<i32, _>("reply_count"),
                "comments_enabled": r.get::<bool, _>("comments_enabled"),
                "nsfw": r.get::<bool, _>("nsfw"),
                "nsfl": r.get::<bool, _>("nsfl"),
                "sticky": r.get::<bool, _>("sticky"),
                "deleted": r.get::<bool, _>("deleted"),
                "type": r.get::<String, _>("type"),
            })
        })
        .collect();

    Ok(Json(FeedItemsResponse {
        posts: rows,
        total,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// 8. GET /feeds/:id/communities — members (communities) of the feed
// ---------------------------------------------------------------------------

pub async fn feed_communities(
    State(pool): State<PgPool>,
    Path(feed_id): Path<i64>,
) -> AppResult<Json<Vec<FeedCommunityItem>>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    let communities = sqlx::query_as::<_, FeedCommunityRow>(
        r#"
        SELECT
            c.id AS community_id,
            c.name,
            c.title,
            c.description,
            c.nsfw,
            c.nsfl,
            c.post_count,
            c.subscriptions_count,
            c.banned,
            c.topic_id
        FROM feed_item fi
        JOIN community c ON c.id = fi.community_id
        WHERE fi.feed_id = $1 AND c.banned = FALSE
        ORDER BY c.title ASC
        "#,
    )
    .bind(row.id)
    .fetch_all(&pool)
    .await?;

    let items: Vec<FeedCommunityItem> = communities
        .into_iter()
        .map(|c| FeedCommunityItem {
            community_id: c.community_id,
            name: c.name,
            title: c.title,
            description: c.description,
            nsfw: c.nsfw,
            nsfl: c.nsfl,
            post_count: c.post_count,
            subscriptions_count: c.subscriptions_count,
            banned: c.banned,
            topic_id: c.topic_id,
        })
        .collect();

    Ok(Json(items))
}

// ---------------------------------------------------------------------------
// 9. POST /feeds/:id/communities — add communities to the feed (owner only)
// ---------------------------------------------------------------------------

pub async fn add_feed_communities(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(feed_id): Path<i64>,
    Json(req): Json<FeedCommunitiesRequest>,
) -> AppResult<Json<SuccessResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    if row.user_id != Some(auth.user_id) {
        return Err(AppError::Forbidden(
            "Only the feed owner can edit it".into(),
        ));
    }
    if req.community_ids.is_empty() {
        return Err(AppError::Validation(
            "community_ids must not be empty".into(),
        ));
    }
    add_communities_to_feed(&pool, feed_id, &req.community_ids).await?;
    Ok(Json(SuccessResponse {
        success: true,
        message: "Communities added to feed".into(),
    }))
}

async fn add_communities_to_feed(
    pool: &PgPool,
    feed_id: i64,
    community_ids: &[i64],
) -> AppResult<()> {
    for community_id in community_ids {
        // Verify the community exists
        let exists =
            sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM community WHERE id = $1)")
                .bind(community_id)
                .fetch_one(pool)
                .await?;
        if !exists {
            return Err(AppError::NotFound(format!(
                "Community {} not found",
                community_id
            )));
        }
        sqlx::query(
            "INSERT INTO feed_item (feed_id, community_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(feed_id)
        .bind(community_id)
        .execute(pool)
        .await?;
    }
    // Recompute num_communities
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM feed_item WHERE feed_id = $1")
        .bind(feed_id)
        .fetch_one(pool)
        .await?;
    sqlx::query("UPDATE feed SET num_communities = $1 WHERE id = $2")
        .bind(count)
        .bind(feed_id)
        .execute(pool)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 10. DELETE /feeds/:id/communities/:community_id — remove a community
// ---------------------------------------------------------------------------

pub async fn remove_feed_community(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((feed_id, community_id)): Path<(i64, i64)>,
) -> AppResult<Json<SuccessResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    if row.user_id != Some(auth.user_id) {
        return Err(AppError::Forbidden(
            "Only the feed owner can edit it".into(),
        ));
    }
    let deleted = sqlx::query("DELETE FROM feed_item WHERE feed_id = $1 AND community_id = $2")
        .bind(feed_id)
        .bind(community_id)
        .execute(&pool)
        .await?
        .rows_affected();
    if deleted == 0 {
        return Err(AppError::NotFound(
            "Community is not a member of this feed".into(),
        ));
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM feed_item WHERE feed_id = $1")
        .bind(feed_id)
        .fetch_one(&pool)
        .await?;
    sqlx::query("UPDATE feed SET num_communities = $1 WHERE id = $2")
        .bind(count)
        .bind(feed_id)
        .execute(&pool)
        .await?;
    Ok(Json(SuccessResponse {
        success: true,
        message: "Community removed from feed".into(),
    }))
}

// ---------------------------------------------------------------------------
// 11. POST /feeds/:id/subscribe — subscribe / join a feed
// ---------------------------------------------------------------------------

pub async fn subscribe_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(feed_id): Path<i64>,
    Json(req): Json<JoinFeedRequest>,
) -> AppResult<Json<SuccessResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    let (status, _) = feed_subscription_status(&pool, &row, Some(auth.user_id)).await?;
    if status >= SUBSCRIPTION_MEMBER {
        return Err(AppError::Conflict("Already subscribed to this feed".into()));
    }

    if row.public.unwrap_or(true) {
        // Instant join for public feeds
        sqlx::query(
            r#"
            INSERT INTO feed_join_request (user_id, feed_id, message, processed, accepted)
            VALUES ($1, $2, $3, TRUE, TRUE)
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(auth.user_id)
        .bind(feed_id)
        .bind(&req.message)
        .execute(&pool)
        .await?;
        sqlx::query("UPDATE feed SET subscriptions_count = subscriptions_count + 1 WHERE id = $1")
            .bind(feed_id)
            .execute(&pool)
            .await?;
        Ok(Json(SuccessResponse {
            success: true,
            message: "Subscribed to feed".into(),
        }))
    } else {
        // Private feed — create a pending join request
        sqlx::query(
            r#"
            INSERT INTO feed_join_request (user_id, feed_id, message, processed, accepted)
            VALUES ($1, $2, $3, FALSE, FALSE)
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(auth.user_id)
        .bind(feed_id)
        .bind(&req.message)
        .execute(&pool)
        .await?;
        Ok(Json(SuccessResponse {
            success: true,
            message: "Join request sent to feed owner".into(),
        }))
    }
}

// ---------------------------------------------------------------------------
// 12. POST /feeds/:id/unsubscribe — leave a feed
// ---------------------------------------------------------------------------

pub async fn unsubscribe_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(feed_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    if row.user_id == Some(auth.user_id) {
        return Err(AppError::BadRequest(
            "The feed owner cannot unsubscribe — delete the feed instead".into(),
        ));
    }
    let deleted = sqlx::query(
        "DELETE FROM feed_join_request WHERE user_id = $1 AND feed_id = $2 AND processed = TRUE AND accepted = TRUE",
    )
    .bind(auth.user_id)
    .bind(feed_id)
    .execute(&pool)
    .await?
    .rows_affected();
    if deleted == 0 {
        return Err(AppError::NotFound("Not subscribed to this feed".into()));
    }
    sqlx::query(
        "UPDATE feed SET subscriptions_count = GREATEST(subscriptions_count - 1, 0) WHERE id = $1",
    )
    .bind(feed_id)
    .execute(&pool)
    .await?;
    // Also remove any pending request and notification subscription
    sqlx::query("DELETE FROM feed_join_request WHERE user_id = $1 AND feed_id = $2")
        .bind(auth.user_id)
        .bind(feed_id)
        .execute(&pool)
        .await?;
    sqlx::query("DELETE FROM notification_subscription WHERE user_id = $1 AND feed_id = $2")
        .bind(auth.user_id)
        .bind(feed_id)
        .execute(&pool)
        .await?;
    Ok(Json(SuccessResponse {
        success: true,
        message: "Unsubscribed from feed".into(),
    }))
}

// ---------------------------------------------------------------------------
// 13. GET /feeds/:id/members — list feed members (subscribers + owner)
// ---------------------------------------------------------------------------

pub async fn feed_members(
    State(pool): State<PgPool>,
    Path(feed_id): Path<i64>,
) -> AppResult<Json<FeedMembersResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    let mut members: Vec<FeedMemberRow> = Vec::new();

    // Owner
    if let Some(owner_id) = row.user_id {
        if let Some(username) =
            sqlx::query_scalar::<_, String>("SELECT user_name FROM \"user\" WHERE id = $1")
                .bind(owner_id)
                .fetch_optional(&pool)
                .await?
        {
            members.push(FeedMemberRow {
                user_id: owner_id,
                username,
                is_owner: true,
                joined: None,
            });
        }
    }

    // Subscribers (accepted join requests)
    let subscribers = sqlx::query_as::<_, (i64, String, Option<DateTime<Utc>>)>(
        r#"
        SELECT fjr.user_id, u.user_name, fjr.created_at
        FROM feed_join_request fjr
        JOIN "user" u ON u.id = fjr.user_id
        WHERE fjr.feed_id = $1 AND fjr.processed = TRUE AND fjr.accepted = TRUE
        ORDER BY fjr.created_at ASC
        "#,
    )
    .bind(feed_id)
    .fetch_all(&pool)
    .await?;
    for (user_id, username, joined) in subscribers {
        members.push(FeedMemberRow {
            user_id,
            username,
            is_owner: false,
            joined,
        });
    }

    let total = members.len() as i64;
    Ok(Json(FeedMembersResponse { members, total }))
}

// ---------------------------------------------------------------------------
// 14. GET /feeds/:id/join-requests — pending requests (owner only)
// ---------------------------------------------------------------------------

pub async fn feed_join_requests(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(feed_id): Path<i64>,
) -> AppResult<Json<FeedJoinRequestsResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    if row.user_id != Some(auth.user_id) {
        return Err(AppError::Forbidden(
            "Only the feed owner can view requests".into(),
        ));
    }
    let requests = sqlx::query_as::<_, FeedJoinRequestRow>(
        r#"
        SELECT
            fjr.id,
            fjr.user_id,
            u.user_name AS username,
            fjr.message,
            fjr.created_at,
            fjr.processed,
            fjr.accepted
        FROM feed_join_request fjr
        LEFT JOIN "user" u ON u.id = fjr.user_id
        WHERE fjr.feed_id = $1 AND fjr.processed = FALSE
        ORDER BY fjr.created_at ASC
        "#,
    )
    .bind(feed_id)
    .fetch_all(&pool)
    .await?;
    let total = requests.len() as i64;
    Ok(Json(FeedJoinRequestsResponse { requests, total }))
}

// ---------------------------------------------------------------------------
// 15. POST /feeds/:id/join-requests/:request_id — accept/deny (owner only)
// ---------------------------------------------------------------------------

pub async fn decide_feed_join_request(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((feed_id, request_id)): Path<(i64, i64)>,
    Json(req): Json<DecideJoinRequest>,
) -> AppResult<Json<SuccessResponse>> {
    let row = feed_row_by_id(&pool, feed_id).await?;
    if row.user_id != Some(auth.user_id) {
        return Err(AppError::Forbidden(
            "Only the feed owner can decide requests".into(),
        ));
    }

    // Fetch the request to know the user
    let request = sqlx::query_as::<_, (i64, Option<i64>)>(
        "SELECT id, user_id FROM feed_join_request WHERE id = $1 AND feed_id = $2",
    )
    .bind(request_id)
    .bind(feed_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Join request not found".into()))?;

    sqlx::query("UPDATE feed_join_request SET processed = TRUE, accepted = $1 WHERE id = $2")
        .bind(req.accept)
        .bind(request_id)
        .execute(&pool)
        .await?;

    if req.accept {
        if let Some(uid) = request.1 {
            // Avoid double-counting if the user already has an accepted request
            let already: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM feed_join_request WHERE user_id = $1 AND feed_id = $2 AND processed = TRUE AND accepted = TRUE",
            )
            .bind(uid)
            .bind(feed_id)
            .fetch_one(&pool)
            .await?;
            if already <= 1 {
                sqlx::query(
                    "UPDATE feed SET subscriptions_count = subscriptions_count + 1 WHERE id = $1",
                )
                .bind(feed_id)
                .execute(&pool)
                .await?;
            }
        }
    }

    Ok(Json(SuccessResponse {
        success: true,
        message: if req.accept {
            "Join request accepted".into()
        } else {
            "Join request denied".into()
        },
    }))
}

// ---------------------------------------------------------------------------
// 16. POST /feeds/:id/notification — toggle feed notifications
// ---------------------------------------------------------------------------

pub async fn toggle_feed_notification(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(feed_id): Path<i64>,
) -> AppResult<Json<ToggleResponse>> {
    feed_row_by_id(&pool, feed_id).await?;
    let (status, _) = feed_subscription_status(
        &pool,
        &feed_row_by_id(&pool, feed_id).await?,
        Some(auth.user_id),
    )
    .await?;
    if status == SUBSCRIPTION_NONMEMBER {
        return Err(AppError::Forbidden("Subscribe to the feed first".into()));
    }

    let exists = feed_notify_enabled(&pool, feed_id, auth.user_id).await?;
    if exists {
        sqlx::query(
            "DELETE FROM notification_subscription WHERE user_id = $1 AND feed_id = $2 AND notif_type = $3",
        )
        .bind(auth.user_id)
        .bind(feed_id)
        .bind(NOTIF_FEED)
        .execute(&pool)
        .await?;
        Ok(Json(ToggleResponse { enabled: false }))
    } else {
        sqlx::query(
            r#"
            INSERT INTO notification_subscription (user_id, feed_id, notif_type, community_id, post_id, topic_id)
            VALUES ($1, $2, $3, NULL, NULL, NULL)
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(auth.user_id)
        .bind(feed_id)
        .bind(NOTIF_FEED)
        .execute(&pool)
        .await?;
        Ok(Json(ToggleResponse { enabled: true }))
    }
}

// ---------------------------------------------------------------------------
// Router builder — call from main.rs (register under /api/feeds)
// ---------------------------------------------------------------------------

pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post, put};

    axum::Router::new()
        .route("/", get(list_feeds))
        .route("/", axum_post(create_feed))
        .route("/remote", axum_post(add_remote_feed))
        .route("/{id}", get(get_feed))
        .route("/{id}", put(edit_feed))
        .route("/{id}", axum::routing::delete(delete_feed))
        .route("/{id}/items", get(feed_items))
        .route("/{id}/communities", get(feed_communities))
        .route("/{id}/communities", axum_post(add_feed_communities))
        .route(
            "/{id}/communities/{community_id}",
            axum::routing::delete(remove_feed_community),
        )
        .route("/{id}/subscribe", axum_post(subscribe_feed))
        .route("/{id}/unsubscribe", axum_post(unsubscribe_feed))
        .route("/{id}/members", get(feed_members))
        .route("/{id}/join-requests", get(feed_join_requests))
        .route(
            "/{id}/join-requests/{request_id}",
            axum_post(decide_feed_join_request),
        )
        .route("/{id}/notification", axum_post(toggle_feed_notification))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slugify_name() {
        assert_eq!(slugify_name("My Feed"), "my-feed");
        assert_eq!(slugify_name("my_feed"), "my_feed");
        assert_eq!(slugify_name("  Hello World  "), "hello-world");
    }

    #[test]
    fn test_create_feed_request_deserialize() {
        let json = r#"{"title": "Test Feed", "name": "test_feed", "community_ids": [1, 2]}"#;
        let req: CreateFeedRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title, "Test Feed");
        assert_eq!(req.name, "test_feed");
        assert_eq!(req.community_ids, Some(vec![1, 2]));
    }

    #[test]
    fn test_update_feed_request_partial() {
        let json = r#"{"title": "New Title", "public": false}"#;
        let req: UpdateFeedRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title, Some("New Title".to_string()));
        assert_eq!(req.public, Some(false));
        assert!(req.description.is_none());
    }

    #[test]
    fn test_feed_response_serialize() {
        let resp = FeedResponse {
            id: 1,
            title: "Test".to_string(),
            name: "test".to_string(),
            machine_name: None,
            description: None,
            description_html: None,
            nsfw: false,
            nsfl: false,
            public: true,
            is_instance_feed: false,
            show_posts_in_children: false,
            subscriptions_count: 1,
            num_communities: 0,
            parent_feed_id: None,
            user_id: Some(10),
            created_at: None,
            last_edit: None,
            is_local: true,
            subscribed: true,
            subscription_status: "owner".to_string(),
            notify_new_posts: false,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"title\":\"Test\""));
        assert!(json.contains("\"subscription_status\":\"owner\""));
    }
}
