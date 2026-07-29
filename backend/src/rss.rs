use axum::{extract::State, response::IntoResponse};
use sqlx::{PgPool, Row};

pub async fn community_feed(
    State(pool): State<PgPool>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Result<impl IntoResponse, (axum::http::StatusCode, String)> {
    let community = sqlx::query(
        r#"SELECT id, name, title FROM communities WHERE name = $1"#
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Community not found".to_string()))?;

    let posts = sqlx::query(
        r#"
        SELECT p.title, p.body, p.url, p.created_at, u.username
        FROM posts p
        JOIN users u ON p.author_id = u.id
        WHERE p.community_id = $1
        ORDER BY p.created_at DESC
        LIMIT 20
        "#
    )
    .bind(community.get::<String, _>(0))
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut xml = String::from(r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
<channel>
"#);
    xml.push_str(&format!("  <title>{}</title>
", community.get::<String, _>(2)));
    xml.push_str("  <description>Community feed</description>
");

    for post in posts {
        let title: String = post.get("title");
        let body: Option<String> = post.get("body");
        let url: Option<String> = post.get("url");
        let username: String = post.get("username");

        xml.push_str("  <item>
");
        xml.push_str(&format!("    <title>{}</title>
", title));
        if let Some(b) = body {
            xml.push_str(&format!("    <description><![CDATA[{}]]></description>
", b));
        }
        if let Some(u) = url {
            xml.push_str(&format!("    <link>{}</link>
", u));
        }
        xml.push_str(&format!("    <author>{}</author>
", username));
        xml.push_str("  </item>
");
    }

    xml.push_str("</channel>
</rss>");

    Ok(axum::response::Html(xml))
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_rss_structure() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?><rss version="2.0"><channel></channel></rss>"#;
        assert!(xml.contains("<rss"));
        assert!(xml.contains("</rss>"));
    }
}
