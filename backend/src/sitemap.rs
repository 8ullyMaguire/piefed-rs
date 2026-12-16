//! `GET /sitemap.xml` — the port of pyfedi `app/main/routes.py:608`.
//!
//! Upstream renders the newest 500 indexable posts as a `urlset`. The route was
//! missing here, so the SPA catch-all answered `index.html` with HTTP 200 and a
//! crawler read an error page as an empty sitemap (estate backlog row 447).

use axum::{
    body::Body,
    extract::State,
    http::{header, StatusCode},
    response::Response,
};
use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use sqlx::{FromRow, PgPool};

use crate::error::AppResult;

#[derive(Debug, FromRow)]
struct SitemapRow {
    id: i64,
    slug: Option<String>,
    lastmod: DateTime<Utc>,
}

/// The document, not a page: it must never reach the SPA fallback.
pub async fn sitemap_xml(State(pool): State<PgPool>) -> AppResult<Response> {
    // Upstream hard-codes `instance_id == 1`. That id is not 1 on this instance:
    // `post::local_instance_id` resolves the local row by the published domain,
    // which is the same identity `ensure_local_instance` records.
    let local_id = crate::post::local_instance_id(&pool).await?;
    let rows = sqlx::query_as::<_, SitemapRow>(
        r#"
        SELECT p.id, p.slug, COALESCE(p.edited_at, p.posted_at) AS lastmod
        FROM post p
        WHERE p.from_bot = FALSE
          AND p.deleted = FALSE
          AND p.status > 0
          AND p.indexable = TRUE
          AND ($1::bigint IS NULL OR p.instance_id = $1)
        ORDER BY p.posted_at DESC
        LIMIT 500
        "#,
    )
    .bind(local_id)
    .fetch_all(&pool)
    .await?;

    let mut response = Response::new(Body::from(render_sitemap(
        &crate::activitypub::base_url(),
        &rows,
    )));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        "application/xml; charset=utf-8"
            .parse()
            .expect("valid content type"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        "public, max-age=600".parse().expect("valid cache control"),
    );
    Ok(response)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_sitemap(base: &str, rows: &[SitemapRow]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    let base = base.trim_end_matches('/');
    for row in rows {
        // Upstream's `post.slug` is already an absolute path
        // (`/c/community@domain/p/{id}/{title}`). The port's is a bare title
        // slug (`post.rs:1772`), which is not a path — fall back to the stable
        // permalink the app actually serves in that case.
        let path = match row.slug.as_deref() {
            Some(slug) if slug.starts_with('/') => slug.to_string(),
            _ => format!("/post/{}", row.id),
        };
        xml.push_str(&format!(
            "  <url>\n    <loc>{}</loc>\n    <lastmod>{}</lastmod>\n  </url>\n",
            xml_escape(&format!("{}{}", base, path)),
            row.lastmod.to_rfc3339_opts(SecondsFormat::Secs, true),
        ));
    }
    xml.push_str("</urlset>\n");
    xml
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    fn row(id: i64, slug: Option<&str>) -> SitemapRow {
        SitemapRow {
            id,
            slug: slug.map(str::to_string),
            lastmod: Utc.with_ymd_and_hms(2026, 11, 2, 9, 18, 0).unwrap(),
        }
    }

    #[test]
    fn renders_a_urlset_of_absolute_permalinks() {
        let rows = vec![
            row(7, Some("welcome-to-piefed-rs")),
            row(3, Some("/c/foo@example.com/p/3/bar")),
            row(17, None),
        ];
        let xml = render_sitemap("https://piefed.example.com/", &rows);

        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(xml.contains("<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">"));
        assert!(xml.contains("<loc>https://piefed.example.com/post/7</loc>"));
        assert!(xml.contains("<loc>https://piefed.example.com/c/foo@example.com/p/3/bar</loc>"));
        assert!(xml.contains("<loc>https://piefed.example.com/post/17</loc>"));
        assert!(xml.contains("<lastmod>2026-11-02T09:18:00Z</lastmod>"));
        assert!(xml.trim_end().ends_with("</urlset>"));
        assert!(!xml.contains("<html"), "an HTML shell is not a sitemap");
    }

    #[test]
    fn escapes_xml_metacharacters_in_locs() {
        let xml = render_sitemap(
            "https://piefed.example.com",
            &[row(1, Some("/c/a&b/p/1/x<y"))],
        );
        assert!(xml.contains("/c/a&amp;b/p/1/x&lt;y"));
    }

    /// The handler cannot reach a database in a unit test, but a *missing*
    /// route would answer 200 with the SPA shell. That is the failure this
    /// catches: the sitemap path must be owned by the handler.
    #[tokio::test]
    async fn route_is_registered_ahead_of_the_spa_fallback() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://invalid:invalid@127.0.0.1:1/none")
            .expect("a lazy pool does not connect");
        let response = crate::build_router(pool)
            .oneshot(
                Request::builder()
                    .uri("/sitemap.xml")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_ne!(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/html; charset=utf-8"),
            "the SPA fallback must not own /sitemap.xml"
        );
    }
}
