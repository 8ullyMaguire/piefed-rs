use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};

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

#[derive(Debug, Serialize)]
pub struct TagPostItem {
    pub id: i64,
    pub title: String,
    pub url: Option<String>,
    pub body: Option<String>,
    // `post.score` and `post.reply_count` are INT4 (checked against the schema,
    // not assumed). Decoding them as i64 compiles and then fails at runtime on
    // the first request that reaches this handler — which, until the viewer
    // filter tests called it, was no request at all.
    pub score: i32,
    pub reply_count: i32,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct TagPostsResponse {
    pub posts: Vec<TagPostItem>,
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
        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tag")
            .fetch_one(&pool)
            .await?;

        let tags = sqlx::query_as::<_, TagRow>(
            "SELECT t.id, t.name, COUNT(pt.post_id) as post_count \
             FROM tag t \
             LEFT JOIN post_tag pt ON t.id = pt.tag_id \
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
        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tag WHERE name ILIKE $1")
            .bind(&pattern)
            .fetch_one(&pool)
            .await?;

        let tags = sqlx::query_as::<_, TagRow>(
            "SELECT t.id, t.name, COUNT(pt.post_id) as post_count \
             FROM tag t \
             LEFT JOIN post_tag pt ON t.id = pt.tag_id \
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
) -> AppResult<Json<TagPostsResponse>> {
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

    // Joins `post` so the count is filtered the same way as the page — and so
    // deleted posts stop being counted at all, which they were: the page never
    // showed them, so `total` promised rows that could not appear.
    let total: i64 = sqlx::query_scalar(&format!(
        "SELECT COUNT(*) FROM post_tag pt JOIN post p ON p.id = pt.post_id \
         WHERE pt.tag_id = $1 AND p.deleted = FALSE {}",
        post_filter
    ))
    .bind(tag_id)
    .fetch_one(&pool)
    .await?;

    let posts = sqlx::query_as::<
        _,
        (
            i64,
            String,
            Option<String>,
            Option<String>,
            i32,
            i32,
            chrono::DateTime<chrono::Utc>,
        ),
    >(&format!(
        "SELECT p.id, p.title, p.url, p.body, p.score, p.reply_count, p.created_at \
             FROM post p \
             INNER JOIN post_tag pt ON p.id = pt.post_id \
             WHERE pt.tag_id = $1 AND p.deleted = FALSE {} \
             ORDER BY p.created_at DESC \
             LIMIT $2 OFFSET $3",
        post_filter
    ))
    .bind(tag_id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&pool)
    .await?;

    let items = posts
        .into_iter()
        .map(
            |(id, title, url, body, score, reply_count, created_at)| TagPostItem {
                id,
                title,
                url,
                body,
                score,
                reply_count,
                created_at,
            },
        )
        .collect();

    Ok(Json(TagPostsResponse {
        posts: items,
        total,
        page,
        per_page,
    }))
}
