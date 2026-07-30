use axum::{extract::{State, Query}, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub q: String,
    pub _community_id: Option<String>,
    pub _sort: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct SearchResult {
    pub posts: Vec<PostSearchResult>,
    pub communities: Vec<CommunitySearchResult>,
}

#[derive(Debug, Serialize)]
pub struct PostSearchResult {
    pub id: String,
    pub title: String,
    pub body: Option<String>,
    pub community_name: String,
    pub score: i64,
}

#[derive(Debug, Serialize)]
pub struct CommunitySearchResult {
    pub id: String,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct PostSearchRow {
    id: String,
    title: String,
    body: Option<String>,
    community_name: String,
    score: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct CommunitySearchRow {
    id: String,
    name: String,
    title: String,
    description: Option<String>,
}

pub async fn search(
    State(pool): State<PgPool>,
    Query(params): Query<SearchQuery>,
) -> Result<Json<SearchResult>, (axum::http::StatusCode, String)> {
    let limit = params.limit.unwrap_or(20);
    let search_term = format!("%{}%", params.q);

    // Search posts
    let posts = sqlx::query_as::<_, PostSearchRow>(
        r#"
        SELECT p.id, p.title, p.body, c.name as community_name,
               COALESCE(SUM(v.value), 0) as score
        FROM posts p
        JOIN communities c ON p.community_id = c.id
        LEFT JOIN votes v ON p.id = v.post_id
        WHERE p.title ILIKE $1 OR p.body ILIKE $1
        GROUP BY p.id, c.name
        ORDER BY score DESC
        LIMIT $2
        "#
    )
    .bind(&search_term)
    .bind(limit)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Search communities
    let communities = sqlx::query_as::<_, CommunitySearchRow>(
        r#"
        SELECT id, name, title, description
        FROM communities
        WHERE name ILIKE $1 OR title ILIKE $1 OR description ILIKE $1
        ORDER BY name
        LIMIT $2
        "#
    )
    .bind(&search_term)
    .bind(limit)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(SearchResult {
        posts: posts.into_iter().map(|p| PostSearchResult {
            id: p.id,
            title: p.title,
            body: p.body,
            community_name: p.community_name,
            score: p.score,
        }).collect(),
        communities: communities.into_iter().map(|c| CommunitySearchResult {
            id: c.id,
            name: c.name,
            title: c.title,
            description: c.description,
        }).collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_search_query_deserialize() {
        let json = r#"{"q": "rust programming", "limit": 10}"#;
        let query: SearchQuery = serde_json::from_str(json).unwrap();
        assert_eq!(query.q, "rust programming");
        assert_eq!(query.limit, Some(10));
    }
}
