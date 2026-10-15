use axum::{
    extract::{Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;

use crate::error::{AppError, AppResult};

#[derive(Debug, Deserialize)]
pub struct SearchParams {
    pub q: String,
    #[serde(rename = "type")]
    pub search_type: Option<String>, // "all", "post", "comment", "community", "user"
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct SearchResponse {
    pub posts: Vec<PostSearchResult>,
    pub comments: Vec<CommentSearchResult>,
    pub communities: Vec<CommunitySearchResult>,
    pub users: Vec<UserSearchResult>,
    pub total: TotalCounts,
}

#[derive(Debug, Serialize)]
pub struct TotalCounts {
    pub posts: i64,
    pub comments: i64,
    pub communities: i64,
    pub users: i64,
}

#[derive(Debug, Serialize)]
pub struct PostSearchResult {
    pub id: i64,
    pub title: String,
    pub url: Option<String>,
    pub body: Option<String>,
    pub score: i64,
    pub reply_count: i64,
    pub community_name: String,
    pub author_name: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct CommentSearchResult {
    pub id: i64,
    pub body: String,
    pub post_id: i64,
    pub post_title: String,
    pub author_name: String,
    pub score: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct CommunitySearchResult {
    pub id: i64,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub post_count: i64,
    pub subscriptions_count: i64,
}

#[derive(Debug, Serialize)]
pub struct UserSearchResult {
    pub id: i64,
    pub user_name: String,
    pub title: Option<String>,
    pub about: Option<String>,
    pub post_count: i64,
}

#[derive(Debug, Serialize)]
pub struct SearchSuggestion {
    pub text: String,
    #[serde(rename = "type")]
    pub suggestion_type: String,
}

/// GET /api/search — Full-text search across posts, comments, communities, and users.
/// Uses PostgreSQL `tsvector` columns and `plainto_tsquery` for ranking.
pub async fn search(
    State(pool): State<PgPool>,
    Query(params): Query<SearchParams>,
) -> AppResult<Json<SearchResponse>> {
    if params.q.trim().is_empty() {
        return Err(AppError::Validation(
            "Search query must not be empty".into(),
        ));
    }

    let search_type = params.search_type.as_deref().unwrap_or("all");
    let page: i64 = params.page.unwrap_or(1).max(1);
    let per_page: i64 = params.per_page.unwrap_or(20).min(100);
    let offset = (page - 1) * per_page;

    let ts_query = format!(
        "plainto_tsquery('simple', '{}')",
        params.q.replace('\'', "''")
    );

    let search_all = search_type == "all";
    let search_posts = search_all || search_type == "post";
    let search_comments = search_all || search_type == "comment";
    let search_communities = search_all || search_type == "community";
    let search_users = search_all || search_type == "user";

    let mut posts = Vec::new();
    let mut total_posts: i64 = 0;
    if search_posts {
        total_posts = sqlx::query_scalar::<_, i64>(&format!(
            "SELECT COUNT(*) FROM post \
             WHERE search_vector @@ {tsq} AND deleted = FALSE",
            tsq = ts_query
        ))
        .fetch_one(&pool)
        .await
        .unwrap_or(0);

        let rows: Vec<(
            i64,
            String,
            Option<String>,
            Option<String>,
            i32,
            i32,
            String,
            String,
            chrono::DateTime<chrono::Utc>,
        )> = sqlx::query_as(&format!(
            "SELECT p.id, p.title, p.url, p.body, p.score, p.reply_count, \
             c.name as community_name, u.user_name as author_name, p.created_at \
             FROM post p \
             INNER JOIN community c ON p.community_id = c.id \
             LEFT JOIN \"user\" u ON p.user_id = u.id \
             WHERE p.search_vector @@ {tsq} AND p.deleted = FALSE \
             ORDER BY ts_rank(p.search_vector, {tsq}) DESC, p.score DESC \
             LIMIT {limit} OFFSET {offset}",
            tsq = ts_query,
            limit = per_page,
            offset = offset
        ))
        .fetch_all(&pool)
        .await
        .unwrap_or_default();

        posts = rows
            .into_iter()
            .map(
                |(
                    id,
                    title,
                    url,
                    body,
                    score,
                    reply_count,
                    community_name,
                    author_name,
                    created_at,
                )| {
                    PostSearchResult {
                        id,
                        title,
                        url,
                        body,
                        score: score.into(),
                        reply_count: reply_count.into(),
                        community_name,
                        author_name,
                        created_at,
                    }
                },
            )
            .collect();
    }

    let mut comments = Vec::new();
    let mut total_comments: i64 = 0;
    if search_comments {
        total_comments = sqlx::query_scalar::<_, i64>(&format!(
            "SELECT COUNT(*) FROM post_reply \
             WHERE search_vector @@ {tsq} AND deleted = FALSE",
            tsq = ts_query
        ))
        .fetch_one(&pool)
        .await
        .unwrap_or(0);

        let rows: Vec<(
            i64,
            String,
            i64,
            String,
            String,
            i32,
            chrono::DateTime<chrono::Utc>,
        )> = sqlx::query_as(&format!(
            "SELECT pr.id, pr.body, pr.post_id, p.title as post_title, \
             u.user_name as author_name, pr.score, pr.created_at \
             FROM post_reply pr \
             INNER JOIN post p ON pr.post_id = p.id \
             LEFT JOIN \"user\" u ON pr.user_id = u.id \
             WHERE pr.search_vector @@ {tsq} AND pr.deleted = FALSE \
             ORDER BY ts_rank(pr.search_vector, {tsq}) DESC, pr.score DESC \
             LIMIT {limit} OFFSET {offset}",
            tsq = ts_query,
            limit = per_page,
            offset = offset
        ))
        .fetch_all(&pool)
        .await
        .unwrap_or_default();

        comments = rows
            .into_iter()
            .map(
                |(id, body, post_id, post_title, author_name, score, created_at)| {
                    CommentSearchResult {
                        id,
                        body,
                        post_id,
                        post_title,
                        author_name,
                        score: score.into(),
                        created_at,
                    }
                },
            )
            .collect();
    }

    let mut communities = Vec::new();
    let mut total_communities: i64 = 0;
    if search_communities {
        total_communities = sqlx::query_scalar::<_, i64>(&format!(
            "SELECT COUNT(*) FROM community \
             WHERE search_vector @@ {tsq} AND banned = FALSE",
            tsq = ts_query
        ))
        .fetch_one(&pool)
        .await
        .unwrap_or(0);

        let rows: Vec<(i64, String, String, Option<String>, i32, i32)> = sqlx::query_as(&format!(
            "SELECT id, name, title, description, post_count, subscriptions_count \
             FROM community \
             WHERE search_vector @@ {tsq} AND banned = FALSE \
             ORDER BY ts_rank(search_vector, {tsq}) DESC \
             LIMIT {limit} OFFSET {offset}",
            tsq = ts_query,
            limit = per_page,
            offset = offset
        ))
        .fetch_all(&pool)
        .await
        .unwrap_or_default();

        communities = rows
            .into_iter()
            .map(
                |(id, name, title, description, post_count, subscriptions_count)| {
                    CommunitySearchResult {
                        id,
                        name,
                        title,
                        description,
                        post_count: post_count.into(),
                        subscriptions_count: subscriptions_count.into(),
                    }
                },
            )
            .collect();
    }

    let mut users = Vec::new();
    let mut total_users: i64 = 0;
    if search_users {
        total_users = sqlx::query_scalar::<_, i64>(&format!(
            "SELECT COUNT(*) FROM \"user\" \
             WHERE search_vector @@ {tsq} AND banned = FALSE AND deleted = FALSE",
            tsq = ts_query
        ))
        .fetch_one(&pool)
        .await
        .unwrap_or(0);

        let rows: Vec<(i64, String, Option<String>, Option<String>, i32)> =
            sqlx::query_as(&format!(
                "SELECT id, user_name, title, about, post_count \
             FROM \"user\" \
             WHERE search_vector @@ {tsq} AND banned = FALSE AND deleted = FALSE \
             ORDER BY ts_rank(search_vector, {tsq}) DESC \
             LIMIT {limit} OFFSET {offset}",
                tsq = ts_query,
                limit = per_page,
                offset = offset
            ))
            .fetch_all(&pool)
            .await
            .unwrap_or_default();

        users = rows
            .into_iter()
            .map(
                |(id, user_name, title, about, post_count)| UserSearchResult {
                    id,
                    user_name,
                    title,
                    about,
                    post_count: post_count.into(),
                },
            )
            .collect();
    }

    Ok(Json(SearchResponse {
        posts,
        comments,
        communities,
        users,
        total: TotalCounts {
            posts: total_posts,
            comments: total_comments,
            communities: total_communities,
            users: total_users,
        },
    }))
}

/// GET /api/search/suggest — Autocomplete suggestions from community names, user names, and tags.
pub async fn suggest(
    State(pool): State<PgPool>,
    Query(params): Query<HashMap<String, String>>,
) -> AppResult<Json<Vec<SearchSuggestion>>> {
    let q = params.get("q").map(|s| s.trim()).unwrap_or("");

    if q.is_empty() {
        return Ok(Json(vec![]));
    }

    let pattern = format!("%{}%", q);
    let limit: i64 = 10;

    let mut suggestions = Vec::new();

    // Community name suggestions
    let community_names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM community WHERE name ILIKE $1 AND banned = FALSE ORDER BY name LIMIT $2",
    )
    .bind(&pattern)
    .bind(limit)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    for name in community_names {
        suggestions.push(SearchSuggestion {
            text: name,
            suggestion_type: "community".to_string(),
        });
    }

    // User name suggestions
    let user_names: Vec<String> = sqlx::query_scalar(
        "SELECT user_name FROM \"user\" WHERE user_name ILIKE $1 AND banned = FALSE AND deleted = FALSE ORDER BY user_name LIMIT $2",
    )
    .bind(&pattern)
    .bind(limit)
    .fetch_all(&pool)
    .await
    .unwrap_or_default();

    for name in user_names {
        suggestions.push(SearchSuggestion {
            text: name,
            suggestion_type: "user".to_string(),
        });
    }

    // Tag suggestions
    let tag_names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM tag WHERE name ILIKE $1 ORDER BY name LIMIT $2")
            .bind(&pattern)
            .bind(limit)
            .fetch_all(&pool)
            .await
            .unwrap_or_default();

    for name in tag_names {
        suggestions.push(SearchSuggestion {
            text: name,
            suggestion_type: "tag".to_string(),
        });
    }

    Ok(Json(suggestions))
}
