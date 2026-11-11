use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};
use crate::post::{PostListResponse, PostResponse};

#[derive(Debug, Deserialize)]
pub struct CreateTagRequest {
    pub name: String,
    pub post_id: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct TagResponse {
    pub id: i64,
    pub name: String,
    pub post_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct TagRow {
    id: i64,
    name: String,
    post_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct TagOnlyRow {
    id: i64,
    name: String,
}

#[derive(Debug, Serialize)]
pub struct TagListResponse {
    pub tags: Vec<TagResponse>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

/// GET /api/tags — List all tags with post counts.
pub async fn list(
    State(pool): State<PgPool>,
    Query(params): Query<HashMap<String, String>>,
) -> AppResult<Json<TagListResponse>> {
    let search = params.get("search").map(|s| s.as_str()).unwrap_or("");
    let page: i64 = params
        .get("page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .max(1);
    let per_page: i64 = params
        .get("per_page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(50)
        .min(200);
    let offset = (page - 1) * per_page;

    if search.is_empty() {
        // `tag/routes.py:260-266` is an INNER join through `post_tag` to
        // `post`, so a tag with no live posts is not in the list at all — not a
        // row reading "0". A tag keeps existing after its last post is deleted
        // (the row is referenced by history), and the LEFT JOIN here used to
        // publish exactly those.
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM tag t \
             WHERE EXISTS (SELECT 1 FROM post_tag pt JOIN post p ON p.id = pt.post_id \
                           WHERE pt.tag_id = t.id AND p.deleted = FALSE)",
        )
        .fetch_one(&pool)
        .await?;

        let tags = sqlx::query_as::<_, TagRow>(
            "SELECT t.id, t.name, COUNT(pt.post_id) as post_count \
             FROM tag t \
             JOIN post_tag pt ON t.id = pt.tag_id \
             JOIN post p ON p.id = pt.post_id AND p.deleted = FALSE \
             GROUP BY t.id, t.name \
             ORDER BY post_count DESC, t.name ASC \
             LIMIT $1 OFFSET $2",
        )
        .bind(per_page)
        .bind(offset)
        .fetch_all(&pool)
        .await?;

        Ok(Json(TagListResponse {
            tags: tags
                .into_iter()
                .map(|t| TagResponse {
                    id: t.id,
                    name: t.name,
                    post_count: t.post_count,
                })
                .collect(),
            total,
            page,
            per_page,
        }))
    } else {
        let pattern = format!("%{}%", search);
        // Same rule as the unfiltered list: a tag is listed only while a live
        // post carries it.
        let total: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM tag t WHERE t.name ILIKE $1 \
             AND EXISTS (SELECT 1 FROM post_tag pt JOIN post p ON p.id = pt.post_id \
                         WHERE pt.tag_id = t.id AND p.deleted = FALSE)",
        )
        .bind(&pattern)
        .fetch_one(&pool)
        .await?;

        let tags = sqlx::query_as::<_, TagRow>(
            "SELECT t.id, t.name, COUNT(pt.post_id) as post_count \
             FROM tag t \
             JOIN post_tag pt ON t.id = pt.tag_id \
             JOIN post p ON p.id = pt.post_id AND p.deleted = FALSE \
             WHERE t.name ILIKE $3 \
             GROUP BY t.id, t.name \
             ORDER BY post_count DESC, t.name ASC \
             LIMIT $1 OFFSET $2",
        )
        .bind(per_page)
        .bind(offset)
        .bind(&pattern)
        .fetch_all(&pool)
        .await?;

        Ok(Json(TagListResponse {
            tags: tags
                .into_iter()
                .map(|t| TagResponse {
                    id: t.id,
                    name: t.name,
                    post_count: t.post_count,
                })
                .collect(),
            total,
            page,
            per_page,
        }))
    }
}

/// POST /api/tags — Create a tag or assign an existing tag to a post.
pub async fn create(
    State(pool): State<PgPool>,
    _auth: AuthUser,
    Json(req): Json<CreateTagRequest>,
) -> AppResult<Json<TagResponse>> {
    let name = req.name.trim().to_lowercase();
    if name.is_empty() {
        return Err(AppError::Validation("Tag name must not be empty".into()));
    }
    if name.len() > 100 {
        return Err(AppError::Validation(
            "Tag name must be 100 characters or fewer".into(),
        ));
    }

    // Upsert the tag
    let tag = sqlx::query_as::<_, TagOnlyRow>(
        "INSERT INTO tag (name) VALUES ($1) ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name \
         RETURNING id, name",
    )
    .bind(&name)
    .fetch_one(&pool)
    .await?;

    // If a post_id was provided, link the tag to the post
    if let Some(post_id) = req.post_id {
        // Verify the post exists
        let post_exists: Option<i64> = sqlx::query_scalar("SELECT id FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_optional(&pool)
            .await?;
        if post_exists.is_none() {
            return Err(AppError::NotFound("Post not found".into()));
        }

        // Insert junction row (ignore if already exists)
        sqlx::query(
            "INSERT INTO post_tag (post_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(post_id)
        .bind(tag.id)
        .execute(&pool)
        .await?;
    }

    // Get updated post count
    let post_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM post_tag WHERE tag_id = $1")
        .bind(tag.id)
        .fetch_one(&pool)
        .await?;

    Ok(Json(TagResponse {
        id: tag.id,
        name: tag.name,
        post_count,
    }))
}

/// GET /api/tags/:name/posts — Get posts that have a given tag.
pub async fn get_posts(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Path(tag_name): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> AppResult<Json<PostListResponse>> {
    let page: i64 = params
        .get("page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .max(1);
    let per_page: i64 = params
        .get("per_page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(25)
        .min(100);
    let offset = (page - 1) * per_page;

    // Find the tag
    let tag_id: Option<i64> = sqlx::query_scalar("SELECT id FROM tag WHERE name = $1")
        .bind(&tag_name)
        .fetch_optional(&pool)
        .await?;

    let tag_id = tag_id.ok_or_else(|| AppError::NotFound("Tag not found".into()))?;

    // The viewer's bot/reposter settings apply here as they do on the main
    // listing (pyfedi's `show_tag`/`tag_posts` in `app/tag/routes.py`).
    let visibility =
        crate::post::viewer_visibility(&pool, auth.0.as_ref().map(|u| u.user_id)).await?;
    let post_filter = visibility.predicates().join(" ");

    let sort = params.get("sort").map(String::as_str).unwrap_or("hot");
    let ordering = crate::post::order_clause_for(sort);
    let order_clause = ordering.order;
    let sort_filter = ordering.filter;

    // A tag page is the listing with one more filter, not a second listing. The
    // tag arrives as an EXISTS rather than a join so that the projection building
    // each post stays the one `list_posts` uses — this endpoint used to select
    // seven columns of its own, so a post on a tag page had no community, no
    // author and no hashtags, and the client could not render a tag page with the
    // card it renders everywhere else.
    let tag_filter = "AND EXISTS (SELECT 1 FROM post_tag pt \
         WHERE pt.post_id = p.id AND pt.tag_id = $1)";

    // The count applies the same two filters as the page. It joins nothing now
    // (the EXISTS carries the tag), and `deleted = FALSE` keeps it from promising
    // rows the page never shows — which it did: the page skipped deleted posts by
    // joining `post`, the count did not, so `total` was larger than the listing.
    let total: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM post p WHERE p.deleted = FALSE {} {} {}",
        tag_filter, post_filter, sort_filter
    ))
    .bind(tag_id)
    .fetch_one(&pool)
    .await?;

    let query_str = format!(
        "{} WHERE p.deleted = FALSE {} {} {} ORDER BY {} LIMIT $2 OFFSET $3",
        crate::post::POST_PROJECTION,
        tag_filter,
        post_filter,
        sort_filter,
        order_clause
    );

    let posts = sqlx::query_as::<_, PostResponse>(&query_str)
        .bind(tag_id)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&pool)
        .await?;

    Ok(Json(PostListResponse {
        posts,
        total,
        page,
        per_page,
    }))
}
