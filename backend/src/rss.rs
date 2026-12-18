use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sqlx::PgPool;

use crate::error::{AppError, AppResult};

/// Upstream `calculate_rss_cache_timeout`: average gap between posts / 3,
/// clamped to 10 minutes–6 hours; 3600 when fewer than two timestamps.
fn calculate_rss_cache_timeout(mut timestamps: Vec<chrono::DateTime<chrono::Utc>>) -> i64 {
    if timestamps.len() < 2 {
        return 3600;
    }
    timestamps.sort();
    let total: f64 = timestamps
        .windows(2)
        .map(|w| (w[1] - w[0]).num_milliseconds() as f64 / 1000.0)
        .sum();
    let average = total / (timestamps.len() - 1) as f64;
    ((average / 3.0) as i64).clamp(600, 21600)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Escape a string for safe inclusion in XML text content.
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Format a `chrono::DateTime<Utc>` to RFC 2822 (RSS `<pubDate>` format).
fn rfc2822(dt: chrono::DateTime<chrono::Utc>) -> String {
    dt.format("%a, %d %b %Y %H:%M:%S +0000").to_string()
}

/// Build a complete RSS 2.0 XML document from channel metadata and items.
fn build_rss_xml(title: &str, link: &str, description: &str, items: Vec<RssItem>) -> String {
    let mut xml = String::with_capacity(4096);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\">\n");
    xml.push_str("<channel>\n");
    xml.push_str(&format!("  <title>{}</title>\n", xml_escape(title)));
    xml.push_str(&format!("  <link>{}</link>\n", xml_escape(link)));
    xml.push_str(&format!(
        "  <description>{}</description>\n",
        xml_escape(description)
    ));
    xml.push_str(&format!(
        "  <atom:link href=\"{link}\" rel=\"self\" type=\"application/rss+xml\"/>\n"
    ));

    for item in &items {
        xml.push_str("  <item>\n");
        xml.push_str(&format!("    <title>{}</title>\n", xml_escape(&item.title)));
        if let Some(ref url) = item.link {
            xml.push_str(&format!("    <link>{}</link>\n", xml_escape(url)));
            xml.push_str(&format!(
                "    <guid isPermaLink=\"true\">{}</guid>\n",
                xml_escape(url)
            ));
        } else {
            xml.push_str(&format!(
                "    <guid isPermaLink=\"false\">{}</guid>\n",
                xml_escape(&item.guid)
            ));
        }
        if let Some(ref desc) = item.description {
            xml.push_str(&format!(
                "    <description><![CDATA[{}]]></description>\n",
                desc
            ));
        }
        xml.push_str(&format!(
            "    <author>{}</author>\n",
            xml_escape(&item.author)
        ));
        xml.push_str(&format!(
            "    <pubDate>{}</pubDate>\n",
            rfc2822(item.pub_date)
        ));
        xml.push_str("  </item>\n");
    }

    xml.push_str("</channel>\n");
    xml.push_str("</rss>\n");
    xml
}

struct RssItem {
    title: String,
    link: Option<String>,
    guid: String,
    description: Option<String>,
    author: String,
    pub_date: chrono::DateTime<chrono::Utc>,
}

// Row types for community RSS
#[derive(FromRow)]
struct CommunityRow {
    id: i64,
    name: String,
    title: Option<String>,
    description: Option<String>,
}

#[derive(FromRow)]
struct PostRow {
    id: i64,
    title: String,
    body: Option<String>,
    url: Option<String>,
    slug: Option<String>,
    posted_at: chrono::DateTime<chrono::Utc>,
    created_at: chrono::DateTime<chrono::Utc>,
    author: Option<String>,
}

use sqlx::FromRow;

// ---------------------------------------------------------------------------
// GET /api/communities/:name/rss
// ---------------------------------------------------------------------------

pub async fn community_feed(
    State(pool): State<PgPool>,
    Path(name): Path<String>,
) -> AppResult<impl IntoResponse> {
    // Fetch the community
    let community = sqlx::query_as::<_, CommunityRow>(
        "SELECT id, name, title, description FROM community WHERE name = $1",
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Community '{}' not found", name)))?;

    let base = std::env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string());
    let channel_link = format!("https://{}/community/{}", base, community.name);

    // Fetch last 50 posts
    let rows = sqlx::query_as::<_, PostRow>(
        r#"
        SELECT
            p.id,
            p.title,
            p.body,
            p.url,
            p.slug,
            p.posted_at,
            p.created_at,
            u.user_name AS author
        FROM post p
        LEFT JOIN "user" u ON u.id = p.user_id
        WHERE p.community_id = $1
          AND p.deleted = FALSE
        ORDER BY p.posted_at DESC
        LIMIT 50
        "#,
    )
    .bind(community.id)
    .fetch_all(&pool)
    .await?;

    let cache_timeout = calculate_rss_cache_timeout(rows.iter().map(|r| r.created_at).collect());
    let items: Vec<RssItem> = rows
        .into_iter()
        .map(|r| {
            let id_str = r.id.to_string();
            let post_url = r.url.clone().unwrap_or_else(|| {
                let slug = r.slug.as_deref().unwrap_or(&id_str);
                format!(
                    "https://{}/community/{}/post/{}",
                    base, community.name, slug
                )
            });
            RssItem {
                title: r.title,
                link: Some(post_url),
                guid: format!("https://{}/post/{}", base, r.id),
                description: r.body,
                author: r.author.unwrap_or_else(|| "unknown".to_string()),
                pub_date: r.posted_at,
            }
        })
        .collect();

    let xml = build_rss_xml(
        &community.title.unwrap_or_else(|| community.name.clone()),
        &channel_link,
        community
            .description
            .as_deref()
            .unwrap_or("Community posts"),
        items,
    );

    let mut response = Response::new(xml);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        "application/rss+xml; charset=utf-8"
            .parse()
            .expect("valid header value"),
    );
    response.headers_mut().insert(
        header::ETAG,
        format!("{}_{}", community.id, crate::site_activity::site_last_active())
            .parse()
            .expect("valid etag"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        format!("public, max-age={cache_timeout}")
            .parse()
            .expect("valid cache-control"),
    );
    Ok(response)
}

// ---------------------------------------------------------------------------
// GET /api/users/:username/rss
// ---------------------------------------------------------------------------

#[derive(FromRow)]
struct UserRow {
    id: i64,
    user_name: String,
    about: Option<String>,
}

#[derive(FromRow)]
struct UserPostRow {
    id: i64,
    title: String,
    body: Option<String>,
    url: Option<String>,
    slug: Option<String>,
    posted_at: chrono::DateTime<chrono::Utc>,
    created_at: chrono::DateTime<chrono::Utc>,
    community_name: Option<String>,
}

pub async fn user_feed(
    State(pool): State<PgPool>,
    Path(username): Path<String>,
) -> AppResult<impl IntoResponse> {
    // Fetch the user
    let user = sqlx::query_as::<_, UserRow>(
        r#"SELECT id, user_name, about FROM "user" WHERE user_name = $1"#,
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User '{}' not found", username)))?;

    let base = std::env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string());
    let channel_link = format!("https://{}/user/{}", base, user.user_name);

    // Fetch last 50 posts by this user
    let rows = sqlx::query_as::<_, UserPostRow>(
        r#"
        SELECT
            p.id,
            p.title,
            p.body,
            p.url,
            p.slug,
            p.posted_at,
            p.created_at,
            c.name AS community_name
        FROM post p
        LEFT JOIN community c ON c.id = p.community_id
        WHERE p.user_id = $1
          AND p.deleted = FALSE
        ORDER BY p.posted_at DESC
        LIMIT 50
        "#,
    )
    .bind(user.id)
    .fetch_all(&pool)
    .await?;

    let cache_timeout = calculate_rss_cache_timeout(rows.iter().map(|r| r.created_at).collect());
    let items: Vec<RssItem> = rows
        .into_iter()
        .map(|r| {
            let post_url = r.url.clone().unwrap_or_else(|| {
                let id_str = r.id.to_string();
                let slug = r.slug.as_deref().unwrap_or(&id_str);
                let community = r.community_name.as_deref().unwrap_or("unknown");
                format!("https://{}/community/{}/post/{}", base, community, slug)
            });
            RssItem {
                title: r.title,
                link: Some(post_url),
                guid: format!("https://{}/post/{}", base, r.id),
                description: r.body,
                author: user.user_name.clone(),
                pub_date: r.posted_at,
            }
        })
        .collect();

    let xml = build_rss_xml(
        &format!("Posts by {}", user.user_name),
        &channel_link,
        user.about.as_deref().unwrap_or("User's posts"),
        items,
    );

    let mut response = Response::new(xml);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        "application/rss+xml; charset=utf-8"
            .parse()
            .expect("valid header value"),
    );
    response.headers_mut().insert(
        header::ETAG,
        format!("{}_{}", user.id, crate::site_activity::site_last_active())
            .parse()
            .expect("valid etag"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        format!("public, max-age={cache_timeout}")
            .parse()
            .expect("valid cache-control"),
    );
    Ok(response)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_xml_escape() {
        assert_eq!(xml_escape("a & b < c > d"), "a &amp; b &lt; c &gt; d");
        assert_eq!(xml_escape(r#""hello""#), "&quot;hello&quot;");
    }

    #[test]
    fn test_rfc2822_format() {
        use chrono::{TimeZone, Utc};
        let dt = Utc.with_ymd_and_hms(2025, 6, 15, 12, 30, 0).unwrap();
        let s = rfc2822(dt);
        assert!(s.contains("Sun, 15 Jun 2025"));
        assert!(s.contains("+0000"));
    }

    #[test]
    fn test_build_rss_xml_structure() {
        use chrono::Utc;
        let items = vec![RssItem {
            title: "Test Post".to_string(),
            link: Some("https://example.com/post/1".to_string()),
            guid: "https://example.com/post/1".to_string(),
            description: Some("Hello world".to_string()),
            author: "alice".to_string(),
            pub_date: Utc::now(),
        }];
        let xml = build_rss_xml("Test", "https://example.com", "Desc", items);
        assert!(xml.contains("<?xml version=\"1.0\""));
        assert!(xml.contains("<rss version=\"2.0\""));
        assert!(xml.contains("<title>Test</title>"));
        assert!(xml.contains("Test Post"));
        assert!(xml.contains("</rss>"));
    }
}
