//! /api/alpha — Post + Upload + Admin (pyfedi parity).
//!
//! Mirrors pyfedi's `app/api/alpha/routes.py` for the post_bp, upload_bp and
//! admin_bp blueprints. All routes are nested under `/api/alpha` (wired by
//! main.rs on merge). Private messages live in `crate::private_message`.
//!
//! Reuses post.rs semantics (fetch_post/create/edit/delete/lock/feature/hide/
//! bookmark) but implements handlers inline with sqlx since the existing
//! handlers are axum extractor functions, not plain library calls.
//!
//! ## Routes
//! Post (23): GET /post/list, GET /post/list2, GET /post?id=, GET /post/replies,
//!   GET /post/site_metadata, POST /post/like, PUT /post/save,
//!   PUT /post/subscribe, POST /post, PUT /post, POST /post/delete,
//!   POST /post/report, GET /post/report/list, PUT /post/report/resolve,
//!   POST /post/lock, POST /post/hide, POST /post/feature, POST /post/remove,
//!   POST /post/mark_as_read, GET /post/like/list, POST /post/assign_flair,
//!   POST /post/poll_vote
//! Upload (4): POST /upload/image, POST /upload/community_image,
//!   POST /upload/user_image, POST /image/delete
//! Admin (2): GET /admin/registration_application/list,
//!   PUT /admin/registration_application/approve
//! Stubs: admin add/purge endpoints -> 400 not_yet_implemented.

use axum::{
    extract::{Multipart, Path, Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgPool, Row};
use std::collections::HashMap;

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct ListPostsQuery {
    page: Option<i64>,
    max: Option<i64>,
    sort: Option<String>,
    community_id: Option<i64>,
    community_name: Option<String>,
    user_id: Option<i64>,
    user_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GetPostQuery {
    id: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct GetPostRepliesQuery {
    id: Option<i64>,
    page: Option<i64>,
    max: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct SiteMetadataQuery {
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LikePostRequest {
    post_id: i64,
    score: i32,
}

/// pyfedi `VotePostRequest` (app/api/alpha/schema.py, v1.9.8):
/// required `post_id`, optional `private` (do not federate the vote) and
/// `emoji` (a vote label stored on the vote row). Both optionals are accepted
/// here; `emoji` is stored in `post_vote.emoji` (migration 022).
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct VotePostBody {
    post_id: i64,
    private: Option<bool>,
    emoji: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SavePostRequest {
    post_id: i64,
    save: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct SubscribePostRequest {
    post_id: i64,
}

#[derive(Debug, Deserialize)]
struct CreatePostRequest {
    community_id: i64,
    title: String,
    body: Option<String>,
    url: Option<String>,
    nsfw: Option<bool>,
    nsfw_like: Option<bool>,
    ai_generated: Option<bool>,
    language_id: Option<i64>,
    flair_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct EditPostRequest {
    post_id: i64,
    title: Option<String>,
    body: Option<String>,
    url: Option<String>,
    nsfw: Option<bool>,
    nsfw_like: Option<bool>,
    ai_generated: Option<bool>,
    language_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct DeletePostRequest {
    post_id: i64,
}

#[derive(Debug, Deserialize)]
struct ReportPostRequest {
    post_id: i64,
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResolveReportRequest {
    report_id: i64,
    resolved: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct PostIdRequest {
    post_id: i64,
}

#[derive(Debug, Deserialize)]
struct MarkAsReadRequest {
    post_id: Option<i64>,
    post_ids: Option<Vec<i64>>,
    /// pyfedi takes the direction from the caller (`mark_post_read(post_ids, read, user_id)`,
    /// app/api/alpha/utils/post.py:1877). Absent means "mark read", which is what a client
    /// that has never sent the field expects.
    read: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct AssignFlairRequest {
    post_id: i64,
    flair_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct PollVoteRequest {
    post_id: i64,
    /// Upstream's alpha field name (`data['choice_id']`, app/api/alpha/utils/post.py:1950).
    choice_id: i64,
}

#[derive(Debug, Deserialize)]
struct RegistrationApproveRequest {
    id: i64,
    approve: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct RegistrationListQuery {
    page: Option<i64>,
    max: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct UploadResponse {
    url: String,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Minimal comment view for post replies tree (pyfedi GetPostRepliesResponse).
async fn comment_view(pool: &PgPool, comment_id: i64) -> AppResult<serde_json::Value> {
    use sqlx::Row;
    let row = sqlx::query(
        r#"
        SELECT pr.id, pr.post_id, pr.user_id, pr.parent_id, pr.body,
               pr.body_html, pr.created_at, pr.edited_at, pr.deleted,
               pr.distinguished, pr.answer, pr.score, pr.up_votes, pr.down_votes,
               u.user_name AS creator_username, u.title AS creator_title,
               u.instance_id AS creator_instance_id
        FROM post_reply pr
        LEFT JOIN "user" u ON u.id = pr.user_id
        WHERE pr.id = $1
        "#,
    )
    .bind(comment_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Comment {} not found", comment_id)))?;
    let comment = json!({
        "id": row.get::<i64, _>("id"),
        "post_id": row.get::<i64, _>("post_id"),
        "user_id": row.get::<Option<i64>, _>("user_id"),
        "parent_id": row.get::<Option<i64>, _>("parent_id"),
        "body": row.get::<Option<String>, _>("body"),
        "body_html": row.get::<Option<String>, _>("body_html"),
        "created_at": row.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
        "edited_at": row.get::<Option<DateTime<Utc>>, _>("edited_at").map(|d| d.to_rfc3339()),
        "deleted": row.get::<bool, _>("deleted"),
        "distinguished": row.get::<Option<bool>, _>("distinguished").unwrap_or(false),
        "answer": row.get::<Option<bool>, _>("answer").unwrap_or(false),
        "score": row.get::<Option<i64>, _>("score").unwrap_or(0),
        "up_votes": row.get::<Option<i64>, _>("up_votes").unwrap_or(0),
        "down_votes": row.get::<Option<i64>, _>("down_votes").unwrap_or(0),
        "creator": json!({
            "id": row.get::<Option<i64>, _>("user_id"),
            "user_name": row.get::<Option<String>, _>("creator_username"),
            "title": row.get::<Option<String>, _>("creator_title"),
        }),
    });
    Ok(comment)
}

/// Build a post JSON object from a post row (pyfedi GetPostResponse shape).
pub(crate) fn post_json(r: &sqlx::postgres::PgRow) -> serde_json::Value {
    use sqlx::Row;
    let id: i64 = r.get("id");
    let community_id: Option<i64> = r.get("community_id");
    let community_name: Option<String> = r.get("community_name");
    let user_id: Option<i64> = r.get("user_id");
    let author_username: Option<String> = r.get("author_username");
    let community = json!({
        "id": community_id,
        "name": community_name,
    });
    let creator = json!({
        "id": user_id,
        "user_name": author_username,
    });
    json!({
        "id": id,
        "title": r.get::<Option<String>, _>("title"),
        "body": r.get::<Option<String>, _>("body"),
        "body_html": r.get::<Option<String>, _>("body_html"),
        "url": r.get::<Option<String>, _>("url"),
        "slug": r.get::<Option<String>, _>("slug"),
        "community_id": community_id,
        "community": community,
        "creator_id": user_id,
        "creator": creator,
        "created_at": r.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
        "posted_at": r.get::<Option<DateTime<Utc>>, _>("posted_at")
            .map(|d| d.to_rfc3339()),
        "edited_at": r.get::<Option<DateTime<Utc>>, _>("edited_at")
            .map(|d| d.to_rfc3339()),
        "score": r.get::<Option<i32>, _>("score").unwrap_or(0),
        "up_votes": r.get::<Option<i32>, _>("up_votes").unwrap_or(0),
        "down_votes": r.get::<Option<i32>, _>("down_votes").unwrap_or(0),
        "reply_count": r.get::<Option<i32>, _>("reply_count").unwrap_or(0),
        "comments_enabled": r.get::<Option<bool>, _>("comments_enabled").unwrap_or(true),
        "nsfw": r.get::<Option<bool>, _>("nsfw").unwrap_or(false),
        "nsfl": r.get::<Option<bool>, _>("nsfl").unwrap_or(false),
        "sticky": r.get::<Option<bool>, _>("sticky").unwrap_or(false),
        "instance_sticky": r.get::<Option<bool>, _>("instance_sticky").unwrap_or(false),
        "deleted": r.get::<Option<bool>, _>("deleted").unwrap_or(false),
        "ai_generated": r.get::<Option<bool>, _>("ai_generated").unwrap_or(false),
        // Bot / reposter provenance. pyfedi's API exposes the coarse
        // `show_bot_accounts` / `show_reposter_accounts` booleans on the site
        // view instead; the per-post flag is what a client needs to implement
        // the Blur and Transparent settings, which are presentation, not
        // filtering (see post::viewer_visibility).
        "from_bot": r.get::<Option<bool>, _>("from_bot").unwrap_or(false),
        "from_reposter": r.get::<Option<bool>, _>("from_reposter").unwrap_or(false),
        "post_type": r.get::<Option<String>, _>("type"),
        // The post's hashtags. `POST /api/tags` could attach these and nothing
        // read them back: the write path existed with no reader on either
        // surface, so a tag was invisible the moment it was applied.
        "tags": r.try_get::<Vec<String>, _>("tags").unwrap_or_default(),
    })
}

/// Fetch a post row by id (deleted posts still returned for mod views).
pub(crate) async fn fetch_post_row(pool: &PgPool, post_id: i64) -> AppResult<sqlx::postgres::PgRow> {
    use sqlx::Row;
    let row = sqlx::query(
        r#"
        SELECT p.id, p.title, p.body, p.body_html, p.url, p.slug,
               p.community_id, c.name AS community_name,
               p.user_id, u.user_name AS author_username,
               p.created_at, p.posted_at, p.edited_at,
               p.score, p.up_votes, p.down_votes, p.reply_count,
               p.comments_enabled, p.nsfw, p.nsfl, p.sticky,
               p.instance_sticky, p.deleted, p.ai_generated,
               p.from_bot, p.from_reposter, p.type,
               COALESCE((SELECT array_agg(t.name ORDER BY t.name)
                         FROM post_tag pt JOIN tag t ON t.id = pt.tag_id
                         WHERE pt.post_id = p.id), ARRAY[]::text[]) AS tags
        FROM post p
        LEFT JOIN community c ON c.id = p.community_id
        LEFT JOIN "user" u ON u.id = p.user_id
        WHERE p.id = $1
        "#,
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Post {} not found", post_id)))?;
    Ok(row)
}

async fn require_admin_user(pool: &PgPool, user_id: i64) -> AppResult<()> {
    // One definition, in the lib: piefed_backend::post::is_admin_or_staff holds upstream's rule (`id == 1` OR the
    // `Admin` role). Nine copies of this question lived in this crate with two
    // different rules, and two of them compared `r.name = 'admin'` case-sensitively
    // while upstream's role is `'Admin'` -- so they could never have matched it.
    if piefed_backend::post::is_admin_or_staff(pool, user_id).await? {
        return Ok(());
    }
    Err(AppError::Forbidden("Forbidden".to_string()))
}

// ---------------------------------------------------------------------------
// Post routes
// ---------------------------------------------------------------------------

async fn post_list(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(q): Query<ListPostsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let page = q.page.unwrap_or(1).max(1);
    let max = q.max.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * max;
    let mut where_clauses: Vec<String> = Vec::new();
    let mut idx = 0usize;

    // Viewer-dependent filtering. pyfedi does exactly this in
    // `app/api/alpha/utils/post.py`: `ignore_bots == 1` drops bot posts and
    // `ignore_reposters == 1` drops reposts. These clauses carry no binds, so
    // they can be appended without touching `idx`.
    let visibility =
        crate::post::viewer_visibility(&pool, auth.0.as_ref().map(|u| u.user_id)).await?;

    let mut query = String::from(
        "SELECT p.id, p.title, p.body, p.body_html, p.url, p.slug, \
         p.community_id, c.name AS community_name, p.user_id, \
         u.user_name AS author_username, p.created_at, p.posted_at, p.edited_at, \
         p.score, p.up_votes, p.down_votes, p.reply_count, p.comments_enabled, \
         p.nsfw, p.nsfl, p.sticky, p.instance_sticky, p.deleted, p.ai_generated, \
         p.from_bot, p.from_reposter, p.type \
         FROM post p \
         LEFT JOIN community c ON c.id = p.community_id \
         LEFT JOIN \"user\" u ON u.id = p.user_id \
         WHERE p.deleted = FALSE",
    );
    if let Some(cid) = q.community_id {
        idx += 1;
        where_clauses.push(format!(" AND p.community_id = ${}", idx));
        let _ = cid;
    }
    if let Some(ref name) = q.community_name {
        idx += 1;
        where_clauses.push(format!(" AND c.name = ${}", idx));
        let _ = name;
    }
    if let Some(uid) = q.user_id {
        idx += 1;
        where_clauses.push(format!(" AND p.user_id = ${}", idx));
        let _ = uid;
    }
    if let Some(ref uname) = q.user_name {
        idx += 1;
        where_clauses.push(format!(" AND u.user_name = ${}", idx));
        let _ = uname;
    }
    for w in visibility.predicates() {
        where_clauses.push(format!(" {}", w));
    }
    for w in where_clauses {
        query.push_str(&w);
    }
    query.push_str(" ORDER BY p.posted_at DESC LIMIT $");
    idx += 1;
    query.push_str(&idx.to_string());
    query.push_str(" OFFSET $");
    idx += 1;
    query.push_str(&idx.to_string());

    let mut q2 = sqlx::query(&query);
    if let Some(cid) = q.community_id {
        q2 = q2.bind(cid);
    }
    if let Some(ref name) = q.community_name {
        q2 = q2.bind(name);
    }
    if let Some(uid) = q.user_id {
        q2 = q2.bind(uid);
    }
    if let Some(ref uname) = q.user_name {
        q2 = q2.bind(uname);
    }
    q2 = q2.bind(max).bind(offset);

    let rows = q2.fetch_all(&pool).await?;
    let posts: Vec<serde_json::Value> = rows.iter().map(post_json).collect();
    let next_page = if posts.len() as i64 == max {
        Some(page + 1)
    } else {
        None
    };
    Ok(Json(json!({ "posts": posts, "next_page": next_page })))
}

async fn post_list2(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(q): Query<ListPostsQuery>,
) -> AppResult<Json<serde_json::Value>> {
    // Same shape as list; kept for full path parity.
    post_list(State(pool), auth, Query(q)).await
}

async fn get_post(
    State(pool): State<PgPool>,
    Query(q): Query<GetPostQuery>,
    auth: OptionalAuthUser,
) -> AppResult<Json<serde_json::Value>> {
    let post_id =
        q.id.ok_or_else(|| AppError::Validation("id required".into()))?;
    let _viewer = auth.0.map(|a| a.user_id);
    let row = fetch_post_row(&pool, post_id).await?;
    let pv = post_json(&row);
    Ok(Json(json!({ "post_view": pv })))
}

async fn post_replies(
    State(pool): State<PgPool>,
    Query(q): Query<GetPostRepliesQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id =
        q.id.ok_or_else(|| AppError::Validation("id required".into()))?;
    let page = q.page.unwrap_or(1).max(1);
    let max = q.max.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * max;

    // Top-level comments (parent_id NULL)
    let top: Vec<(i64,)> = sqlx::query_as(
        "SELECT id FROM post_reply WHERE post_id = $1 AND parent_id IS NULL AND deleted = FALSE ORDER BY created_at ASC LIMIT $2 OFFSET $3",
    )
    .bind(post_id)
    .bind(max)
    .bind(offset)
    .fetch_all(&pool)
    .await?;

    let mut tree: Vec<serde_json::Value> = Vec::new();
    for (cid,) in &top {
        let comment = comment_view(&pool, *cid).await?;
        // children
        let children = sqlx::query_as::<_, (i64,)>(
            "SELECT id FROM post_reply WHERE parent_id = $1 AND deleted = FALSE ORDER BY created_at ASC",
        )
        .bind(cid)
        .fetch_all(&pool)
        .await?;
        let mut child_arr: Vec<serde_json::Value> = Vec::new();
        for (child_id,) in children {
            if let Ok(cv) = comment_view(&pool, child_id).await {
                child_arr.push(cv);
            }
        }
        tree.push(json!({
            "comment": comment,
            "replies": child_arr,
        }));
    }
    let next_page = if top.len() as i64 == max {
        Some(page + 1)
    } else {
        None
    };
    Ok(Json(json!({ "replies": tree, "next_page": next_page })))
}

async fn post_site_metadata(
    State(_pool): State<PgPool>,
    Query(q): Query<SiteMetadataQuery>,
) -> AppResult<Json<serde_json::Value>> {
    // pyfedi returns site metadata for a URL. Port does no link-preview
    // fetching; return empty metadata object (parity shape).
    let _url = q.url;
    Ok(Json(json!({ "metadata": {} })))
}

async fn post_like(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<LikePostRequest>,
) -> AppResult<Json<serde_json::Value>> {
    use sqlx::Row;
    let post_id = body.post_id;
    let score = body.score;
    // Ensure post exists
    fetch_post_row(&pool, post_id).await?;
    let existing: Option<(i64, i32)> =
        sqlx::query_as("SELECT id, value FROM post_vote WHERE user_id = $1 AND post_id = $2")
            .bind(auth.user_id)
            .bind(post_id)
            .fetch_optional(&pool)
            .await?;
    if score == 0 {
        // revert: delete vote
        sqlx::query("DELETE FROM post_vote WHERE user_id = $1 AND post_id = $2")
            .bind(auth.user_id)
            .bind(post_id)
            .execute(&pool)
            .await?;
        sqlx::query(
            "UPDATE post SET score = GREATEST(0, score - $1), up_votes = GREATEST(0, up_votes - CASE WHEN $1 > 0 THEN 1 ELSE 0 END), down_votes = GREATEST(0, down_votes - CASE WHEN $1 < 0 THEN 1 ELSE 0 END) WHERE id = $2",
        )
        .bind(existing.map(|e| e.1).unwrap_or(0))
        .bind(post_id)
        .execute(&pool)
        .await?;
    } else if let Some((vid, old)) = existing {
        if old != score {
            sqlx::query("UPDATE post_vote SET value = $1 WHERE id = $2")
                .bind(score)
                .bind(vid)
                .execute(&pool)
                .await?;
            // adjust score by delta
            let delta = score - old;
            sqlx::query(
                "UPDATE post SET score = GREATEST(0, score + $1), up_votes = GREATEST(0, up_votes + CASE WHEN $1 > 0 THEN 1 ELSE 0 END), down_votes = GREATEST(0, down_votes + CASE WHEN $1 < 0 THEN 1 ELSE 0 END) WHERE id = $2",
            )
            .bind(delta)
            .bind(post_id)
            .execute(&pool)
            .await?;
        }
    } else {
        sqlx::query("INSERT INTO post_vote (user_id, post_id, value) VALUES ($1, $2, $3)")
            .bind(auth.user_id)
            .bind(post_id)
            .bind(score)
            .execute(&pool)
            .await?;
        sqlx::query(
            "UPDATE post SET score = GREATEST(0, score + $1), up_votes = up_votes + CASE WHEN $1 > 0 THEN 1 ELSE 0 END, down_votes = down_votes + CASE WHEN $1 < 0 THEN 1 ELSE 0 END WHERE id = $2",
        )
        .bind(score)
        .bind(post_id)
        .execute(&pool)
        .await?;
    }
    let row = fetch_post_row(&pool, post_id).await?;
    Ok(Json(json!({ "post_view": post_json(&row) })))
}

/// pyfedi `post_post_vote(auth, data, direction)` (app/api/alpha/utils/post.py):
/// "Unlike post_post_like(), repeating the same vote leaves it in place instead
/// of removing it."  The Postgres advisory xact lock on the (post, user) pair is
/// the same exclusion upstream gets from
/// `redis_client.lock(f"lock:api_vote:post:{post_id}:{user.id}")` — two
/// concurrent double-taps cannot both read "no vote" and then flip each other.
async fn post_vote_direction(
    pool: &PgPool,
    user_id: i64,
    post_id: i64,
    direction: i32,
    emoji: Option<&str>,
) -> AppResult<Json<serde_json::Value>> {
    let community_id: Option<i64> =
        sqlx::query_scalar("SELECT community_id FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_optional(pool)
            .await?;
    let Some(community_id) = community_id else {
        return Err(AppError::NotFound("post not found".into()));
    };

    // Upstream `vote_for_post` returns the unchanged user id when
    // `can_downvote` is false — the request is still a 200 with the post view.
    if direction < 0
        && matches!(
            crate::voting::check_downvote_allowed(pool, user_id, community_id).await,
            Err(AppError::Forbidden(_))
        )
    {
        let row = fetch_post_row(pool, post_id).await?;
        return Ok(Json(json!({ "post_view": post_json(&row) })));
    }

    let mut tx = pool.begin().await?;
    let lock_key = format!("api_vote:post:{}:{}", post_id, user_id);
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(&lock_key)
        .execute(&mut *tx)
        .await?;

    let existing: Option<(i32, Option<String>)> = sqlx::query_as(
        "SELECT value, emoji FROM post_vote WHERE user_id = $1 AND post_id = $2 FOR UPDATE",
    )
    .bind(user_id)
    .bind(post_id)
    .fetch_optional(&mut *tx)
    .await?;
    let old = existing.as_ref().map(|e| e.0).unwrap_or(0);
    let already_voted = (direction > 0 && old > 0) || (direction < 0 && old < 0);

    if already_voted {
        // Repeat in the same direction: leave it in place.  An emoji argument
        // still updates the row's label (upstream `if emoji or not already_voted`).
        if emoji.is_some() {
            sqlx::query("UPDATE post_vote SET emoji = $1 WHERE user_id = $2 AND post_id = $3")
                .bind(emoji)
                .bind(user_id)
                .bind(post_id)
                .execute(&mut *tx)
                .await?;
        }
    } else {
        if existing.is_some() {
            sqlx::query(
                "UPDATE post_vote SET value = $1, emoji = $2 WHERE user_id = $3 AND post_id = $4",
            )
            .bind(direction)
            .bind(emoji)
            .bind(user_id)
            .bind(post_id)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                "INSERT INTO post_vote (user_id, post_id, value, emoji) VALUES ($1, $2, $3, $4)",
            )
            .bind(user_id)
            .bind(post_id)
            .bind(direction)
            .bind(emoji)
            .execute(&mut *tx)
            .await?;
        }
        // Flip-aware counters: old vote leaves the tally, new vote joins it.
        sqlx::query(
            r#"
            UPDATE post SET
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
        .bind(post_id)
        .bind(old)
        .bind(direction)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let row = fetch_post_row(pool, post_id).await?;
    Ok(Json(json!({ "post_view": post_json(&row) })))
}

async fn post_upvote(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<VotePostBody>,
) -> AppResult<Json<serde_json::Value>> {
    post_vote_direction(
        &pool,
        auth.user_id,
        body.post_id,
        1,
        body.emoji.as_deref(),
    )
    .await
}

async fn post_downvote(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<VotePostBody>,
) -> AppResult<Json<serde_json::Value>> {
    post_vote_direction(
        &pool,
        auth.user_id,
        body.post_id,
        -1,
        body.emoji.as_deref(),
    )
    .await
}

async fn post_save(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<SavePostRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id = body.post_id;
    fetch_post_row(&pool, post_id).await?;
    let exists: Option<(i64,)> =
        sqlx::query_as("SELECT post_id FROM post_bookmark WHERE user_id = $1 AND post_id = $2")
            .bind(auth.user_id)
            .bind(post_id)
            .fetch_optional(&pool)
            .await?;
    let save = body.save.unwrap_or(exists.is_none());
    if save {
        if exists.is_none() {
            sqlx::query("INSERT INTO post_bookmark (user_id, post_id) VALUES ($1, $2)")
                .bind(auth.user_id)
                .bind(post_id)
                .execute(&pool)
                .await?;
        }
    } else if exists.is_some() {
        sqlx::query("DELETE FROM post_bookmark WHERE user_id = $1 AND post_id = $2")
            .bind(auth.user_id)
            .bind(post_id)
            .execute(&pool)
            .await?;
    }
    let row = fetch_post_row(&pool, post_id).await?;
    Ok(Json(json!({ "post_view": post_json(&row) })))
}

async fn post_subscribe(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<SubscribePostRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id = body.post_id;
    fetch_post_row(&pool, post_id).await?;
    // The subscription row lives in `notification_subscription` with `notif_type = 3`
    // (NOTIF_POST: "new top-level comments on a post I am subscribed to",
    // app/constants.py:57). `post_notification_subscription` was never a table here, so
    // this endpoint failed against the real database on every call.
    let exists: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM notification_subscription
          WHERE user_id = $1 AND post_id = $2 AND notif_type = 3",
    )
    .bind(auth.user_id)
    .bind(post_id)
    .fetch_optional(&pool)
    .await?;
    if exists.is_some() {
        sqlx::query(
            "DELETE FROM notification_subscription
              WHERE user_id = $1 AND post_id = $2 AND notif_type = 3",
        )
        .bind(auth.user_id)
        .bind(post_id)
        .execute(&pool)
        .await?;
    } else {
        sqlx::query(
            "INSERT INTO notification_subscription (user_id, post_id, notif_type)
             VALUES ($1, $2, 3)",
        )
        .bind(auth.user_id)
        .bind(post_id)
        .execute(&pool)
        .await?;
    }
    let row = fetch_post_row(&pool, post_id).await?;
    Ok(Json(json!({ "post_view": post_json(&row) })))
}

async fn create_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<CreatePostRequest>,
) -> AppResult<Json<serde_json::Value>> {
    use sqlx::Row;
    // Verify community exists
    let comm: Option<(i64,)> = sqlx::query_as("SELECT id FROM community WHERE id = $1")
        .bind(body.community_id)
        .fetch_optional(&pool)
        .await?;
    if comm.is_none() {
        return Err(AppError::NotFound("Community not found".into()));
    }
    let row = sqlx::query(
        r#"
        INSERT INTO post (community_id, user_id, title, body, body_html, url, nsfw, nsfl, ai_generated, deleted, created_at, posted_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, FALSE, NOW(), NOW())
        RETURNING id
        "#,
    )
    .bind(body.community_id)
    .bind(auth.user_id)
    .bind(&body.title)
    .bind(&body.body)
    .bind(crate::markdown::to_html_opt(body.body.as_deref()))
    .bind(&body.url)
    .bind(body.nsfw.unwrap_or(false))
    .bind(body.nsfw_like.unwrap_or(false))
    .bind(body.ai_generated.unwrap_or(false))
    .fetch_one(&pool)
    .await?;
    let post_id: i64 = row.get("id");
    crate::site_activity::mark_site_active();
    let row2 = fetch_post_row(&pool, post_id).await?;
    Ok(Json(json!({ "post_view": post_json(&row2) })))
}

async fn edit_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<EditPostRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id = body.post_id;
    let row = fetch_post_row(&pool, post_id).await?;
    let owner: Option<i64> = row.get("user_id");
    if owner != Some(auth.user_id) {
        return Err(AppError::Forbidden("Not your post".into()));
    }
    let mut sets: Vec<String> = vec![];
    let mut idx = 1usize;
    if body.title.is_some() {
        idx += 1;
        sets.push(format!("title = ${}", idx));
    }
    if body.body.is_some() {
        idx += 1;
        sets.push(format!("body = ${}", idx));
        idx += 1;
        sets.push(format!("body_html = ${}", idx));
    }
    if body.url.is_some() {
        idx += 1;
        sets.push(format!("url = ${}", idx));
    }
    if body.nsfw.is_some() {
        idx += 1;
        sets.push(format!("nsfw = ${}", idx));
    }
    if body.nsfw_like.is_some() {
        idx += 1;
        sets.push(format!("nsfl = ${}", idx));
    }
    if body.ai_generated.is_some() {
        idx += 1;
        sets.push(format!("ai_generated = ${}", idx));
    }
    sets.push(format!("edited_at = NOW()"));
    let sql = format!("UPDATE post SET {} WHERE id = $1", sets.join(", "));
    let mut q = sqlx::query(&sql).bind(post_id);
    if let Some(t) = &body.title {
        q = q.bind(t);
    }
    if let Some(b) = &body.body {
        q = q.bind(b);
        q = q.bind(crate::markdown::to_html(b));
    }
    if let Some(u) = &body.url {
        q = q.bind(u);
    }
    if let Some(n) = body.nsfw {
        q = q.bind(n);
    }
    if let Some(n) = body.nsfw_like {
        q = q.bind(n);
    }
    if let Some(a) = body.ai_generated {
        q = q.bind(a);
    }
    q.execute(&pool).await?;
    let row2 = fetch_post_row(&pool, post_id).await?;
    Ok(Json(json!({ "post_view": post_json(&row2) })))
}

async fn delete_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<DeletePostRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id = body.post_id;
    let row = fetch_post_row(&pool, post_id).await?;
    let owner: Option<i64> = row.get("user_id");
    let community_id: Option<i64> = row.get("community_id");
    let is_mod = match community_id {
        Some(cid) => crate::community::is_community_mod(&pool, auth.user_id, cid).await?,
        None => false,
    };
    let is_admin = require_admin_user(&pool, auth.user_id).await.is_ok();
    if owner != Some(auth.user_id) && !is_mod && !is_admin {
        return Err(AppError::Forbidden("Not your post".into()));
    }
    sqlx::query("UPDATE post SET deleted = TRUE WHERE id = $1")
        .bind(post_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({ "ok": "ok" })))
}

async fn report_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<ReportPostRequest>,
) -> AppResult<Json<serde_json::Value>> {
    use sqlx::Row;
    let post_id = body.post_id;
    let row = fetch_post_row(&pool, post_id).await?;
    let community_id: Option<i64> = row.get("community_id");
    let post_creator: Option<i64> = row.get("user_id");
    let reason = body.reason.unwrap_or_default();
    let report_id: i64 = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO report (type, reporter_id, suspect_post_id, suspect_user_id, in_community_id, reasons, description, status, created_at)
        VALUES (1, $1, $2, $3, $4, $5, $6, 0, NOW())
        RETURNING id
        "#,
    )
    .bind(auth.user_id)
    .bind(post_id)
    .bind(post_creator)
    .bind(community_id)
    .bind(&reason)
    .bind(&reason)
    .fetch_one(&pool)
    .await?;
    // A report reached nobody before this: route it to the community's moderators.
    // The report is already stored: a notification that fails must not turn a
    // recorded report into an error for the person who filed it.
    if let Err(e) = crate::community::notify_report(&pool, report_id).await {
        tracing::warn!(report_id, error = %e, "report stored, but notifying its readers failed");
    }

    Ok(Json(json!({ "ok": "ok" })))
}

async fn report_list(
    State(pool): State<PgPool>,
    _auth: OptionalAuthUser,
) -> AppResult<Json<serde_json::Value>> {
    let rows = sqlx::query(
        r#"
        SELECT r.id, r.reporter_id, r.suspect_post_id, r.reasons,
               r.description, r.status, r.created_at
        FROM report r
        WHERE r.suspect_post_id IS NOT NULL
        ORDER BY r.created_at DESC
        LIMIT 50
        "#,
    )
    .fetch_all(&pool)
    .await?;
    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({
                "post_report": {
                    "id": r.get::<i64, _>("id"),
                    "creator_id": r.get::<Option<i64>, _>("reporter_id"),
                    "post_id": r.get::<Option<i64>, _>("suspect_post_id"),
                    "reason": r.get::<Option<String>, _>("reasons"),
                    "resolved": r.get::<Option<i32>, _>("status").unwrap_or(0) != 0,
                    "published": r.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
                    "description": r.get::<Option<String>, _>("description"),
                }
            })
        })
        .collect();
    Ok(Json(json!({ "reports": items })))
}

async fn report_resolve(
    State(pool): State<PgPool>,
    _auth: AuthUser,
    Json(body): Json<ResolveReportRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let resolved = body.resolved.unwrap_or(true);
    let status = if resolved { 1 } else { 0 };
    sqlx::query("UPDATE report SET status = $1 WHERE id = $2")
        .bind(status)
        .bind(body.report_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({ "ok": "ok" })))
}

async fn lock_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<PostIdRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id = body.post_id;
    let row = fetch_post_row(&pool, post_id).await?;
    let community_id: Option<i64> = row.get("community_id");
    let is_mod = match community_id {
        Some(cid) => crate::community::is_community_mod(&pool, auth.user_id, cid).await?,
        None => false,
    };
    if !is_mod && require_admin_user(&pool, auth.user_id).await.is_err() {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    let enabled: bool = row.get("comments_enabled");
    // The shared effect, not a private UPDATE: the same state, the same log entry, the same
    // announcement. Until this pass this surface toggled the column and wrote nothing down, so one
    // click was a recorded moderation on the community screen and an invisible one here.
    crate::post::set_post_reply_state(&pool, post_id, !enabled, auth.user_id).await?;
    Ok(Json(json!({ "ok": "ok" })))
}

async fn hide_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<PostIdRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id = body.post_id;
    fetch_post_row(&pool, post_id).await?;
    // Personal hide. The row belongs in `hidden_posts` — this schema's name for it,
    // and the one pyfedi uses; `post_hide` was never a table here, so this endpoint
    // failed against the real database while the port's own hide route worked.
    sqlx::query(
        "INSERT INTO hidden_posts (user_id, hidden_post_id) VALUES ($1, $2)
         ON CONFLICT (user_id, hidden_post_id) DO NOTHING",
    )
        .bind(auth.user_id)
        .bind(post_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({ "ok": "ok" })))
}

async fn feature_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<PostIdRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id = body.post_id;
    let row = fetch_post_row(&pool, post_id).await?;
    let community_id: Option<i64> = row.get("community_id");
    let is_mod = match community_id {
        Some(cid) => crate::community::is_community_mod(&pool, auth.user_id, cid).await?,
        None => false,
    };
    if !is_mod && require_admin_user(&pool, auth.user_id).await.is_err() {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    let sticky: bool = row.get("sticky");
    sqlx::query("UPDATE post SET sticky = $1 WHERE id = $2")
        .bind(!sticky)
        .bind(post_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({ "ok": "ok" })))
}

async fn remove_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<PostIdRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id = body.post_id;
    let row = fetch_post_row(&pool, post_id).await?;
    let community_id: Option<i64> = row.get("community_id");
    let is_mod = match community_id {
        Some(cid) => crate::community::is_community_mod(&pool, auth.user_id, cid).await?,
        None => false,
    };
    if !is_mod && require_admin_user(&pool, auth.user_id).await.is_err() {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    let deleted: bool = row.get("deleted");
    sqlx::query("UPDATE post SET deleted = $1 WHERE id = $2")
        .bind(!deleted)
        .bind(post_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({ "ok": "ok" })))
}

async fn post_mark_as_read(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<MarkAsReadRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // Upstream accepts either a single id or a list, and a direction. `post_read` was
    // never a table here; the read state lives in `read_posts`, and until something
    // wrote it the stored `user.hide_read_posts` setting had nothing to filter on.
    let ids: Vec<i64> = match (body.post_id, body.post_ids) {
        (Some(id), _) => vec![id],
        (None, Some(ids)) => ids,
        (None, None) => {
            return Err(AppError::Validation(
                "post_id or post_ids is required".into(),
            ))
        }
    };
    let read = body.read.unwrap_or(true);
    for post_id in ids {
        fetch_post_row(&pool, post_id).await?;
        crate::post::mark_post_read(&pool, auth.user_id, post_id, read).await?;
    }
    Ok(Json(json!({ "ok": "ok" })))
}

async fn post_like_list(
    State(pool): State<PgPool>,
    Query(q): Query<GetPostQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id =
        q.id.ok_or_else(|| AppError::Validation("id required".into()))?;
    let rows = sqlx::query(
        r#"
        SELECT u.id, u.user_name, u.title, u.avatar_id, u.created
        FROM post_vote v
        JOIN "user" u ON u.id = v.user_id
        WHERE v.post_id = $1
        ORDER BY v.created_at DESC
        "#,
    )
    .bind(post_id)
    .fetch_all(&pool)
    .await?;
    let users: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "user_name": r.get::<String, _>("user_name"),
                "title": r.get::<Option<String>, _>("title"),
                "avatar_id": r.get::<Option<i64>, _>("avatar_id"),
            })
        })
        .collect();
    Ok(Json(json!({ "users": users })))
}

async fn assign_flair(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<AssignFlairRequest>,
) -> AppResult<Json<serde_json::Value>> {
    let post_id = body.post_id;
    let row = fetch_post_row(&pool, post_id).await?;
    let community_id: Option<i64> = row.get("community_id");
    let is_mod = match community_id {
        Some(cid) => crate::community::is_community_mod(&pool, auth.user_id, cid).await?,
        None => false,
    };
    if !is_mod {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    // Assign via the post_flair join table (delete old, insert new)
    sqlx::query("DELETE FROM post_flair WHERE post_id = $1")
        .bind(post_id)
        .execute(&pool)
        .await?;
    if let Some(fid) = body.flair_id {
        sqlx::query("INSERT INTO post_flair (post_id, flair_id) VALUES ($1, $2)")
            .bind(post_id)
            .bind(fid)
            .execute(&pool)
            .await?;
    }
    let row2 = fetch_post_row(&pool, post_id).await?;
    Ok(Json(json!({ "post_view": post_json(&row2) })))
}

async fn poll_vote(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<PollVoteRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // One choice per call, appended for a multiple-choice poll (upstream's shape,
    // app/api/alpha/utils/post.py:1949). This route read and wrote `poll_option` and
    // `poll_vote`; neither is a table in this schema, so every call failed against the
    // real database while the port's own `/api/polls` voting used `poll_choice` and
    // `poll_choice_vote` correctly. It shares that code now.
    let post_id = crate::poll::cast_votes(&pool, auth.user_id, &[body.choice_id], false).await?;
    if post_id != body.post_id {
        return Err(AppError::Validation(
            "That choice belongs to a different post".into(),
        ));
    }
    let row = fetch_post_row(&pool, post_id).await?;
    Ok(Json(json!({ "post_view": post_json(&row) })))
}

// ---------------------------------------------------------------------------
// Upload routes
// ---------------------------------------------------------------------------

async fn upload_image(
    State(pool): State<PgPool>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> AppResult<Json<serde_json::Value>> {
    let mut filename = String::new();
    let mut content_type = String::new();
    let mut data = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Multipart error: {}", e)))?
    {
        let name = field.name().unwrap_or("").to_string();
        if name == "file" {
            filename = field.file_name().unwrap_or("").to_string();
            content_type = field.content_type().unwrap_or("").to_string();
            let bytes = field
                .bytes()
                .await
                .map_err(|e| AppError::BadRequest(format!("Read error: {}", e)))?;
            data = bytes.to_vec();
        }
    }
    if data.is_empty() {
        return Err(AppError::BadRequest("No file provided".into()));
    }
    // Store file on disk + DB row
    let file_dir = std::path::Path::new("/tmp/piefed-uploads");
    std::fs::create_dir_all(file_dir).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let file_name = format!("{}_{}", auth.user_id, uuid::Uuid::new_v4());
    let path = file_dir.join(&file_name);
    std::fs::write(&path, &data).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let size = data.len() as i64;
    let row = sqlx::query(
        r#"
        INSERT INTO file (user_id, path, size, media_type, created_at)
        VALUES ($1, $2, $3, $4, NOW())
        RETURNING id
        "#,
    )
    .bind(auth.user_id)
    .bind(path.to_string_lossy().to_string())
    .bind(size)
    .bind(&content_type)
    .fetch_one(&pool)
    .await?;
    let file_id: i64 = row.get("id");
    Ok(Json(json!({
        "url": format!("/files/{}", file_id),
        "file_id": file_id,
        "filename": filename,
        "media_type": content_type,
        "size": size,
    })))
}

async fn upload_community_image(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(community_id): Path<i64>,
    mut multipart: Multipart,
) -> AppResult<Json<serde_json::Value>> {
    // Reuse upload_image then set community icon/image
    let mut filename = String::new();
    let mut content_type = String::new();
    let mut data = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Multipart error: {}", e)))?
    {
        if field.name().unwrap_or("") == "file" {
            filename = field.file_name().unwrap_or("").to_string();
            content_type = field.content_type().unwrap_or("").to_string();
            data = field
                .bytes()
                .await
                .map_err(|e| AppError::BadRequest(format!("Read error: {}", e)))?
                .to_vec();
        }
    }
    if data.is_empty() {
        return Err(AppError::BadRequest("No file provided".into()));
    }
    // verify mod
    let is_mod = crate::community::is_community_mod(&pool, auth.user_id, community_id).await?;
    if !is_mod && require_admin_user(&pool, auth.user_id).await.is_err() {
        return Err(AppError::Forbidden("Moderator privileges required".into()));
    }
    let file_dir = std::path::Path::new("/tmp/piefed-uploads");
    std::fs::create_dir_all(file_dir).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let file_name = format!("comm_{}_{}", community_id, uuid::Uuid::new_v4());
    let path = file_dir.join(&file_name);
    std::fs::write(&path, &data).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let size = data.len() as i64;
    let row = sqlx::query(
        r#"
        INSERT INTO file (user_id, path, size, media_type, community_id, created_at)
        VALUES ($1, $2, $3, $4, $5, NOW())
        RETURNING id
        "#,
    )
    .bind(auth.user_id)
    .bind(path.to_string_lossy().to_string())
    .bind(size)
    .bind(&content_type)
    .bind(community_id)
    .fetch_one(&pool)
    .await?;
    let file_id: i64 = row.get("id");
    sqlx::query("UPDATE community SET icon_id = $1 WHERE id = $2")
        .bind(file_id)
        .bind(community_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({
        "url": format!("/files/{}", file_id),
        "file_id": file_id,
        "filename": filename,
        "media_type": content_type,
        "size": size,
    })))
}

async fn upload_user_image(
    State(pool): State<PgPool>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> AppResult<Json<serde_json::Value>> {
    let mut filename = String::new();
    let mut content_type = String::new();
    let mut data = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Multipart error: {}", e)))?
    {
        if field.name().unwrap_or("") == "file" {
            filename = field.file_name().unwrap_or("").to_string();
            content_type = field.content_type().unwrap_or("").to_string();
            data = field
                .bytes()
                .await
                .map_err(|e| AppError::BadRequest(format!("Read error: {}", e)))?
                .to_vec();
        }
    }
    if data.is_empty() {
        return Err(AppError::BadRequest("No file provided".into()));
    }
    let file_dir = std::path::Path::new("/tmp/piefed-uploads");
    std::fs::create_dir_all(file_dir).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let file_name = format!("user_{}_{}", auth.user_id, uuid::Uuid::new_v4());
    let path = file_dir.join(&file_name);
    std::fs::write(&path, &data).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let size = data.len() as i64;
    let row = sqlx::query(
        r#"
        INSERT INTO file (user_id, path, size, media_type, created_at)
        VALUES ($1, $2, $3, $4, NOW())
        RETURNING id
        "#,
    )
    .bind(auth.user_id)
    .bind(path.to_string_lossy().to_string())
    .bind(size)
    .bind(&content_type)
    .fetch_one(&pool)
    .await?;
    let file_id: i64 = row.get("id");
    sqlx::query("UPDATE \"user\" SET avatar_id = $1 WHERE id = $2")
        .bind(file_id)
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({
        "url": format!("/files/{}", file_id),
        "file_id": file_id,
        "filename": filename,
        "media_type": content_type,
        "size": size,
    })))
}

async fn image_delete(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<serde_json::Value>,
) -> AppResult<Json<serde_json::Value>> {
    let file_id = body
        .get("file_id")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| AppError::Validation("file_id required".into()))?;
    // owner check
    let owner: Option<(i64,)> = sqlx::query_as("SELECT user_id FROM file WHERE id = $1")
        .bind(file_id)
        .fetch_optional(&pool)
        .await?;
    if owner.is_none() {
        return Err(AppError::NotFound("File not found".into()));
    }
    if owner.unwrap().0 != auth.user_id {
        return Err(AppError::Forbidden("Not your file".into()));
    }
    sqlx::query("DELETE FROM file WHERE id = $1")
        .bind(file_id)
        .execute(&pool)
        .await?;
    Ok(Json(json!({ "ok": "ok" })))
}

// ---------------------------------------------------------------------------
// Admin routes
// ---------------------------------------------------------------------------

async fn admin_registration_list(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<serde_json::Value>> {
    require_admin_user(&pool, auth.user_id).await?;
    let rows = sqlx::query(
        r#"
        SELECT ur.id, ur.user_name, ur.email, ur.registration_reason, ur.created_at,
               ur.approved_by_id, ur.approved_at
        FROM user_registration ur
        WHERE ur.approved_by_id IS NULL
        ORDER BY ur.created_at ASC
        "#,
    )
    .fetch_all(&pool)
    .await?;
    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "user_name": r.get::<String, _>("user_name"),
                "email": r.get::<Option<String>, _>("email"),
                "registration_reason": r.get::<Option<String>, _>("registration_reason"),
                "created_at": r.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
                "approved_by_id": r.get::<Option<i64>, _>("approved_by_id"),
                "approved_at": r.get::<Option<DateTime<Utc>>, _>("approved_at").map(|d| d.to_rfc3339()),
            })
        })
        .collect();
    Ok(Json(json!({ "applications": items })))
}

async fn admin_registration_approve(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(body): Json<RegistrationApproveRequest>,
) -> AppResult<Json<serde_json::Value>> {
    require_admin_user(&pool, auth.user_id).await?;
    let approve = body.approve.unwrap_or(true);
    let reg: Option<(String, String)> =
        sqlx::query_as("SELECT user_name, email FROM user_registration WHERE id = $1")
            .bind(body.id)
            .fetch_optional(&pool)
            .await?;
    if reg.is_none() {
        return Err(AppError::NotFound("Registration not found".into()));
    }
    let (user_name, email) = reg.unwrap();
    if approve {
        // promote the pending registration to a real user account.
        // The instance_id is stamped because the approved account is a local
        // user, for the reason every other local user carries one.
        let local_instance = crate::post::stamp_local_instance(&mut *pool.acquire().await?).await?;
        sqlx::query(
            r#"
            INSERT INTO "user" (user_name, email, instance_id, created, banned, deleted)
            VALUES ($1, $2, $3, NOW(), FALSE, FALSE)
            ON CONFLICT (user_name) DO NOTHING
            "#,
        )
        .bind(&user_name)
        .bind(email)
        .bind(local_instance)
        .execute(&pool)
        .await?;
    }
    sqlx::query(
        "UPDATE user_registration SET approved_by_id = $1, approved_at = NOW() WHERE id = $2",
    )
    .bind(auth.user_id)
    .bind(body.id)
    .execute(&pool)
    .await?;
    Ok(Json(json!({ "ok": "ok" })))
}

async fn not_yet_implemented() -> AppResult<Json<serde_json::Value>> {
    Err(AppError::BadRequest("not_yet_implemented".into()))
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post, put};
    axum::Router::new()
        // Post
        .route("/post/list", get(post_list))
        .route("/post/list2", get(post_list2))
        .route("/post", get(get_post))
        .route("/post/replies", get(post_replies))
        .route("/post/site_metadata", get(post_site_metadata))
        .route("/post/like", axum_post(post_like))
        .route("/post/upvote", axum_post(post_upvote))
        .route("/post/downvote", axum_post(post_downvote))
        .route("/post/save", put(post_save))
        .route("/post/subscribe", put(post_subscribe))
        .route("/post", axum_post(create_post))
        .route("/post", put(edit_post))
        .route("/post/delete", axum_post(delete_post))
        .route("/post/report", axum_post(report_post))
        .route("/post/report/list", get(report_list))
        .route("/post/report/resolve", put(report_resolve))
        .route("/post/lock", axum_post(lock_post))
        .route("/post/hide", axum_post(hide_post))
        .route("/post/feature", axum_post(feature_post))
        .route("/post/remove", axum_post(remove_post))
        .route("/post/mark_as_read", axum_post(post_mark_as_read))
        .route("/post/like/list", get(post_like_list))
        .route("/post/assign_flair", axum_post(assign_flair))
        .route("/post/poll_vote", axum_post(poll_vote))
        // Upload
        .route("/upload/image", axum_post(upload_image))
        .route(
            "/upload/community_image/{community_id}",
            axum_post(upload_community_image),
        )
        .route("/upload/user_image", axum_post(upload_user_image))
        .route("/image/delete", axum_post(image_delete))
        // Admin
        .route(
            "/admin/registration_application/list",
            get(admin_registration_list),
        )
        .route(
            "/admin/registration_application/approve",
            put(admin_registration_approve),
        )
        // Stubs
        .route("/admin/add", axum_post(not_yet_implemented))
        .route("/admin/purge/person", axum_post(not_yet_implemented))
        .route("/admin/purge/community", axum_post(not_yet_implemented))
        .route("/admin/purge/post", axum_post(not_yet_implemented))
}
