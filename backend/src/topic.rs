//! Topics — hierarchical topic tree (pyfedi `app/topic/` + `admin` topic routes).
//!
//! A Topic groups communities via `community.topic_id`. Topics form a tree
//! via `topic.parent_id`. `/topics` lists the tree; `/topics/:path` resolves
//! a slash-separated `machine_name` path; `/topics/:path/posts` lists posts
//! from the topic's communities (optionally including children).
//! Admin CRUD is restricted to site admins (user_role 'admin').
//! Notification toggle uses `notification_subscription` with notif_type = 2
//! (NOTIF_TOPIC).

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
pub struct ListTopicsQuery {
    /// If true, returns a nested tree. Default true.
    pub tree: Option<bool>,
    pub search: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTopicRequest {
    pub name: String,
    /// URL slug (machine_name). Defaults to a slug of name.
    pub machine_name: Option<String>,
    pub description: Option<String>,
    pub parent_id: Option<Option<i64>>,
    pub show_posts_in_children: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTopicRequest {
    pub name: Option<String>,
    pub machine_name: Option<String>,
    pub description: Option<String>,
    pub parent_id: Option<Option<i64>>,
    pub show_posts_in_children: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct TopicResponse {
    pub id: i64,
    pub name: String,
    pub slug: Option<String>,
    pub machine_name: Option<String>,
    pub description: Option<String>,
    pub parent_id: Option<i64>,
    pub show_posts_in_children: bool,
    pub community_count: i64,
    pub post_count: i64,
    pub created_at: Option<DateTime<Utc>>,
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct TopicNode {
    #[serde(flatten)]
    pub topic: TopicResponse,
    pub children: Vec<TopicNode>,
}

#[derive(Debug, Serialize)]
pub struct TopicListResponse {
    pub topics: Vec<TopicNode>,
    pub total: i64,
}

#[derive(Debug, Serialize)]
pub struct TopicPostsResponse {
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

// ---------------------------------------------------------------------------
// Internal row types
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct TopicRow {
    id: i64,
    name: String,
    slug: Option<String>,
    machine_name: Option<String>,
    description: Option<String>,
    parent_id: Option<i64>,
    show_posts_in_children: Option<bool>,
    community_count: Option<i32>,
    post_count: Option<i32>,
    created_at: Option<DateTime<Utc>>,
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// NOTIF_TOPIC = 2 (pyfedi constants.py)
const NOTIF_TOPIC: i32 = 2;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn slugify(name: &str) -> String {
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
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

async fn topic_row_by_id(pool: &PgPool, topic_id: i64) -> AppResult<TopicRow> {
    sqlx::query_as::<_, TopicRow>(
        r#"
        SELECT id, name, slug, machine_name, description, parent_id,
               show_posts_in_children, community_count, post_count, created_at
        FROM topic
        WHERE id = $1
        "#,
    )
    .bind(topic_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Topic {} not found", topic_id)))
}

async fn topic_row_by_machine_name(pool: &PgPool, machine_name: &str) -> AppResult<TopicRow> {
    let found = sqlx::query_as::<_, TopicRow>(
        r#"
        SELECT id, name, slug, machine_name, description, parent_id,
               show_posts_in_children, community_count, post_count, created_at
        FROM topic
        WHERE LOWER(machine_name) = LOWER($1)
        "#,
    )
    .bind(machine_name)
    .fetch_optional(pool)
    .await?;
    // Fall back to slug (older topics only have a slug)
    let found = match found {
        Some(r) => Some(r),
        None => {
            sqlx::query_as::<_, TopicRow>(
                r#"
                SELECT id, name, slug, machine_name, description, parent_id,
                       show_posts_in_children, community_count, post_count, created_at
                FROM topic
                WHERE LOWER(slug) = LOWER($1)
                "#,
            )
            .bind(machine_name)
            .fetch_optional(pool)
            .await?
        }
    };
    found.ok_or_else(|| AppError::NotFound(format!("Topic '{}' not found", machine_name)))
}

/// Compute the slash-separated path for a topic (walking parent_id chain).
async fn topic_path(pool: &PgPool, row: &TopicRow) -> AppResult<String> {
    let mut segments = vec![row
        .machine_name
        .clone()
        .or_else(|| row.slug.clone())
        .unwrap_or_else(|| row.name.clone())];
    let mut parent_id = row.parent_id;
    while let Some(pid) = parent_id {
        let parent = topic_row_by_id(pool, pid).await?;
        segments.insert(
            0,
            parent
                .machine_name
                .clone()
                .or_else(|| parent.slug.clone())
                .unwrap_or_else(|| parent.name.clone()),
        );
        parent_id = parent.parent_id;
    }
    Ok(segments.join("/"))
}

async fn build_topic_response(pool: &PgPool, row: &TopicRow) -> AppResult<TopicResponse> {
    // Count communities + posts (live counts; fall back to stored counters)
    let community_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM community WHERE topic_id = $1 AND banned = FALSE")
            .bind(row.id)
            .fetch_one(pool)
            .await?;
    let post_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM post p JOIN community c ON c.id = p.community_id \
         WHERE c.topic_id = $1 AND p.deleted = FALSE AND c.banned = FALSE",
    )
    .bind(row.id)
    .fetch_one(pool)
    .await?;
    let path = topic_path(pool, row).await?;
    Ok(TopicResponse {
        id: row.id,
        name: row.name.clone(),
        slug: row.slug.clone(),
        machine_name: row.machine_name.clone(),
        description: row.description.clone(),
        parent_id: row.parent_id,
        show_posts_in_children: row.show_posts_in_children.unwrap_or(false),
        community_count,
        post_count,
        created_at: row.created_at,
        path,
    })
}

/// Recursively gather a topic's id plus all descendant topic ids.
async fn topic_and_child_ids(pool: &PgPool, topic_id: i64) -> AppResult<Vec<i64>> {
    let mut ids = vec![topic_id];
    let children: Vec<i64> = sqlx::query_scalar("SELECT id FROM topic WHERE parent_id = $1")
        .bind(topic_id)
        .fetch_all(pool)
        .await?;
    // Box the recursive future to keep the async fn's size finite.
    let child_ids: Vec<i64> = Box::pin(async move {
        let mut acc = Vec::new();
        for child in children {
            acc.extend(topic_and_child_ids(pool, child).await?);
        }
        Ok::<_, AppError>(acc)
    })
    .await?;
    ids.extend(child_ids);
    Ok(ids)
}

/// The community ids belonging to a topic (optionally including children).
async fn topic_community_ids(
    pool: &PgPool,
    row: &TopicRow,
    include_children: bool,
) -> AppResult<Vec<i64>> {
    let ids = if include_children && row.show_posts_in_children.unwrap_or(false) {
        topic_and_child_ids(pool, row.id).await?
    } else {
        vec![row.id]
    };
    let community_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM community WHERE topic_id = ANY($1) AND banned = FALSE ORDER BY id",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    Ok(community_ids)
}

async fn require_admin(pool: &PgPool, user_id: i64) -> AppResult<()> {
    // One definition, in the lib: ferrisfeed_backend::post::is_admin_or_staff holds upstream's rule (`id == 1` OR the
    // `Admin` role). Nine copies of this question lived in this crate with two
    // different rules, and two of them compared `r.name = 'admin'` case-sensitively
    // while upstream's role is `'Admin'` -- so they could never have matched it.
    if ferrisfeed_backend::post::is_admin_or_staff(pool, user_id).await? {
        return Ok(());
    }
    Err(AppError::Forbidden("Forbidden".to_string()))
}

// ---------------------------------------------------------------------------
// 1. GET /topics — list topic tree (or flat list with ?tree=false)
// ---------------------------------------------------------------------------

pub async fn list_topics(
    State(pool): State<PgPool>,
    Query(params): Query<ListTopicsQuery>,
) -> AppResult<Json<TopicListResponse>> {
    let tree = params.tree.unwrap_or(true);
    let rows: Vec<TopicRow> = if let Some(ref search) = params.search {
        if search.trim().is_empty() {
            sqlx::query_as::<_, TopicRow>(
                r#"
                SELECT id, name, slug, machine_name, description, parent_id,
                       show_posts_in_children, community_count, post_count, created_at
                FROM topic
                ORDER BY name ASC
                "#,
            )
            .fetch_all(&pool)
            .await?
        } else {
            sqlx::query_as::<_, TopicRow>(
                r#"
                SELECT id, name, slug, machine_name, description, parent_id,
                       show_posts_in_children, community_count, post_count, created_at
                FROM topic
                WHERE name ILIKE '%' || $1 || '%' OR machine_name ILIKE '%' || $1 || '%'
                ORDER BY name ASC
                "#,
            )
            .bind(search)
            .fetch_all(&pool)
            .await?
        }
    } else {
        sqlx::query_as::<_, TopicRow>(
            r#"
            SELECT id, name, slug, machine_name, description, parent_id,
                   show_posts_in_children, community_count, post_count, created_at
            FROM topic
            ORDER BY name ASC
            "#,
        )
        .fetch_all(&pool)
        .await?
    };

    if !tree {
        let mut topics = Vec::with_capacity(rows.len());
        for row in &rows {
            topics.push(TopicNode {
                topic: build_topic_response(&pool, row).await?,
                children: vec![],
            });
        }
        return Ok(Json(TopicListResponse {
            total: topics.len() as i64,
            topics,
        }));
    }

    // Build the tree (upstream topic_tree())
    let mut nodes: std::collections::HashMap<i64, TopicNode> = std::collections::HashMap::new();
    for row in &rows {
        let topic = build_topic_response(&pool, row).await?;
        nodes.insert(
            row.id,
            TopicNode {
                topic,
                children: vec![],
            },
        );
    }
    let mut roots: Vec<TopicNode> = Vec::new();
    for row in &rows {
        let node = nodes.remove(&row.id).expect("node present");
        match row.parent_id {
            Some(parent) => {
                if let Some(parent_node) = nodes.get_mut(&parent) {
                    parent_node.children.push(node);
                } else {
                    // parent not in the list (e.g. filtered out) — treat as root
                    roots.push(node);
                }
            }
            None => roots.push(node),
        }
    }
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM topic")
        .fetch_one(&pool)
        .await?;
    Ok(Json(TopicListResponse {
        topics: roots,
        total,
    }))
}

// ---------------------------------------------------------------------------
// 2. GET /topics/:path — get a topic by its machine_name path
// ---------------------------------------------------------------------------

pub async fn get_topic_by_path(
    State(pool): State<PgPool>,
    Path(path): Path<String>,
) -> AppResult<Json<TopicResponse>> {
    let last_segment = path.split('/').next_back().unwrap_or(&path).to_string();
    let row = topic_row_by_machine_name(&pool, &last_segment).await?;
    let resp = build_topic_response(&pool, &row).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 3. GET /topics/:path/posts — posts from the topic's communities
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct TopicPostsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub sort: Option<String>,
}

pub async fn topic_posts(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Path(path): Path<String>,
    Query(params): Query<TopicPostsQuery>,
) -> AppResult<Json<TopicPostsResponse>> {
    let last_segment = path.split('/').next_back().unwrap_or(&path).to_string();
    let row = topic_row_by_machine_name(&pool, &last_segment).await?;
    let community_ids = topic_community_ids(&pool, &row, true).await?;
    if community_ids.is_empty() {
        return Ok(Json(TopicPostsResponse {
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

    // The viewer's bot/reposter settings apply to this listing as they do on
    // the main one: pyfedi filters `show_topic` and the shared
    // `get_deduped_post_ids` helper (`app/utils.py`) that this corresponds to.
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

    let _ = auth;
    Ok(Json(TopicPostsResponse {
        posts: rows,
        total,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// 4. POST /topics — create a topic (admin only)
// ---------------------------------------------------------------------------

pub async fn create_topic(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<CreateTopicRequest>,
) -> AppResult<Json<TopicResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let name = req.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::Validation("Topic name must not be empty".into()));
    }
    let machine_name = req
        .machine_name
        .clone()
        .map(|m| slugify(&m))
        .unwrap_or_else(|| slugify(&name));
    if machine_name.is_empty() {
        return Err(AppError::Validation(
            "Topic machine_name must not be empty".into(),
        ));
    }

    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM topic WHERE machine_name = $1 OR slug = $1)",
    )
    .bind(&machine_name)
    .fetch_one(&pool)
    .await?;
    if exists {
        return Err(AppError::Conflict(format!(
            "A topic with machine_name '{}' already exists",
            machine_name
        )));
    }

    let parent_id: Option<i64> = req.parent_id.flatten();
    if let Some(pid) = parent_id {
        topic_row_by_id(&pool, pid).await?;
    }

    let row = sqlx::query_as::<_, TopicRow>(
        r#"
        INSERT INTO topic (name, slug, machine_name, description, parent_id, show_posts_in_children, community_count, post_count, created_at)
        VALUES ($1, $2, $2, $3, $4, $5, 0, 0, NOW())
        RETURNING id, name, slug, machine_name, description, parent_id,
                  show_posts_in_children, community_count, post_count, created_at
        "#,
    )
    .bind(&name)
    .bind(&machine_name)
    .bind(&req.description)
    .bind(parent_id)
    .bind(req.show_posts_in_children.unwrap_or(false))
    .fetch_one(&pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db_err) => {
            if db_err.constraint().map(|c| c.contains("unique")).unwrap_or(false) {
                AppError::Conflict(format!(
                    "A topic with machine_name '{}' already exists",
                    machine_name
                ))
            } else {
                AppError::Database(e)
            }
        }
        _ => AppError::Database(e),
    })?;

    let resp = build_topic_response(&pool, &row).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 5. PUT /topics/:id — edit a topic (admin only)
// ---------------------------------------------------------------------------

pub async fn edit_topic(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(topic_id): Path<i64>,
    Json(req): Json<UpdateTopicRequest>,
) -> AppResult<Json<TopicResponse>> {
    require_admin(&pool, auth.user_id).await?;
    let row = topic_row_by_id(&pool, topic_id).await?;

    let new_machine_name = match &req.machine_name {
        Some(m) => {
            let m = slugify(m);
            let conflict = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM topic WHERE (machine_name = $1 OR slug = $1) AND id <> $2)",
            )
            .bind(&m)
            .bind(topic_id)
            .fetch_one(&pool)
            .await?;
            if conflict {
                return Err(AppError::Conflict(format!(
                    "A topic with machine_name '{}' already exists",
                    m
                )));
            }
            Some(m)
        }
        None => row.machine_name.clone(),
    };

    let parent_id: Option<i64> = req.parent_id.unwrap_or(row.parent_id);
    if parent_id == Some(topic_id) {
        return Err(AppError::Validation(
            "A topic cannot be its own parent".into(),
        ));
    }
    if let Some(pid) = parent_id {
        topic_row_by_id(&pool, pid).await?;
    }

    sqlx::query(
        r#"
        UPDATE topic SET
            name = COALESCE($2, name),
            machine_name = $3,
            slug = $3,
            description = COALESCE($4, description),
            parent_id = $5,
            show_posts_in_children = COALESCE($6, show_posts_in_children)
        WHERE id = $1
        "#,
    )
    .bind(topic_id)
    .bind(&req.name)
    .bind(&new_machine_name)
    .bind(&req.description)
    .bind(parent_id)
    .bind(req.show_posts_in_children)
    .execute(&pool)
    .await?;

    let full = topic_row_by_id(&pool, topic_id).await?;
    let resp = build_topic_response(&pool, &full).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 6. DELETE /topics/:id — delete a topic (admin only; only if no communities)
// ---------------------------------------------------------------------------

pub async fn delete_topic(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(topic_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;
    let row = topic_row_by_id(&pool, topic_id).await?;

    let community_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM community WHERE topic_id = $1")
            .bind(topic_id)
            .fetch_one(&pool)
            .await?;
    if community_count > 0 {
        return Err(AppError::Conflict(
            "Cannot delete a topic that still has communities assigned".into(),
        ));
    }
    // Reassign child topics to this topic's parent
    sqlx::query("UPDATE topic SET parent_id = $1 WHERE parent_id = $2")
        .bind(row.parent_id)
        .bind(topic_id)
        .execute(&pool)
        .await?;
    sqlx::query("DELETE FROM notification_subscription WHERE topic_id = $1")
        .bind(topic_id)
        .execute(&pool)
        .await?;
    let deleted = sqlx::query("DELETE FROM topic WHERE id = $1")
        .bind(topic_id)
        .execute(&pool)
        .await?
        .rows_affected();
    if deleted == 0 {
        return Err(AppError::NotFound(format!("Topic {} not found", topic_id)));
    }
    Ok(Json(SuccessResponse {
        success: true,
        message: "Topic deleted".into(),
    }))
}

// ---------------------------------------------------------------------------
// 7. POST /topics/:id/notification — toggle topic notifications
// ---------------------------------------------------------------------------

pub async fn toggle_topic_notification(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(topic_id): Path<i64>,
) -> AppResult<Json<ToggleResponse>> {
    topic_row_by_id(&pool, topic_id).await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM notification_subscription WHERE user_id = $1 AND topic_id = $2 AND notif_type = $3)",
    )
    .bind(auth.user_id)
    .bind(topic_id)
    .bind(NOTIF_TOPIC)
    .fetch_one(&pool)
    .await?;

    if exists {
        sqlx::query(
            "DELETE FROM notification_subscription WHERE user_id = $1 AND topic_id = $2 AND notif_type = $3",
        )
        .bind(auth.user_id)
        .bind(topic_id)
        .bind(NOTIF_TOPIC)
        .execute(&pool)
        .await?;
        Ok(Json(ToggleResponse { enabled: false }))
    } else {
        sqlx::query(
            r#"
            INSERT INTO notification_subscription (user_id, topic_id, notif_type)
            VALUES ($1, $2, $3)
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(auth.user_id)
        .bind(topic_id)
        .bind(NOTIF_TOPIC)
        .execute(&pool)
        .await?;
        Ok(Json(ToggleResponse { enabled: true }))
    }
}

// ---------------------------------------------------------------------------
// 8. POST /topics/:path/submit — communities eligible for submitting a post
//    to this topic (upstream `topic_create_post`). Returns the topic's
//    communities (plus child-topic communities when show_posts_in_children).
// ---------------------------------------------------------------------------

pub async fn topic_submit_communities(
    State(pool): State<PgPool>,
    Path(path): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let last_segment = path.split('/').next_back().unwrap_or(&path).to_string();
    let row = topic_row_by_machine_name(&pool, &last_segment).await?;

    let own = sqlx::query_as::<_, (i64, String, Option<String>)>(
        "SELECT id, name, title FROM community WHERE topic_id = $1 AND banned = FALSE ORDER BY title ASC",
    )
    .bind(row.id)
    .fetch_all(&pool)
    .await?;

    let mut child_communities: Vec<(i64, String, Option<String>)> = Vec::new();
    if row.show_posts_in_children.unwrap_or(false) {
        let child_ids = topic_and_child_ids(&pool, row.id).await?;
        child_communities = sqlx::query_as::<_, (i64, String, Option<String>)>(
            "SELECT id, name, title FROM community WHERE topic_id = ANY($1) AND banned = FALSE ORDER BY title ASC",
        )
        .bind(&child_ids)
        .fetch_all(&pool)
        .await?;
    }

    let own_json: Vec<serde_json::Value> = own
        .into_iter()
        .map(|(id, name, title)| serde_json::json!({"community_id": id, "name": name, "title": title}))
        .collect();
    let child_json: Vec<serde_json::Value> = child_communities
        .into_iter()
        .map(|(id, name, title)| serde_json::json!({"community_id": id, "name": name, "title": title}))
        .collect();

    Ok(Json(serde_json::json!({
        "topic_id": row.id,
        "topic": row.name,
        "communities": own_json,
        "child_communities": child_json,
    })))
}

// ---------------------------------------------------------------------------
// Router builder — call from main.rs (register under /api/topics)
// ---------------------------------------------------------------------------

pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post, put};

    axum::Router::new()
        .route("/", get(list_topics))
        .route("/", axum_post(create_topic))
        // path-based routes must be declared BEFORE the {id} single-segment
        // routes (Axum rejects a later wildcard/param overlap; bare {path}
        // also conflicts with {id}, so the path lookup lives under /by-path).
        .route("/by-path/{path}", get(get_topic_by_path))
        .route("/{path}/posts", get(topic_posts))
        .route("/{path}/submit", get(topic_submit_communities))
        .route("/{id}/notification", axum_post(toggle_topic_notification))
        .route("/{id}", put(edit_topic))
        .route("/{id}", axum::routing::delete(delete_topic))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slugify() {
        assert_eq!(slugify("Science & Technology"), "science-technology");
        assert_eq!(slugify("Programming"), "programming");
    }

    #[test]
    fn test_create_topic_request_deserialize() {
        let json = r#"{"name": "Science", "machine_name": "science"}"#;
        let req: CreateTopicRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.name, "Science");
        assert_eq!(req.machine_name, Some("science".to_string()));
        assert_eq!(req.parent_id, None);
    }

    #[test]
    fn test_update_topic_request_partial() {
        let json = r#"{"name": "New Name"}"#;
        let req: UpdateTopicRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.name, Some("New Name".to_string()));
        assert!(req.description.is_none());
    }

    #[test]
    fn test_topic_response_serialize() {
        let resp = TopicResponse {
            id: 1,
            name: "Science".to_string(),
            slug: Some("science".to_string()),
            machine_name: Some("science".to_string()),
            description: None,
            parent_id: None,
            show_posts_in_children: true,
            community_count: 3,
            post_count: 42,
            created_at: None,
            path: "science".to_string(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"name\":\"Science\""));
        assert!(json.contains("\"post_count\":42"));
    }
}
