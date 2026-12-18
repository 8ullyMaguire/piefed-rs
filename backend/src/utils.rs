//! pyfedi `app/utils.py` helpers whose v1.9.8 behaviour was absent from the
//! port: URL kind predicates, notable accounts, emoji filter patterns and
//! ActivityStreams polymorphic type matching.

use serde_json::Value;
use sqlx::PgPool;

use crate::error::AppResult;

const IMAGE_EXTENSIONS: &[&str] = &[
    ".jpg",
    ".jpeg",
    ".jxl",
    ".png",
    ".gif",
    ".bmp",
    ".tiff",
    ".webp",
    ".avif",
    ".svg+xml",
];

fn lower_path(url: &str) -> String {
    let trimmed = url.trim();
    let without_fragment = trimmed.split('#').next().unwrap_or(trimmed);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    // Keep the scheme's "://" while dropping authority case only via lowercasing
    // the whole suffix; path matching is case-insensitive upstream.
    without_query.to_ascii_lowercase()
}

/// `is_image_url` (app/utils.py:255): None and '' are False; an extension on the
/// parsed URL path selects the common image types.
pub fn is_image_url(url: Option<&str>) -> bool {
    let Some(url) = url.filter(|u| !u.is_empty()) else {
        return false;
    };
    let path = lower_path(url);
    IMAGE_EXTENSIONS.iter().any(|ext| path.ends_with(ext))
}

/// `is_video_url` (app/utils.py:277): None and '' are False; only .mp4/.webm.
pub fn is_video_url(url: Option<&str>) -> bool {
    let Some(url) = url.filter(|u| !u.is_empty()) else {
        return false;
    };
    let path = lower_path(url);
    path.ends_with(".mp4") || path.ends_with(".webm")
}

/// `activity_is_type` (app/utils.py:5263): `type` is usually a string but the
/// ActivityStreams vocabulary permits an array of strings; match either form
/// against a requested string or set.
pub fn activity_is_type(obj: &Value, types: &[&str]) -> bool {
    match obj.get("type") {
        Some(Value::String(s)) => types.iter().any(|t| *t == s),
        Some(Value::Array(items)) => items.iter().any(|item| {
            item.as_str()
                .map(|s| types.iter().any(|t| *t == s))
                .unwrap_or(false)
        }),
        _ => false,
    }
}

/// Parse `notable.txt`: each non-empty line is an actor URL; upstream takes the
/// segment after `/u/`, lowercases it, and sorts the resulting usernames.
pub fn parse_notable_accounts(contents: &str) -> Vec<String> {
    let mut names: Vec<String> = contents
        .split('\n')
        .map(|line| {
            let line = line.trim();
            let name = line.split("/u/").last().unwrap_or(line);
            name.to_lowercase()
        })
        .filter(|s| !s.is_empty())
        .collect();
    names.sort();
    names
}

/// `get_notable_accounts` (app/utils.py:5281): reads notable.txt; any error is
/// an empty list rather than an app failure. `NOTABLE_FILE` lets hosts place the
/// file outside the working directory (upstream reads it relative to app root).
pub fn get_notable_accounts() -> Vec<String> {
    let path = std::env::var("NOTABLE_FILE").unwrap_or_else(|_| "notable.txt".to_string());
    std::fs::read_to_string(path)
        .map(|contents| parse_notable_accounts(&contents))
        .unwrap_or_default()
}

/// `emoji_filter_conditions` (app/utils.py:1205): one pattern per non-empty
/// line of the `emoji_filter` setting; an emoji whose image URL contains any
/// pattern is excluded (upstream's `~Emoji.url.like('%pattern%')`).
pub async fn emoji_filter_conditions(pool: &PgPool) -> AppResult<Vec<String>> {
    let filter: Option<String> =
        sqlx::query_scalar("SELECT emoji_filter FROM settings ORDER BY id LIMIT 1")
            .fetch_optional(pool)
            .await?
            .flatten();
    Ok(filter
        .unwrap_or_default()
        .split('\n')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect())
}

/// Apply `emoji_filter_conditions`: SQL LIKE '%pattern%' is a substring match
/// (Postgres LIKE is case-sensitive).
pub fn emoji_allowed(url: &str, patterns: &[String]) -> bool {
    !patterns.iter().any(|p| url.contains(p))
}

/// `in_sorted_list` (app/utils.py:3079): binary search membership in a sorted
/// list, the shape upstream stores user-details id arrays in.
pub fn in_sorted_list<T: Ord>(arr: &[T], target: &T) -> bool {
    arr.binary_search(target).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_and_video_predicates_are_none_and_empty_safe() {
        assert!(!is_image_url(None));
        assert!(!is_image_url(Some("")));
        assert!(!is_video_url(None));
        assert!(!is_video_url(Some("")));
        assert!(is_image_url(Some("https://example.com/a.JPG?size=large")));
        assert!(is_image_url(Some(
            "https://example.com/a.svg+xml#frag"
        )));
        assert!(is_image_url(Some("https://example.com/a.avif")));
        assert!(!is_image_url(Some("https://example.com/a.mp4")));
        assert!(is_video_url(Some("https://example.com/a.WebM?x=1")));
        assert!(is_video_url(Some("https://example.com/a.mp4")));
        assert!(!is_video_url(Some("https://example.com/a.png")));
        assert!(!is_video_url(Some("https://example.com/video")));
    }

    #[test]
    fn activity_is_type_accepts_string_and_array_forms() {
        let s = serde_json::json!({"type": "Group"});
        assert!(activity_is_type(&s, &["Group"]));
        assert!(!activity_is_type(&s, &["Page", "Note"]));
        let arr = serde_json::json!({"type": ["Page", "Note"]});
        assert!(activity_is_type(&arr, &["Note"]));
        assert!(activity_is_type(&arr, &["Create", "Page"]));
        assert!(!activity_is_type(&arr, &["Group"]));
        assert!(!activity_is_type(&serde_json::json!({}), &["Group"]));
    }

    #[test]
    fn notable_accounts_take_u_segment_lowercase_and_sort() {
        let parsed = parse_notable_accounts(
            "https://lemmy.world/u/Zed\n\nhttps://example.org/u/alice\nnotaurl\n",
        );
        assert_eq!(parsed, vec!["alice", "notaurl", "zed"]);
    }

    #[test]
    fn emoji_filter_matches_substrings_and_ignores_blank_lines() {
        let patterns = vec!["bad.example".to_string(), "/spam/".to_string()];
        assert!(!emoji_allowed("https://bad.example/e.png", &patterns));
        assert!(!emoji_allowed("https://cdn.test/spam/e.png", &patterns));
        assert!(emoji_allowed("https://cdn.test/ok/e.png", &patterns));
        assert!(emoji_allowed("anything", &[]));
    }

    #[test]
    fn in_sorted_list_uses_sorted_membership() {
        let arr = [1, 3, 5, 7];
        assert!(in_sorted_list(&arr, &3));
        assert!(!in_sorted_list(&arr, &4));
        assert!(!in_sorted_list::<i32>(&[], &1));
    }
}
