use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::community::BoolRow;
use crate::error::{AppError, AppResult};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ListCommentsQuery {
    pub post_id: i64,
    pub sort: Option<String>,  // "new" | "top" | "old" (default "new")
    pub page: Option<i64>,     // 1-based page
    pub per_page: Option<i64>, // max 100
}

#[derive(Debug, Deserialize)]
pub struct CreateCommentRequest {
    pub post_id: i64,
    pub body: String,
    pub parent_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct EditCommentRequest {
    pub body: String,
}

#[derive(Debug, Deserialize)]
pub struct ReportCommentRequest {
    pub reasons: String,
    pub description: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CommentResponse {
    pub id: i64,
    pub post_id: i64,
    pub user_id: Option<i64>,
    pub username: String,
    pub body: String,
    /// `post_reply.body_html` — what the thread renders. Absent for a deleted
    /// reply, which is shown as "Deleted by author" instead.
    pub body_html: Option<String>,
    pub parent_id: Option<i64>,
    pub root_id: Option<i64>,
    pub depth: i32,
    pub score: i32,
    pub up_votes: i32,
    pub down_votes: i32,
    pub child_count: i32,
    pub distinguished: bool,
    pub answer: bool,
    pub deleted: bool,
    pub deleted_by: Option<i64>,
    pub replies_enabled: bool,
    pub from_bot: bool,
    /// The stored fact: may a reader collapse this reply? False for a reply by
    /// the post's own author (`app/models.py:2933`).
    pub collapsible: bool,
    /// What *this* viewer's thread looks like: the collapse rule applied to the
    /// reply, per `app/templates/post/_post_reply_teaser.html:12`. Sent by the
    /// server rather than computed in the client, so the rule has one definition
    /// — the client that renders it is a wasm module that cannot see the other
    /// viewer's settings, and a second copy of the rule is a second answer.
    pub collapsed: bool,
    /// Whether *this* viewer moderates the community this reply is in — the same
    /// single check the moderation endpoints use, resolved for the thread being
    /// read. It is what lets the client offer the collapse control exactly where
    /// `POST /api/comments/:id/collapsible/:mode` would accept it, instead of offering it to
    /// every reader and letting the request fail.
    pub can_moderate: bool,
    pub edited_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct CommentListResponse {
    pub comments: Vec<CommentResponse>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Serialize)]
pub struct CommentWithPostResponse {
    pub comment: CommentResponse,
    pub post: PostInfo,
    pub parent_chain: Vec<CommentResponse>,
}

#[derive(Debug, Serialize)]
pub struct PostInfo {
    pub id: i64,
    pub title: String,
    pub body: Option<String>,
    pub community_id: Option<i64>,
    pub user_id: Option<i64>,
    pub reply_count: i32,
    pub comments_enabled: bool,
}

#[derive(Debug, Serialize)]
pub struct BookmarkResponse {
    pub bookmarked: bool,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
    pub message: String,
}

// ---------------------------------------------------------------------------
// Internal row types for sqlx
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct CommentRow {
    id: i64,
    post_id: i64,
    user_id: Option<i64>,
    community_id: Option<i64>,
    body: String,
    parent_id: Option<i64>,
    root_id: Option<i64>,
    depth: i32,
    score: i32,
    up_votes: i32,
    down_votes: i32,
    child_count: i32,
    distinguished: bool,
    answer: bool,
    deleted: bool,
    deleted_by: Option<i64>,
    replies_enabled: bool,
    /// Whether the author is a bot. Present on the reply itself because that is
    /// what the viewer-visibility filter reads (`post_reply.from_bot`), and
    /// because a client showing Blur or Transparent has to render the
    /// difference: without it a blurred viewer sees a bot's comment as an
    /// ordinary one, which is the same as not having the setting.
    from_bot: bool,
    collapsible: bool,
    /// The rendered body. pyfedi's thread renders `post_reply.body_html`
    /// (`_post_reply_teaser.html:75`), not the markdown source, so the column
    /// travels with the reply instead of being re-rendered in the client.
    body_html: Option<String>,
    edited_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct PostInfoRow {
    id: i64,
    title: String,
    body: Option<String>,
    community_id: Option<i64>,
    user_id: Option<i64>,
    reply_count: i32,
    comments_enabled: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct CountRow {
    count: i64,
}

// ---------------------------------------------------------------------------
// Helper: build CommentResponse from a CommentRow + username
// ---------------------------------------------------------------------------

fn row_to_response(
    row: &CommentRow,
    username: &str,
    view: Option<&crate::post::ThreadView>,
) -> CommentResponse {
    CommentResponse {
        id: row.id,
        post_id: row.post_id,
        user_id: row.user_id,
        username: username.to_string(),
        body: if row.deleted {
            "[deleted]".to_string()
        } else {
            row.body.clone()
        },
        body_html: if row.deleted {
            None
        } else {
            row.body_html.clone()
        },
        parent_id: row.parent_id,
        root_id: row.root_id,
        depth: row.depth,
        score: row.score,
        up_votes: row.up_votes,
        down_votes: row.down_votes,
        child_count: row.child_count,
        distinguished: row.distinguished,
        answer: row.answer,
        deleted: row.deleted,
        deleted_by: row.deleted_by,
        replies_enabled: row.replies_enabled,
        from_bot: row.from_bot,
        collapsible: row.collapsible,
        // No view means no viewer to answer for; a reply is then shown as it is,
        // which is what an anonymous read of a deleted reply looks like upstream.
        collapsed: view
            .map(|v| v.collapsed(row.score, row.collapsible, row.deleted))
            .unwrap_or(false),
        // An anonymous read has no moderation standing, so `false` is the honest
        // answer rather than a default that happens to be safe.
        can_moderate: view.map(|v| v.moderator).unwrap_or(false),
        edited_at: row.edited_at,
        created_at: row.created_at,
    }
}

// ---------------------------------------------------------------------------
// Helper: fetch a single comment with its username
// ---------------------------------------------------------------------------

async fn fetch_comment_with_username(
    pool: &PgPool,
    comment_id: i64,
) -> AppResult<(CommentRow, String)> {
    let row = sqlx::query_as::<_, CommentRow>(
        r#"
        SELECT id, post_id, user_id, community_id, body, parent_id, root_id, depth,
               score, up_votes, down_votes, child_count,
               distinguished, answer, deleted, deleted_by,
               replies_enabled, from_bot, collapsible, body_html, edited_at, created_at
        FROM post_reply
        WHERE id = $1
        "#,
    )
    .bind(comment_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Comment not found".to_string()))?;

    let username: (String,) =
        sqlx::query_as(r#"SELECT COALESCE(user_name, '[deleted]') FROM "user" WHERE id = $1"#)
            .bind(&row.user_id)
            .fetch_optional(pool)
            .await?
            .unwrap_or(("[deleted]".to_string(),));

    Ok((row, username.0))
}

// ---------------------------------------------------------------------------
// Helper: check if user is moderator of the community
// ---------------------------------------------------------------------------

// The crate's ONE answer to "is this user a moderator of this community?", used by
// every surface. It was declared three times with two different rules: the private
// message surface required role = 2 exactly and did not recognise a community's owner,
// so the same question had a different answer there. A same-named check that disagrees
// with itself is not a narrower rule, it is drift -- and the PM surface had six live
// call sites on the narrow copy.

// ---------------------------------------------------------------------------
// Helper: check if user is banned from the community
// ---------------------------------------------------------------------------

async fn is_community_banned(pool: &PgPool, user_id: i64, community_id: Option<i64>) -> AppResult<bool> {
    let row = sqlx::query_as::<_, BoolRow>(
        r#"
        SELECT EXISTS(
            SELECT 1 FROM community_ban
            WHERE user_id = $1
              AND community_id = $2
              AND (banned_until IS NULL OR banned_until > NOW())
        ) as exists
        "#,
    )
    .bind(user_id)
    .bind(community_id)
    .fetch_one(pool)
    .await?;

    Ok(row.exists)
}

// ---------------------------------------------------------------------------
// Helper: check mod status via post -> community join
// ---------------------------------------------------------------------------

async fn is_community_mod_by_post(pool: &PgPool, user_id: i64, post_id: i64) -> AppResult<bool> {
    let row = sqlx::query_as::<_, BoolRow>(
        r#"
        SELECT EXISTS(
            SELECT 1
            FROM post p
            JOIN community c ON p.community_id = c.id
            WHERE p.id = $1
              AND (
                  c.user_id = $2
                  OR EXISTS (
                      SELECT 1 FROM community_member
                      WHERE user_id = $2
                        AND community_id = p.community_id
                        AND role >= 2
                  )
              )
        ) as exists
        "#,
    )
    .bind(post_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;

    Ok(row.exists)
}

// ---------------------------------------------------------------------------
// 1. GET /api/comments — List comments for a post with threading
// ---------------------------------------------------------------------------

pub async fn list_comments(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(params): Query<ListCommentsQuery>,
) -> AppResult<Json<CommentListResponse>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(50).min(100).max(1);
    let offset = (page - 1) * per_page;

    // Determine sort order. `hot` is pyfedi's default for a post's thread
    // (`app/post/util.py:172-173`: `order_by(desc(PostReply.ranking))`), and it
    // is the only arm that reads a stored ranking rather than a timestamp — so
    // it is faithful whether or not the ranking job has run yet.
    let order_clause = match params.sort.as_deref() {
        Some("hot") => "ORDER BY ranking DESC, created_at DESC",
        Some("top") => "ORDER BY score DESC, created_at ASC",
        Some("old") => "ORDER BY created_at ASC",
        _ => "ORDER BY created_at DESC", // "new" or default
    };

    // A viewer who has asked to hide bot or reposter content should not meet it
    // in a thread either: pyfedi filters reply listings too (`post_replies` and
    // `get_comment_branch`, `app/post/util.py`). The count takes the same filter
    // as the page, or `total` would promise comments the page cannot show.
    let viewer = auth.0.as_ref().map(|u| u.user_id);
    let view = crate::post::ThreadView::for_post(&pool, viewer, params.post_id).await?;
    let reply_filter = view
        .visibility
        .reply_predicates("pr", view.moderator)
        .join(" ");

    // Count total comments for this post
    let total: i64 = sqlx::query_as::<_, CountRow>(&format!(
        "SELECT COUNT(*) as count FROM post_reply pr WHERE pr.post_id = $1 {}",
        reply_filter
    ))
    .bind(params.post_id)
    .fetch_one(&pool)
    .await?
    .count;

    // Fetch comments with author usernames
    let sql = format!(
        r#"
        SELECT pr.id, pr.post_id, pr.user_id, pr.community_id, pr.body,
               pr.parent_id, pr.root_id, pr.depth,
               pr.score, pr.up_votes, pr.down_votes, pr.child_count,
               pr.distinguished, pr.answer, pr.deleted, pr.deleted_by,
               pr.replies_enabled, pr.from_bot, pr.collapsible, pr.body_html, pr.edited_at, pr.created_at
        FROM post_reply pr
        WHERE pr.post_id = $1
        {}
        {}
        LIMIT $2 OFFSET $3
        "#,
        reply_filter, order_clause
    );

    let rows = sqlx::query_as::<_, CommentRow>(&sql)
        .bind(params.post_id)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&pool)
        .await?;

    // Batch-fetch usernames for all unique user_ids in the result
    let user_ids: Vec<i64> = rows.iter().filter_map(|r| r.user_id).collect();
    let username_map = if user_ids.is_empty() {
        std::collections::HashMap::new()
    } else {
        let usernames: Vec<(i64, String)> = sqlx::query_as(
            r#"SELECT id, COALESCE(user_name, '[deleted]') FROM "user" WHERE id = ANY($1)"#,
        )
        .bind(&user_ids)
        .fetch_all(&pool)
        .await?;
        usernames.into_iter().collect()
    };

    let comments: Vec<CommentResponse> = rows
        .iter()
        .map(|row| {
            let username = row
                .user_id
                .and_then(|uid| username_map.get(&uid))
                .cloned()
                .unwrap_or_else(|| "[deleted]".to_string());
            row_to_response(row, &username, Some(&view))
        })
        .collect();

    Ok(Json(CommentListResponse {
        comments,
        total,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// 2. GET /api/comments/:id — Get single comment with context
// ---------------------------------------------------------------------------

pub async fn get_comment(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Path(comment_id): Path<i64>,
) -> AppResult<Json<CommentWithPostResponse>> {
    let (row, username) = fetch_comment_with_username(&pool, comment_id).await?;
    let viewer = auth.0.as_ref().map(|u| u.user_id);
    let view = crate::post::ThreadView::for_post(&pool, viewer, row.post_id).await?;
    let comment = row_to_response(&row, &username, Some(&view));

    // Fetch the parent post info
    let post_row = sqlx::query_as::<_, PostInfoRow>(
        r#"
        SELECT id, title, body, community_id, user_id, reply_count, comments_enabled
        FROM post
        WHERE id = $1
        "#,
    )
    .bind(row.post_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Parent post not found".to_string()))?;

    let post = PostInfo {
        id: post_row.id,
        title: post_row.title,
        body: post_row.body,
        community_id: post_row.community_id,
        user_id: post_row.user_id,
        reply_count: post_row.reply_count,
        comments_enabled: post_row.comments_enabled,
    };

    // Build parent comment chain (walk up from this comment's parent to root)
    let mut parent_chain: Vec<CommentResponse> = Vec::new();
    let mut current_parent_id = row.parent_id;

    while let Some(pid) = current_parent_id {
        match fetch_comment_with_username(&pool, pid).await {
            Ok((parent_row, parent_username)) => {
                current_parent_id = parent_row.parent_id;
                parent_chain.push(row_to_response(&parent_row, &parent_username, Some(&view)));
            }
            Err(_) => break,
        }
    }

    parent_chain.reverse(); // Root-first order

    Ok(Json(CommentWithPostResponse {
        comment,
        post,
        parent_chain,
    }))
}

// ---------------------------------------------------------------------------
// 3. POST /api/comments — Create comment (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn create_comment(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<CreateCommentRequest>,
) -> AppResult<Json<CommentResponse>> {
    // Validate body is not empty
    let trimmed = req.body.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(
            "Comment body cannot be empty".to_string(),
        ));
    }
    if trimmed.len() > 10_000 {
        return Err(AppError::Validation(
            "Comment body exceeds 10000 characters".to_string(),
        ));
    }

    // Fetch the post to validate it exists and is not locked
    let post = sqlx::query_as::<_, PostInfoRow>(
        r#"
        SELECT id, title, body, community_id, user_id, reply_count, comments_enabled
        FROM post
        WHERE id = $1 AND deleted = FALSE
        "#,
    )
    .bind(req.post_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Post not found or has been deleted".to_string()))?;

    if !post.comments_enabled {
        return Err(AppError::Forbidden(
            "Comments are disabled on this post".to_string(),
        ));
    }

    // Check if user is banned from comments globally
    let user_banned: bool = sqlx::query_as::<_, BoolRow>(
        r#"SELECT EXISTS(SELECT 1 FROM "user" WHERE id = $1 AND (banned = TRUE OR ban_comments = TRUE)) as exists"#
    )
    .bind(auth.user_id)
    .fetch_one(&pool)
    .await?
    .exists;

    if user_banned {
        return Err(AppError::Forbidden(
            "You are banned from posting comments".to_string(),
        ));
    }

    // Check if user is banned from this community
    if is_community_banned(&pool, auth.user_id, post.community_id).await? {
        return Err(AppError::Forbidden(
            "You are banned from this community".to_string(),
        ));
    }

    // Determine threading fields
    let (parent_id, root_id, depth, path) = if let Some(parent_id_val) = req.parent_id {
        // Fetch parent comment to validate it belongs to same post and get its threading info
        let parent = sqlx::query_as::<_, CommentRow>(
            r#"
            SELECT id, post_id, user_id, community_id, body, parent_id, root_id, depth,
                   score, up_votes, down_votes, child_count,
                   distinguished, answer, deleted, deleted_by,
                   replies_enabled, from_bot, collapsible, body_html, edited_at, created_at
            FROM post_reply
            WHERE id = $1 AND post_id = $2
            "#,
        )
        .bind(parent_id_val)
        .bind(req.post_id)
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| {
            AppError::NotFound(
                "Parent comment not found or does not belong to this post".to_string(),
            )
        })?;

        if parent.deleted {
            return Err(AppError::BadRequest(
                "Cannot reply to a deleted comment".to_string(),
            ));
        }
        if !parent.replies_enabled {
            return Err(AppError::Forbidden(
                "Replies are disabled on this comment".to_string(),
            ));
        }

        let new_depth = parent.depth + 1;
        let root = parent.root_id.unwrap_or(parent.id);

        // Build path: parent's path + parent.id
        let new_path: Vec<i64> = sqlx::query_scalar::<_, Vec<Option<i64>>>(
            r#"SELECT COALESCE(path, ARRAY[]::bigint[]) || $1::bigint FROM post_reply WHERE id = $2"#
        )
        .bind(parent.id)
        .bind(parent.id)
        .fetch_one(&pool)
        .await
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();

        (Some(parent_id_val), Some(root), new_depth, new_path)
    } else {
        // Top-level comment
        (None, None, 0, vec![])
    };

    // Stamp the author's provenance, exactly as `post::insert_post` does. A
    // reply carries `from_bot` and no reposter flag (upstream's `PostReply`),
    // and the viewer filter in `list_comments` reads that column — so a reply
    // written without this is a reply no viewer can ever hide.
    let (from_bot, _from_reposter) = crate::post::author_provenance(&mut *pool.acquire().await?, auth.user_id).await?;

    // Insert the comment
    // Stamp the author's instance on the reply, for the same reason
    // `post::insert_post` stamps it on the post: the reply listing's instance
    // block filter is a `not_in`, and a NULL instance_id is not "local", it is
    // "unknown" — which the filter cannot distinguish from "remote and
    // blocked". Upstream stamps it too (app/models.py:2933's neighbourhood:
    // the PostReply row carries the author's instance).
    let local_instance = crate::post::stamp_local_instance(&mut *pool.acquire().await?).await?;

    let row = sqlx::query_as::<_, CommentRow>(
        r#"
        INSERT INTO post_reply (
            user_id, post_id, community_id, instance_id, parent_id, root_id,
            depth, path, body, body_html, created_at, posted_at, from_bot, collapsible
        )
        VALUES (
            $1, $2, $3, $11, $4, $5,
            $6, $7, $8, $9, NOW(), NOW(), $10,
            -- pyfedi stamps this at insert (`app/models.py:2933`): a reply by the
            -- post's own author is never collapsible, everyone else's is. It is
            -- decidable here and not later, because it is a fact about the
            -- author, not about the reader.
            $1 IS DISTINCT FROM (SELECT user_id FROM post WHERE id = $2)
        )
        RETURNING id, post_id, user_id, community_id, body, parent_id, root_id, depth,
                  score, up_votes, down_votes, child_count,
                  distinguished, answer, deleted, deleted_by,
                  replies_enabled, from_bot, collapsible, body_html, edited_at, created_at
        "#,
    )
    .bind(auth.user_id)
    .bind(req.post_id)
    .bind(post.community_id)
    .bind(parent_id)
    .bind(root_id)
    .bind(depth)
    .bind(&path)
    .bind(trimmed)
    .bind(crate::markdown::to_html(trimmed))
    .bind(from_bot)
    .bind(local_instance)
    .fetch_one(&pool)
    .await?;

    // Every ancestor counts the reply, not just its parent. pyfedi increments
    // `child_count` for the whole `in_reply_to.path` on insert
    // (`app/models.py:2989-2993`) and decrements the same set on delete
    // (`app/shared/reply.py:255-257`), so a grandparent knows the size of the
    // subtree it holds — which is the number its collapsed reply shows.
    if parent_id.is_some() && !path.is_empty() {
        sqlx::query("UPDATE post_reply SET child_count = child_count + 1 WHERE id = ANY($1::bigint[])")
            .bind(&path)
            .execute(&pool)
            .await?;
    }

    // Increment reply_count on the post
    sqlx::query("UPDATE post SET reply_count = reply_count + 1, last_active = NOW() WHERE id = $1")
        .bind(req.post_id)
        .execute(&pool)
        .await?;

    // Update community post_reply_count
    sqlx::query("UPDATE community SET post_reply_count = post_reply_count + 1 WHERE id = $1")
        .bind(post.community_id)
        .execute(&pool)
        .await?;

    // Update user's post_reply_count
    sqlx::query(r#"UPDATE "user" SET post_reply_count = post_reply_count + 1 WHERE id = $1"#)
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
    crate::site_activity::mark_site_active();

    let view = crate::post::ThreadView::for_post(&pool, Some(auth.user_id), row.post_id).await?;
    let response = row_to_response(&row, &auth.username, Some(&view));

    // ── Mentions: notify the local users this reply names ──
    //
    // pyfedi notifies here, before the community and ban guards that decide
    // whether the activity federates at all (`app/shared/tasks/notes.py:118`
    // precedes `:147`): a notification is about what was written, not about what
    // could be delivered. The same recipients are resolved again by the enqueue
    // below, where they become the Note's `Mention` tags and extra inboxes.
    let parent_author =
        crate::mentions::parent_author_id(&pool, row.post_id, row.parent_id).await?;
    let mentions = crate::mentions::resolve(&pool, trimmed, auth.user_id, parent_author).await?;
    crate::mentions::notify_locals(
        &pool,
        &mentions,
        row.id,
        row.post_id,
        auth.user_id,
        trimmed,
        parent_author,
    )
    .await?;

    // ── ActivityPub: enqueue a Create activity for the comment ──
    crate::activitypub::enqueue_comment_create(&pool, auth.user_id, row.id).await?;

    Ok(Json(response))
}

// ---------------------------------------------------------------------------
// 4. PUT /api/comments/:id — Edit comment (REQUIRES AUTH, must be author)
// ---------------------------------------------------------------------------

pub async fn edit_comment(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(comment_id): Path<i64>,
    Json(req): Json<EditCommentRequest>,
) -> AppResult<Json<CommentResponse>> {
    let trimmed = req.body.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation(
            "Comment body cannot be empty".to_string(),
        ));
    }
    if trimmed.len() > 10_000 {
        return Err(AppError::Validation(
            "Comment body exceeds 10000 characters".to_string(),
        ));
    }

    // Fetch the existing comment
    let (existing, _) = fetch_comment_with_username(&pool, comment_id).await?;

    // Must be the author
    if existing.user_id != Some(auth.user_id) {
        return Err(AppError::Forbidden(
            "You can only edit your own comments".to_string(),
        ));
    }

    // Cannot edit deleted comments
    if existing.deleted {
        return Err(AppError::BadRequest(
            "Cannot edit a deleted comment".to_string(),
        ));
    }

    // Update the comment.
    //
    // `body_html` is re-rendered here, not left alone: it is a stored column,
    // and the thread renders *it*, so an update that only rewrote `body` left
    // every reader looking at the old text while the API reported the new one.
    // The insert path renders it with the same function (`markdown::to_html`).
    let body_html = crate::markdown::to_html(trimmed);
    let row = sqlx::query_as::<_, CommentRow>(
        r#"
        UPDATE post_reply
        SET body = $1, body_html = $3, edited_at = NOW()
        WHERE id = $2
        RETURNING id, post_id, user_id, community_id, body, parent_id, root_id, depth,
                  score, up_votes, down_votes, child_count,
                  distinguished, answer, deleted, deleted_by,
                  replies_enabled, from_bot, collapsible, body_html, edited_at, created_at
        "#,
    )
    .bind(trimmed)
    .bind(comment_id)
    .bind(body_html)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Comment not found".to_string()))?;

    // ── ActivityPub: the reply's edit reaches whoever holds a copy of it ──
    crate::activitypub::enqueue_comment_update(&pool, auth.user_id, comment_id).await?;

    let view = crate::post::ThreadView::for_post(&pool, Some(auth.user_id), row.post_id).await?;
    let response = row_to_response(&row, &auth.username, Some(&view));

    Ok(Json(response))
}

// ---------------------------------------------------------------------------
// 5. DELETE /api/comments/:id — Soft delete comment (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn delete_comment(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(comment_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    let (existing, _) = fetch_comment_with_username(&pool, comment_id).await?;

    if existing.deleted {
        return Err(AppError::BadRequest(
            "Comment is already deleted".to_string(),
        ));
    }

    // Must be author or moderator
    let is_author = existing.user_id == Some(auth.user_id);
    let is_mod = if is_author {
        false
    } else {
        crate::community::is_community_mod(&pool, auth.user_id, existing.community_id).await?
            || is_community_mod_by_post(&pool, auth.user_id, existing.post_id).await?
    };

    if !is_author && !is_mod {
        return Err(AppError::Forbidden(
            "You can only delete your own comments or must be a moderator".to_string(),
        ));
    }

    // ── ActivityPub: tell whoever holds the reply that it is gone. Before the soft delete, which
    // lets the builder recompute the Note's recipients from the body. ──
    crate::activitypub::enqueue_comment_delete(&pool, auth.user_id, comment_id).await?;

    // Soft delete
    sqlx::query(
        r#"
        UPDATE post_reply
        SET deleted = TRUE, deleted_by = $1
        WHERE id = $2
        "#,
    )
    .bind(auth.user_id)
    .bind(comment_id)
    .execute(&pool)
    .await?;

    // Every ancestor stops counting the reply (`app/shared/reply.py:255-257`:
    // `child_count - 1 where id in reply.path[:-1]`). Without this a deleted
    // reply leaves every ancestor one reply too high for good.
    let ancestors: Vec<i64> = sqlx::query_scalar::<_, Vec<Option<i64>>>(
        "SELECT COALESCE(path, ARRAY[]::bigint[]) FROM post_reply WHERE id = $1",
    )
    .bind(comment_id)
    .fetch_optional(&pool)
    .await?
    .unwrap_or_default()
    .into_iter()
    .flatten()
    .chain(existing.parent_id)
    .collect();
    if !ancestors.is_empty() {
        sqlx::query(
            "UPDATE post_reply SET child_count = GREATEST(child_count - 1, 0) WHERE id = ANY($1::bigint[])",
        )
        .bind(&ancestors)
        .execute(&pool)
        .await?;
    }

    // Decrement reply_count on the post
    sqlx::query("UPDATE post SET reply_count = GREATEST(reply_count - 1, 0) WHERE id = $1")
        .bind(existing.post_id)
        .execute(&pool)
        .await?;

    // Decrement community post_reply_count
    sqlx::query(
        "UPDATE community SET post_reply_count = GREATEST(post_reply_count - 1, 0) WHERE id = $1",
    )
    .bind(existing.community_id)
    .execute(&pool)
    .await?;

    Ok(Json(SuccessResponse {
        success: true,
        message: "Comment deleted".to_string(),
    }))
}

// ---------------------------------------------------------------------------
// 6. POST /api/comments/:id/lock/:mode — Lock/unlock comment replies
// ---------------------------------------------------------------------------

pub async fn lock_comment(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((comment_id, mode)): Path<(i64, String)>,
) -> AppResult<Json<SuccessResponse>> {
    let (existing, _) = fetch_comment_with_username(&pool, comment_id).await?;

    // Must be moderator of the community
    if !is_community_mod_by_post(&pool, auth.user_id, existing.post_id).await? {
        return Err(AppError::Forbidden(
            "Only moderators can lock comments".to_string(),
        ));
    }

    // Two vocabularies for one action: this route has always taken `on`/`off` while its
    // sibling, `POST /api/posts/:id/lock/:mode`, takes `lock`/`unlock`. Both are accepted
    // now, so a caller cannot be right on one door and wrong on the other.
    let enable = match mode.as_str() {
        // `enable` is "replies are enabled", so the sibling route's word for *closing*
        // (`lock`) maps to false and its word for opening (`unlock`) to true. Getting this
        // backwards still returns 200 — which is why the test asserts the row, not the code.
        "on" | "unlock" => true,
        "off" | "lock" => false,
        _ => {
            return Err(AppError::Validation(
                "Mode must be 'on', 'off', 'lock' or 'unlock'".to_string(),
            ));
        }
    };

    // The branch, the log entry and one `Update` per affected Note are one shared effect — the
    // same one the alpha surface calls, and deliberately not the one the inbox calls: a peer's own
    // lock is not this instance's to announce.
    crate::post::set_reply_state(
        &pool,
        comment_id,
        enable,
        auth.user_id,
        existing.community_id,
    )
    .await?;

    Ok(Json(SuccessResponse {
        success: true,
        message: if enable {
            "Comment replies unlocked".to_string()
        } else {
            "Comment replies locked".to_string()
        },
    }))
}

// ---------------------------------------------------------------------------
// 7. POST /api/comments/:id/distinguish — Distinguish/comment as mod
// ---------------------------------------------------------------------------

pub async fn distinguish_comment(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(comment_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    let (existing, _) = fetch_comment_with_username(&pool, comment_id).await?;

    // Must be moderator of the community
    if !is_community_mod_by_post(&pool, auth.user_id, existing.post_id).await? {
        return Err(AppError::Forbidden(
            "Only moderators can distinguish comments".to_string(),
        ));
    }

    let new_distinguished = !existing.distinguished;

    sqlx::query("UPDATE post_reply SET distinguished = $1 WHERE id = $2")
        .bind(new_distinguished)
        .bind(comment_id)
        .execute(&pool)
        .await?;

    Ok(Json(SuccessResponse {
        success: true,
        message: if new_distinguished {
            "Comment distinguished as moderator".to_string()
        } else {
            "Comment undistinguished".to_string()
        },
    }))
}

// ---------------------------------------------------------------------------
// 8. POST /api/comments/:id/answer/:mode — Mark/unmark best answer
// ---------------------------------------------------------------------------

pub async fn mark_answer(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((comment_id, mode)): Path<(i64, String)>,
) -> AppResult<Json<SuccessResponse>> {
    let (existing, _) = fetch_comment_with_username(&pool, comment_id).await?;

    // Must be the post author
    let post_user_id: Option<i64> = sqlx::query_scalar("SELECT user_id FROM post WHERE id = $1")
        .bind(existing.post_id)
        .fetch_optional(&pool)
        .await?;

    let post_user_id =
        post_user_id.ok_or_else(|| AppError::NotFound("Post not found".to_string()))?;

    if post_user_id != auth.user_id {
        return Err(AppError::Forbidden(
            "Only the post author can mark best answers".to_string(),
        ));
    }

    // Check that the community has question_answer enabled
    let qa_enabled: bool = sqlx::query_scalar(
        r#"
        SELECT c.question_answer
        FROM post p
        JOIN community c ON p.community_id = c.id
        WHERE p.id = $1
        "#,
    )
    .bind(existing.post_id)
    .fetch_optional(&pool)
    .await?
    .unwrap_or(false);

    if !qa_enabled {
        return Err(AppError::BadRequest(
            "This community does not have question/answer enabled".to_string(),
        ));
    }

    let new_answer = match mode.as_str() {
        "on" => true,
        "off" => false,
        _ => {
            return Err(AppError::Validation(
                "Mode must be 'on' or 'off'".to_string(),
            ));
        }
    };

    sqlx::query("UPDATE post_reply SET answer = $1 WHERE id = $2")
        .bind(new_answer)
        .bind(comment_id)
        .execute(&pool)
        .await?;

    Ok(Json(SuccessResponse {
        success: true,
        message: if new_answer {
            "Comment marked as best answer".to_string()
        } else {
            "Comment unmarked as best answer".to_string()
        },
    }))
}

// ---------------------------------------------------------------------------
// 9. POST /api/comments/:id/bookmark — Toggle bookmark
// ---------------------------------------------------------------------------

pub async fn toggle_bookmark(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(comment_id): Path<i64>,
) -> AppResult<Json<BookmarkResponse>> {
    // Verify comment exists
    let _ = fetch_comment_with_username(&pool, comment_id).await?;

    // Check if bookmark already exists
    let existing: Option<(i64,)> = sqlx::query_as(
        r#"
        SELECT post_reply_id FROM post_reply_bookmark
        WHERE user_id = $1 AND post_reply_id = $2
        "#,
    )
    .bind(auth.user_id)
    .bind(comment_id)
    .fetch_optional(&pool)
    .await?;

    let bookmarked = if existing.is_some() {
        // Remove bookmark
        sqlx::query("DELETE FROM post_reply_bookmark WHERE user_id = $1 AND post_reply_id = $2")
            .bind(auth.user_id)
            .bind(comment_id)
            .execute(&pool)
            .await?;
        false
    } else {
        // Add bookmark
        sqlx::query(
            "INSERT INTO post_reply_bookmark (user_id, post_reply_id, created_at) VALUES ($1, $2, NOW())"
        )
        .bind(auth.user_id)
        .bind(comment_id)
        .execute(&pool)
        .await?;
        true
    };

    Ok(Json(BookmarkResponse { bookmarked }))
}

// ---------------------------------------------------------------------------
// 10. POST /api/comments/:id/report — Report comment
// ---------------------------------------------------------------------------

pub async fn report_comment(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(comment_id): Path<i64>,
    Json(req): Json<ReportCommentRequest>,
) -> AppResult<Json<SuccessResponse>> {
    let reasons = req.reasons.trim();
    if reasons.is_empty() {
        return Err(AppError::Validation(
            "Report reasons cannot be empty".to_string(),
        ));
    }

    // Fetch comment to get community_id and user_id
    let (existing, _) = fetch_comment_with_username(&pool, comment_id).await?;

    // Check for duplicate report by same user
    let dup = sqlx::query_as::<_, CountRow>(
        r#"
        SELECT COUNT(*) as count FROM report
        WHERE reporter_id = $1
          AND suspect_post_reply_id = $2
          AND type = 2
          AND status = 0
        "#,
    )
    .bind(auth.user_id)
    .bind(comment_id)
    .fetch_one(&pool)
    .await?;

    if dup.count > 0 {
        return Err(AppError::Conflict(
            "You have already reported this comment".to_string(),
        ));
    }

    // Truncate description to max 256 chars
    let description = req.description.map(|d| {
        if d.len() > 256 {
            d[..256].to_string()
        } else {
            d
        }
    });

    // Insert report with type=2 (comment report)
    let report_id: i64 = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO report (
            reasons, description, type, reporter_id,
            suspect_post_reply_id, suspect_user_id,
            suspect_community_id, in_community_id,
            created_at, updated
        )
        VALUES ($1, $2, 2, $3, $4, $5, $6, $7, NOW(), NOW())
        RETURNING id
        "#,
    )
    .bind(reasons)
    .bind(description)
    .bind(auth.user_id)
    .bind(comment_id)
    .bind(existing.user_id)
    .bind(existing.community_id)
    .bind(existing.community_id)
    .fetch_one(&pool)
    .await?;
    // A report reached nobody before this: route it to the community's moderators.
    // The report is already stored: a notification that fails must not turn a
    // recorded report into an error for the person who filed it.
    if let Err(e) = crate::community::notify_report(&pool, report_id).await {
        tracing::warn!(report_id, error = %e, "report stored, but notifying its readers failed");
    }


    // Increment reports counter on the comment
    sqlx::query("UPDATE post_reply SET reports = reports + 1 WHERE id = $1")
        .bind(comment_id)
        .execute(&pool)
        .await?;

    Ok(Json(SuccessResponse {
        success: true,
        message: "Comment reported successfully".to_string(),
    }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 11. POST /api/comments/:id/collapsible/:mode — Moderator: exempt a reply from collapse
// ---------------------------------------------------------------------------

/// The moderator's control over whether a reply may be auto-collapsed. Upstream renders it as
/// the reply's only two mod-menu options, "Exempt from auto-collapse" and "Allow
/// auto-collapse" (`app/templates/post/post_reply_options.html:156-169`), offered only when the
/// reply is `collapsible` to begin with.
///
/// The rule is `app/shared/reply.py:514-536`: a moderator of the reply's community may set
/// `post_reply.collapsible` in either direction. The flag is *local* — nothing in upstream's
/// `app/activitypub/` mentions `collapsible`, so no peer is told — and it is load-bearing in
/// this port, because the thread's hide rule reads it (`score > threshold OR collapsible =
/// false`), which is why every reply payload here has carried the field with nothing that
/// could write it after the insert.
///
/// Two deliberate divergences, named rather than silent. Upstream also permits an instance
/// admin or a staff member; this port has no instance-role table, so it is moderator-only —
/// the same narrowing the thread viewer filter already records. And upstream silently does
/// nothing when the caller is not permitted (its function returns the reply unchanged, so the
/// web route flashes nothing and the API answers 200), where every moderation endpoint here
/// answers 403; this follows the port rather than the upstream silence.
pub async fn set_comment_collapsible(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((comment_id, mode)): Path<(i64, String)>,
) -> AppResult<Json<SuccessResponse>> {
    let (existing, _) = fetch_comment_with_username(&pool, comment_id).await?;

    // Must be moderator of the community the reply is in — the same check `lock_comment`,
    // `distinguish_comment` and the thread's own `can_moderate` use.
    if !is_community_mod_by_post(&pool, auth.user_id, existing.post_id).await? {
        return Err(AppError::Forbidden(
            "Only moderators can change whether a comment is collapsible".to_string(),
        ));
    }

    let collapsible = match mode.as_str() {
        "on" => true,
        "off" => false,
        _ => {
            return Err(AppError::Validation(
                "Mode must be 'on' or 'off'".to_string(),
            ));
        }
    };

    sqlx::query("UPDATE post_reply SET collapsible = $1 WHERE id = $2")
        .bind(collapsible)
        .bind(comment_id)
        .execute(&pool)
        .await?;

    // Upstream's own two messages (`app/shared/reply.py:528,531`), kept verbatim so the same
    // action reads the same way on both platforms.
    Ok(Json(SuccessResponse {
        success: true,
        message: if collapsible {
            "Comment is collapsible.".to_string()
        } else {
            "Comment will not be collapsed when loading the post.".to_string()
        },
    }))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_comment_request_deserialize() {
        let json = r#"{"post_id": 42, "body": "Great post!"}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, 42);
        assert_eq!(req.body, "Great post!");
        assert_eq!(req.parent_id, None);
    }

    #[test]
    fn test_create_comment_request_with_parent() {
        let json = r#"{"post_id": 42, "body": "Reply", "parent_id": 7}"#;
        let req: CreateCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.parent_id, Some(7));
    }

    #[test]
    fn test_edit_comment_request_deserialize() {
        let json = r#"{"body": "Edited body"}"#;
        let req: EditCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.body, "Edited body");
    }

    #[test]
    fn test_report_comment_request_deserialize() {
        let json = r#"{"reasons": "spam", "description": "This is spam"}"#;
        let req: ReportCommentRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.reasons, "spam");
        assert_eq!(req.description, Some("This is spam".to_string()));
    }

    #[test]
    fn test_list_comments_query_deserialize() {
        let json = r#"{"post_id": 42, "sort": "top", "page": 2, "per_page": 25}"#;
        let req: ListCommentsQuery = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, 42);
        assert_eq!(req.sort, Some("top".to_string()));
        assert_eq!(req.page, Some(2));
        assert_eq!(req.per_page, Some(25));
    }

    /// The thread renders `body_html`, and `CommentRow` decodes it — so a query
    /// that selects into `CommentRow` without it fails at **runtime**, with
    /// `ColumnNotFound("body_html")`, not at compile time. That is exactly what
    /// shipped once: four query sites were updated and a fifth, the reply
    /// listing at the top of this file, was not, and the live thread answered
    /// `{"error":"Database error"}` while every test stayed green.
    ///
    /// This is a source-level assertion on purpose. It has no database to stand
    /// up, it runs in milliseconds, and it fails on the one mistake that is
    /// invisible to the type system: a column list that forgot a field.
    #[test]
    fn every_comment_select_selects_body_html() {
        let src = include_str!("comment.rs");
        let mut checked = 0;
        for (idx, _) in src.match_indices("FROM post_reply") {
            // `post_reply_bookmark` is a different table and a `FROM post_reply`
            // followed by an identifier character is not this one.
            if src[idx + "FROM post_reply".len()..]
                .chars()
                .next()
                .map(|c| c.is_alphanumeric() || c == '_')
                .unwrap_or(false)
            {
                continue;
            }
            let start = src[..idx].rfind("r#\"").unwrap_or(0);
            let projection = &src[start..idx];
            // Only projections that decode a `CommentRow` carry its fields; the
            // `COUNT(*)` and the `path` lookups select one column on purpose.
            // Whole-word, not substring: `body_html_x` is not `body_html`.
            fn mentions(projection: &str, name: &str) -> bool {
                projection.match_indices(name).any(|(i, _)| {
                    projection[i + name.len()..]
                        .chars()
                        .next()
                        .map(|c| !(c.is_alphanumeric() || c == '_'))
                        .unwrap_or(true)
                })
            }
            // A comment inside the literal that names the column is not a select.
            let code: String = projection
                .lines()
                .filter(|line| !line.trim_start().starts_with("--"))
                .collect::<Vec<_>>()
                .join("\n");
            if !mentions(&code, "collapsible") {
                continue;
            }
            assert!(
                mentions(&code, "body_html"),
                "a SELECT .. FROM post_reply that decodes CommentRow omits body_html:\n{projection}"
            );
            checked += 1;
        }
        assert!(checked >= 4, "expected the listing, the single read, the branch read and the thread view; found {checked}");
    }

    #[test]
    fn test_comment_response_serializes() {
        let resp = CommentResponse {
            id: 1,
            post_id: 10,
            user_id: Some(5),
            username: "testuser".to_string(),
            body: "Hello world".to_string(),
            body_html: Some("<p>Hello world</p>".to_string()),
            parent_id: None,
            root_id: None,
            depth: 0,
            score: 10,
            up_votes: 12,
            down_votes: 2,
            child_count: 3,
            distinguished: false,
            answer: false,
            deleted: false,
            deleted_by: None,
            replies_enabled: true,
            from_bot: false,
            collapsible: true,
            can_moderate: false,
            collapsed: true,
            edited_at: None,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"username\":\"testuser\""));
        assert!(json.contains("\"distinguished\":false"));
        assert!(json.contains("\"answer\":false"));
    }

    #[test]
    fn test_success_response_serializes() {
        let resp = SuccessResponse {
            success: true,
            message: "Done".to_string(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"success\":true"));
    }

    #[test]
    fn test_bookmark_response_serializes() {
        let resp = BookmarkResponse { bookmarked: true };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"bookmarked\":true"));
    }
}
