use axum::{extract::State, Json};
use sqlx::PgPool;
use serde_json::json;

#[derive(Debug, sqlx::FromRow)]
struct UserRow {
    id: String,
    username: String,
}

#[derive(Debug, sqlx::FromRow)]
struct CommunityRow {
    id: String,
    name: String,
    title: String,
}

pub async fn actor(
    State(pool): State<PgPool>,
    axum::extract::Path(username): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let user = sqlx::query_as::<_, UserRow>(
        r#"SELECT id, username FROM users WHERE username = $1"#
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "User not found".to_string()))?;

    Ok(Json(json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("https://example.com/user/{}", user.id),
        "type": "Person",
        "preferredUsername": user.username,
        "inbox": format!("https://example.com/user/{}/inbox", user.id),
        "outbox": format!("https://example.com/user/{}/outbox", user.id),
        "following": format!("https://example.com/user/{}/following", user.id),
        "followers": format!("https://example.com/user/{}/followers", user.id),
    })))
}

pub async fn community_actor(
    State(pool): State<PgPool>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let community = sqlx::query_as::<_, CommunityRow>(
        r#"SELECT id, name, title FROM communities WHERE name = $1"#
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Community not found".to_string()))?;

    Ok(Json(json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("https://example.com/community/{}", community.id),
        "type": "Group",
        "preferredUsername": community.name,
        "name": community.title,
        "inbox": format!("https://example.com/community/{}/inbox", community.id),
        "outbox": format!("https://example.com/community/{}/outbox", community.id),
    })))
}

pub async fn webfinger(
    axum::extract::Query(params): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let resource = params.get("resource")
        .ok_or((axum::http::StatusCode::BAD_REQUEST, "Missing resource".to_string()))?;

    let parts: Vec<&str> = resource.split('@').collect();
    if parts.len() != 2 {
        return Err((axum::http::StatusCode::BAD_REQUEST, "Invalid resource format".to_string()));
    }

    let username = parts[0];
    let domain = parts[1];

    Ok(Json(json!({
        "subject": resource,
        "aliases": [format!("https://{}/user/{}", domain, username)],
        "links": [{
            "rel": "self",
            "type": "application/activity+json",
            "href": format!("https://{}/user/{}", domain, username)
        }]
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_webfinger_format() {
        let resource = "user@example.com";
        let parts: Vec<&str> = resource.split('@').collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], "user");
        assert_eq!(parts[1], "example.com");
    }
}
