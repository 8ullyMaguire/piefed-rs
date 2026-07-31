use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::Json;
use regex::Regex;
use serde::Serialize;
use sqlx::PgPool;

use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct HashtagItem {
    pub name: String,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct TrendingResponse {
    pub hashtags: Vec<HashtagItem>,
}

// ---------------------------------------------------------------------------
// Regex for extracting #hashtags from post bodies
// ---------------------------------------------------------------------------

/// Compiled once via `std::sync::LazyLock` (stabilised in Rust 1.80).
/// Matches a `#` immediately followed by one or more word characters.
fn hashtag_re() -> &'static Regex {
    use std::sync::LazyLock;
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"#(\w+)").expect("valid hashtag regex"));
    &RE
}

/// Extract unique, lowercased hashtag names from a text body.
fn extract_hashtags(body: &str) -> Vec<String> {
    let re = hashtag_re();
    let mut seen = HashMap::new();
    for cap in re.captures_iter(body) {
        let tag = cap[1].to_lowercase();
        *seen.entry(tag).or_insert(0i64) += 1;
    }
    // Return unique tags (counts aggregated at SQL level)
    seen.into_keys().collect()
}

// ---------------------------------------------------------------------------
// GET /api/hashtags/trending
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct TrendingQuery {
    /// Number of days to look back (default 7)
    pub days: Option<i64>,
    /// Max hashtags to return (default 20)
    pub limit: Option<i64>,
}

use serde::Deserialize;

pub async fn trending(
    State(pool): State<PgPool>,
    Query(params): Query<TrendingQuery>,
) -> AppResult<Json<TrendingResponse>> {
    let days = params.days.unwrap_or(7).max(1);
    let limit = params.limit.unwrap_or(20).clamp(1, 100);

    // Fetch recent non-deleted post bodies
    let rows = sqlx::query_scalar::<_, Option<String>>(
        r#"
        SELECT body
        FROM post
        WHERE deleted = FALSE
          AND body IS NOT NULL
          AND posted_at >= NOW() - make_interval(days => $1::float)
        ORDER BY posted_at DESC
        LIMIT 5000
        "#,
    )
    .bind(days)
    .fetch_all(&pool)
    .await?;

    // Count hashtags across all fetched bodies
    let mut counts: HashMap<String, i64> = HashMap::new();
    for body_opt in &rows {
        if let Some(body) = body_opt {
            for tag in extract_hashtags(body) {
                *counts.entry(tag).or_insert(0) += 1;
            }
        }
    }

    // Sort by count descending, take top N
    let mut sorted: Vec<(String, i64)> = counts.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1));
    sorted.truncate(limit as usize);

    let hashtags = sorted
        .into_iter()
        .map(|(name, count)| HashtagItem { name, count })
        .collect();

    Ok(Json(TrendingResponse { hashtags }))
}

// ---------------------------------------------------------------------------
// GET /api/hashtags/search
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    /// Search term to match against hashtag names
    pub q: String,
}

pub async fn search(
    State(pool): State<PgPool>,
    Query(params): Query<SearchQuery>,
) -> AppResult<Json<TrendingResponse>> {
    let term = params.q.trim().to_lowercase();
    if term.is_empty() {
        return Err(AppError::Validation("Search term cannot be empty".into()));
    }

    // We search recent post bodies (last 30 days) for hashtags matching the
    // prefix/substring, aggregate, and return sorted by frequency.
    let rows = sqlx::query_scalar::<_, Option<String>>(
        r#"
        SELECT body
        FROM post
        WHERE deleted = FALSE
          AND body IS NOT NULL
          AND posted_at >= NOW() - INTERVAL '30 days'
        ORDER BY posted_at DESC
        LIMIT 5000
        "#,
    )
    .fetch_all(&pool)
    .await?;

    let mut counts: HashMap<String, i64> = HashMap::new();
    for body_opt in &rows {
        if let Some(body) = body_opt {
            for tag in extract_hashtags(body) {
                if tag.contains(&term) {
                    *counts.entry(tag).or_insert(0) += 1;
                }
            }
        }
    }

    let mut sorted: Vec<(String, i64)> = counts.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1));
    sorted.truncate(20);

    let hashtags = sorted
        .into_iter()
        .map(|(name, count)| HashtagItem { name, count })
        .collect();

    Ok(Json(TrendingResponse { hashtags }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_hashtags_basic() {
        let tags = extract_hashtags("Hello #rust and #axum are great #rust");
        assert!(tags.contains(&"rust".to_string()));
        assert!(tags.contains(&"axum".to_string()));
    }

    #[test]
    fn test_extract_hashtags_empty() {
        let tags = extract_hashtags("No hashtags here");
        assert!(tags.is_empty());
    }

    #[test]
    fn test_extract_hashtags_case_folding() {
        let tags = extract_hashtags("#Rust is #RUST");
        // Both become "rust" (lowercased), but extract_hashtags returns
        // unique names; counting is done externally.
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0], "rust");
    }

    #[test]
    fn test_extract_hashtags_unicode_word_chars() {
        let tags = extract_hashtags("Check #café and #日本語");
        assert!(tags.len() >= 2);
    }

    #[test]
    fn test_hashtag_item_serialize() {
        let item = HashtagItem {
            name: "test".to_string(),
            count: 42,
        };
        let json = serde_json::to_string(&item).unwrap();
        assert!(json.contains("\"name\":\"test\""));
        assert!(json.contains("\"count\":42"));
    }
}
