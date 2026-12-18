use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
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
    // `tag/routes.py:159-165` (v1.9.8): the `/tags` page lists every
    // non-banned tag ordered by its denormalised post_count, 100 per page.
    // It does not join post_tag — zero-count tags stay listed there.
    let per_page: i64 = params
        .get("per_page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(100)
        .clamp(1, 200);
    let offset = (page - 1) * per_page;
    let pattern = if search.is_empty() {
        None
    } else {
        Some(format!("%{search}%"))
    };
    let total: i64 = if let Some(ref pattern) = pattern {
        sqlx::query_scalar("SELECT COUNT(*) FROM tag WHERE banned = FALSE AND name ILIKE $1")
            .bind(pattern)
            .fetch_one(&pool)
            .await?
    } else {
        sqlx::query_scalar("SELECT COUNT(*) FROM tag WHERE banned = FALSE")
            .fetch_one(&pool)
            .await?
    };
    let tags = if let Some(ref pattern) = pattern {
        sqlx::query_as::<_, TagRow>(
            "SELECT id, name, COALESCE(post_count, 0)::bigint AS post_count FROM tag \
             WHERE banned = FALSE AND name ILIKE $1 \
             ORDER BY COALESCE(post_count, 0) DESC, id ASC LIMIT $2 OFFSET $3",
        )
        .bind(pattern)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&pool)
        .await?
    } else {
        sqlx::query_as::<_, TagRow>(
            "SELECT id, name, COALESCE(post_count, 0)::bigint AS post_count FROM tag \
             WHERE banned = FALSE \
             ORDER BY COALESCE(post_count, 0) DESC, id ASC LIMIT $1 OFFSET $2",
        )
        .bind(per_page)
        .bind(offset)
        .fetch_all(&pool)
        .await?
    };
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

    // Upsert the tag (upstream Tag has display_as, post_count and banned).
    let original_name = req.name.trim().trim_start_matches('#').trim();
    let tag = sqlx::query_as::<_, TagOnlyRow>(
        "INSERT INTO tag (name, display_as) VALUES ($1, $2) \
         ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name \
         RETURNING id, name",
    )
    .bind(&name)
    .bind(original_name)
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

    // Get updated post count and keep Tag.post_count honest for /tags and the
    // global tag cloud (upstream reads that denormalised column).
    let post_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM post_tag pt JOIN post p ON p.id = pt.post_id \
         WHERE pt.tag_id = $1 AND p.deleted = FALSE",
    )
    .bind(tag.id)
    .fetch_one(&pool)
    .await?;
    sqlx::query("UPDATE tag SET post_count = $1 WHERE id = $2")
        .bind(post_count as i32)
        .bind(tag.id)
        .execute(&pool)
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

#[derive(Debug, sqlx::FromRow)]
struct CloudTagRow {
    id: i64,
    name: String,
    post_count: i64,
}

/// GET /api/tags/cloud — v1.9.8 `tag_cloud` for the global scope
/// (`tag/routes.py:227-354`): tags used by live, non-deleted posts in public,
/// non-banned communities within the last 30 days; top 100 in the cloud, 50
/// per list page, with mandatory dead-tag exclusion and co-occurrence pairs.
pub async fn cloud_global(
    State(pool): State<PgPool>,
    Query(params): Query<HashMap<String, String>>,
) -> AppResult<Json<Value>> {
    tag_cloud_impl(&pool, None, &params).await
}

/// GET /api/tags/cloud/{type}/{category_id} — community, topic or feed scope
/// (`tag/routes.py:227-354`). Scoped clouds use live post counts within the
/// scope's communities and top-50 rather than top-100.
pub async fn cloud_scoped(
    State(pool): State<PgPool>,
    Path((kind, category_id)): Path<(String, i64)>,
    Query(params): Query<HashMap<String, String>>,
) -> AppResult<Json<Value>> {
    tag_cloud_impl(&pool, Some((kind.as_str(), category_id)), &params).await
}

async fn tag_cloud_impl(
    pool: &PgPool,
    scope: Option<(&str, i64)>,
    params: &HashMap<String, String>,
) -> AppResult<Json<Value>> {
    let page: i64 = params
        .get("page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .max(1);
    let view = params
        .get("view")
        .cloned()
        .unwrap_or_else(|| "cloud".to_string());
    let offset = (page - 1) * 50;

    // Resolve the scoped community set first (the route raises 404 for a
    // missing community/topic/feed before counting tags).
    let scope_ids: Option<Vec<i64>> = match scope {
        None => None,
        Some(("community", id)) => {
            let exists: Option<i64> =
                sqlx::query_scalar("SELECT id FROM community WHERE id = $1")
                    .bind(id)
                    .fetch_optional(pool)
                    .await?;
            if exists.is_none() {
                return Err(AppError::NotFound("community".into()));
            }
            Some(vec![id])
        }
        Some(("topic", id)) => {
            let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM topic WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await?;
            if exists.is_none() {
                return Err(AppError::NotFound("topic".into()));
            }
            // This port's topic table has no parent_id (upstream child topics
            // are not migrated), so show_posts_in_children has no children to
            // walk; collect the communities directly linked to the topic.
            let ids: Vec<i64> = sqlx::query_scalar(
                "SELECT id FROM community WHERE topic_id = $1 AND banned = FALSE",
            )
            .bind(id)
            .fetch_all(pool)
            .await?;
            Some(ids)
        }
        Some(("feed", id)) => {
            let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM feed WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await?;
            if exists.is_none() {
                return Err(AppError::NotFound("feed".into()));
            }
            // get_all_child_feed_ids walks the feed_id -> parent_feed_id tree
            // whenever the root sets show_posts_in_children; its children do
            // not need the flag themselves.
            let show_children: Option<bool> = sqlx::query_scalar(
                "SELECT show_posts_in_children FROM feed WHERE id = $1",
            )
            .bind(id)
            .fetch_optional(pool)
            .await?
            .flatten();
            let ids: Vec<i64> = if show_children.unwrap_or(false) {
                sqlx::query_scalar(
                    r#"WITH RECURSIVE feed_tree AS (
                           SELECT id FROM feed WHERE id = $1
                           UNION ALL
                           SELECT f.id FROM feed f JOIN feed_tree ft ON f.parent_feed_id = ft.id
                       )
                       SELECT DISTINCT fi.community_id
                       FROM feed_item fi
                       WHERE fi.feed_id IN (SELECT id FROM feed_tree)"#,
                )
                .bind(id)
                .fetch_all(pool)
                .await?
            } else {
                sqlx::query_scalar("SELECT community_id FROM feed_item WHERE feed_id = $1")
                    .bind(id)
                    .fetch_all(pool)
                    .await?
            };
            Some(ids)
        }
        Some((other, _)) => {
            return Err(AppError::NotFound(format!("tag cloud type {other}")));
        }
    };

    let (cte_sql, scoped) = if scope_ids.is_some() {
        (
            r#"WITH tag_counts AS (
                   SELECT t.id, t.name, COUNT(p.id)::bigint AS post_count
                   FROM tag t
                   JOIN post_tag pt ON pt.tag_id = t.id
                   JOIN post p ON p.id = pt.post_id
                   WHERE t.banned = FALSE
                     AND p.deleted = FALSE
                     AND p.community_id = ANY($1)
                   GROUP BY t.id, t.name
               )"#
                .to_string(),
            true,
        )
    } else {
        (
            r#"WITH tag_counts AS (
                   SELECT t.id, t.name, COALESCE(t.post_count, 0)::bigint AS post_count
                   FROM tag t
                   WHERE t.banned = FALSE
                     AND COALESCE(t.post_count, 0) > 0
                     AND EXISTS (
                         SELECT 1 FROM post_tag pt
                         JOIN post p ON p.id = pt.post_id
                         JOIN community c ON c.id = p.community_id
                         WHERE pt.tag_id = t.id
                           AND p.deleted = FALSE
                           AND p.posted_at >= NOW() - INTERVAL '30 days'
                           AND c.banned = FALSE
                           AND c.private = FALSE
                     )
               )"#
                .to_string(),
            false,
        )
    };

    let count_sql = format!("{} SELECT COUNT(*) FROM tag_counts", cte_sql);
    let mut cq = sqlx::query_scalar::<_, i64>(&count_sql);
    if let Some(ref ids) = scope_ids {
        cq = cq.bind(ids);
    }
    let total = cq.fetch_one(pool).await?;

    let page_limit_ph = if scoped { 2 } else { 1 };
    let page_sql = format!(
        "{} SELECT id, name, post_count FROM tag_counts \
         ORDER BY post_count DESC, id ASC LIMIT ${} OFFSET ${}",
        cte_sql,
        page_limit_ph,
        page_limit_ph + 1
    );
    let mut pq = sqlx::query_as::<_, CloudTagRow>(&page_sql);
    if let Some(ref ids) = scope_ids {
        pq = pq.bind(ids);
    }
    let page_rows = pq.bind(50i64).bind(offset).fetch_all(pool).await?;

    let cloud_limit: i64 = if scoped { 50 } else { 100 };
    let top_sql = format!(
        "{} SELECT id, name, post_count FROM tag_counts \
         ORDER BY post_count DESC, id ASC LIMIT ${}",
        cte_sql, page_limit_ph
    );
    let mut tq = sqlx::query_as::<_, CloudTagRow>(&top_sql);
    if let Some(ref ids) = scope_ids {
        tq = tq.bind(ids);
    }
    let top = tq.bind(cloud_limit).fetch_all(pool).await?;

    let tags_data: Vec<Value> = top
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "text": t.name,
                "numPosts": t.post_count,
            })
        })
        .collect();
    let tag_ids: Vec<i64> = top.iter().map(|t| t.id).collect();

    let mut relationships = serde_json::Map::new();
    if !tag_ids.is_empty() {
        let co_sql = if let Some(ref ids) = scope_ids {
            // $1 = top tag ids, $2 = scoped community ids
            r#"WITH eligible AS (
                   SELECT pt.post_id, pt.tag_id
                   FROM post_tag pt
                   JOIN post p ON p.id = pt.post_id
                   WHERE pt.tag_id = ANY($1)
                     AND p.deleted = FALSE
                     AND p.community_id = ANY($2)
               )
               SELECT a.tag_id, b.tag_id, COUNT(*)::bigint AS co
               FROM eligible a
               JOIN eligible b ON b.post_id = a.post_id AND b.tag_id <> a.tag_id
               WHERE b.tag_id = ANY($1)
               GROUP BY a.tag_id, b.tag_id
               ORDER BY a.tag_id, b.tag_id"#
                .to_string()
        } else {
            // $1 = top tag ids
            r#"WITH eligible AS (
                   SELECT pt.post_id, pt.tag_id
                   FROM post_tag pt
                   JOIN post p ON p.id = pt.post_id
                   JOIN community c ON c.id = p.community_id
                   WHERE pt.tag_id = ANY($1)
                     AND p.deleted = FALSE
                     AND c.banned = FALSE
                     AND c.private = FALSE
               )
               SELECT a.tag_id, b.tag_id, COUNT(*)::bigint AS co
               FROM eligible a
               JOIN eligible b ON b.post_id = a.post_id AND b.tag_id <> a.tag_id
               WHERE b.tag_id = ANY($1)
               GROUP BY a.tag_id, b.tag_id
               ORDER BY a.tag_id, b.tag_id"#
                .to_string()
        };
        let mut co_q = sqlx::query_as::<_, (i64, i64, i64)>(&co_sql).bind(&tag_ids);
        if let Some(ref ids) = scope_ids {
            co_q = co_q.bind(ids);
        }
        let rows = co_q.fetch_all(pool).await?;
        for (tag1, tag2, count) in rows {
            let entry = relationships
                .entry(tag1.to_string())
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if let Some(map) = entry.as_object_mut() {
                map.insert(tag2.to_string(), json!(count));
            }
        }
    }

    let base_path = match scope {
        Some((kind, id)) => format!("/tags/cloud/{kind}/{id}"),
        None => "/tags/cloud".to_string(),
    };
    let has_next = offset + (page_rows.len() as i64) < total;
    let next_page = if has_next { Some(page + 1) } else { None };
    let prev_page = if page > 1 { Some(page - 1) } else { None };
    let next_url = next_page.map(|p| format!("{base_path}?view={view}&page={p}"));
    let prev_url = prev_page.map(|p| format!("{base_path}?view={view}&page={p}"));

    let tags: Vec<Value> = page_rows
        .into_iter()
        .map(|t| json!({"id": t.id, "name": t.name, "post_count": t.post_count}))
        .collect();

    Ok(Json(json!({
        "tags_data": tags_data,
        "tag_relationships": relationships,
        "tags": tags,
        "tag_list": tags,
        "total": total,
        "page": page,
        "per_page": 50,
        "has_next": has_next,
        "next_page": next_page,
        "prev_page": prev_page,
        "next_url": next_url,
        "prev_url": prev_url,
        "view": view,
        "category": scope.map(|(kind, _)| kind),
        "category_id": scope.map(|(_, id)| id),
    })))
}
