use axum::{extract::State, Json};
use serde::Serialize;
use sqlx::PgPool;

#[derive(Debug, Serialize)]
pub struct HashtagResponse {
    pub name: String,
    pub post_count: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct HashtagRow {
    name: String,
    post_count: i64,
}

pub async fn trending(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<HashtagResponse>>, (axum::http::StatusCode, String)> {
    let hashtags = sqlx::query_as::<_, HashtagRow>(
        r#"
        SELECT name, post_count
        FROM hashtags
        ORDER BY post_count DESC
        LIMIT 20
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(hashtags.into_iter().map(|h| HashtagResponse {
        name: h.name,
        post_count: h.post_count,
    }).collect()))
}

pub async fn search(
    State(pool): State<PgPool>,
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<HashtagResponse>>, (axum::http::StatusCode, String)> {
    let q = params.get("q")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing q".to_string()))?;
    let search_term = format!("%{}%", q);

    let hashtags = sqlx::query_as::<_, HashtagRow>(
        r#"
        SELECT name, post_count
        FROM hashtags
        WHERE name ILIKE $1
        ORDER BY post_count DESC
        LIMIT 20
        "#
    )
    .bind(&search_term)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(hashtags.into_iter().map(|h| HashtagResponse {
        name: h.name,
        post_count: h.post_count,
    }).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hashtag_response_serialize() {
        let resp = HashtagResponse {
            name: "rust".to_string(),
            post_count: 100,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains(""name":"rust""));
    }
}
