use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// ActivityStreams JSON-LD context
// ---------------------------------------------------------------------------

fn activitystreams_context() -> Value {
    json!([
        "https://www.w3.org/ns/activitystreams",
        {
            "manuallyApprovesFollowers": "as:manuallyApprovesFollowers",
            "toot": "http://joinmastodon.org/ns#",
            "featured": "toot:featured",
            "discoverable": "toot:discoverable",
            "sensitive": "as:sensitive",
            "Hashtag": "as:Hashtag",
            "quoteUrl": "as:quoteUrl",
            "atomUri": "as:atomUri",
            "inReplyToAtomUri": "as:inReplyToAtomUri",
            "conversation": "as:conversation",
            "contentMap": "as:contentMap",
            "tagMap": "as:tagMap",
            "likes": "as:likes",
            "shares": "as:shares",
            "likesCount": "as:likesCount",
            "sharesCount": "as:sharesCount",
            "fedibird:visibility": "fedibird:visibility",
            "fedibird:confirmation": "fedibird:confirmation",
            "fedibird:date": "fedibird:date",
            "toot:blurhash": "toot:blurhash",
            "toot:scope": "toot:scope",
            "schema": "http://schema.org#",
            " PropertyValue": "schema:PropertyValue",
            "value": "schema:value"
        }
    ])
}

// ---------------------------------------------------------------------------
// Domain helper — reads DOMAIN env var
// ---------------------------------------------------------------------------

fn domain() -> String {
    std::env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string())
}

fn base_url() -> String {
    format!("https://{}", domain())
}

// ---------------------------------------------------------------------------
// Row types
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct UserActorRow {
    id: i64,
    user_name: String,
    about: Option<String>,
    public_key: Option<String>,
    ap_preferred_username: Option<String>,
    ap_public_url: Option<String>,
    ap_followers_url: Option<String>,
    ap_inbox_url: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct CommunityActorRow {
    id: i64,
    name: String,
    title: Option<String>,
    description: Option<String>,
    public_key: Option<String>,
    ap_preferred_username: Option<String>,
    ap_public_url: Option<String>,
    ap_inbox_url: Option<String>,
    ap_outbox_url: Option<String>,
    ap_followers_url: Option<String>,
    ap_moderators_url: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct NodeInfoCountsRow {
    user_count: Option<i64>,
    post_count: Option<i64>,
}

#[derive(Debug, sqlx::FromRow)]
struct SiteInfoRow {
    site_name: Option<String>,
    site_description: Option<String>,
}

// ---------------------------------------------------------------------------
// 1. GET /u/:username — User actor endpoint
// ---------------------------------------------------------------------------

pub async fn actor(
    State(pool): State<PgPool>,
    Path(username): Path<String>,
) -> AppResult<impl IntoResponse> {
    let user = sqlx::query_as::<_, UserActorRow>(
        r#"
        SELECT
            id,
            user_name,
            about,
            public_key,
            ap_preferred_username,
            ap_public_url,
            ap_followers_url,
            ap_inbox_url
        FROM "user"
        WHERE user_name = $1
        "#,
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User '{}' not found", username)))?;

    let base = base_url();
    let ap_username = user
        .ap_preferred_username
        .as_deref()
        .unwrap_or(&user.user_name);
    let actor_id = user
        .ap_public_url
        .unwrap_or_else(|| format!("{}/u/{}", base, user.user_name));
    let inbox_url = user
        .ap_inbox_url
        .unwrap_or_else(|| format!("{}/u/{}/inbox", base, user.user_name));
    let outbox_url = format!("{}/u/{}/outbox", base, user.user_name);
    let followers_url = user
        .ap_followers_url
        .unwrap_or_else(|| format!("{}/u/{}/followers", base, user.user_name));
    let following_url = format!("{}/u/{}/following", base, user.user_name);
    let key_id = format!("{}#main-key", actor_id);

    let person = json!({
        "@context": activitystreams_context(),
        "type": "Person",
        "id": actor_id,
        "preferredUsername": ap_username,
        "inbox": inbox_url,
        "outbox": outbox_url,
        "following": following_url,
        "followers": followers_url,
        "summary": user.about,
        "manuallyApprovesFollowers": false,
        "discoverable": true,
        "published": "2023-01-01T00:00:00Z",
        "attachment": [],
        "tag": [],
        "icon": null,
        "image": null,
        "publicKey": {
            "id": key_id,
            "owner": actor_id,
            "publicKeyPem": user.public_key.unwrap_or_default()
        }
    });

    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(person),
    ))
}

// ---------------------------------------------------------------------------
// 2. GET /c/:name — Community actor endpoint
// ---------------------------------------------------------------------------

pub async fn community_actor(
    State(pool): State<PgPool>,
    Path(name): Path<String>,
) -> AppResult<impl IntoResponse> {
    let community = sqlx::query_as::<_, CommunityActorRow>(
        r#"
        SELECT
            id,
            name,
            title,
            description,
            public_key,
            ap_preferred_username,
            ap_public_url,
            ap_inbox_url,
            ap_outbox_url,
            ap_followers_url,
            ap_moderators_url
        FROM community
        WHERE name = $1
        "#,
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Community '{}' not found", name)))?;

    let base = base_url();
    let ap_username = community
        .ap_preferred_username
        .as_deref()
        .unwrap_or(&community.name);
    let actor_id = community
        .ap_public_url
        .unwrap_or_else(|| format!("{}/c/{}", base, community.name));
    let inbox_url = community
        .ap_inbox_url
        .unwrap_or_else(|| format!("{}/c/{}/inbox", base, community.name));
    let outbox_url = community
        .ap_outbox_url
        .unwrap_or_else(|| format!("{}/c/{}/outbox", base, community.name));
    let followers_url = community
        .ap_followers_url
        .unwrap_or_else(|| format!("{}/c/{}/followers", base, community.name));
    let moderators_url = community
        .ap_moderators_url
        .unwrap_or_else(|| format!("{}/c/{}/moderators", base, community.name));
    let featured_url = format!("{}/c/{}/featured", base, community.name);
    let key_id = format!("{}#main-key", actor_id);

    let group = json!({
        "@context": activitystreams_context(),
        "type": "Group",
        "id": actor_id,
        "preferredUsername": ap_username,
        "name": community.title,
        "summary": community.description,
        "inbox": inbox_url,
        "outbox": outbox_url,
        "followers": followers_url,
        "moderators": moderators_url,
        "featured": featured_url,
        "manuallyApprovesFollowers": false,
        "discoverable": true,
        "published": "2023-01-01T00:00:00Z",
        "attachment": [],
        "tag": [],
        "icon": null,
        "image": null,
        "publicKey": {
            "id": key_id,
            "owner": actor_id,
            "publicKeyPem": community.public_key.unwrap_or_default()
        }
    });

    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(group),
    ))
}

// ---------------------------------------------------------------------------
// 3. GET /.well-known/webfinger — WebFinger
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct WebFingerParams {
    pub resource: Option<String>,
}

pub async fn webfinger(
    Query(params): Query<WebFingerParams>,
) -> AppResult<impl IntoResponse> {
    let resource = params
        .resource
        .ok_or_else(|| AppError::BadRequest("Missing 'resource' query parameter".into()))?;

    // Parse acct:user@domain
    if !resource.starts_with("acct:") {
        return Err(AppError::BadRequest(
            "Resource must start with 'acct:'".into(),
        ));
    }

    let acct_body = &resource[5..]; // strip "acct:"
    let parts: Vec<&str> = acct_body.split('@').collect();
    if parts.len() != 2 {
        return Err(AppError::BadRequest(
            "Invalid acct format, expected 'acct:user@domain'".into(),
        ));
    }

    let username = parts[0];
    let request_domain = parts[1];
    let my_domain = domain();

    // Verify the domain matches this instance
    if request_domain != my_domain {
        return Err(AppError::NotFound(format!(
            "Resource not found on this instance"
        )));
    }

    let base = base_url();
    let actor_url = format!("{}/u/{}", base, username);

    let webfinger_response = json!({
        "subject": resource,
        "aliases": [actor_url],
        "links": [
            {
                "rel": "self",
                "type": "application/activity+json",
                "href": actor_url
            },
            {
                "rel": "http://webfinger.net/rel/profile-page",
                "type": "text/html",
                "href": format!("{}/u/{}", base, username)
            }
        ]
    });

    Ok((
        StatusCode::OK,
        [("content-type", "application/jrd+json; charset=utf-8")],
        Json(webfinger_response),
    ))
}

// ---------------------------------------------------------------------------
// 4. GET /.well-known/nodeinfo — NodeInfo discovery
// ---------------------------------------------------------------------------

pub async fn nodeinfo_discovery() -> impl IntoResponse {
    let base = base_url();

    let response = json!({
        "links": [
            {
                "rel": "http://nodeinfo.diaspora.software/ns/schema/2.1",
                "href": format!("{}/nodeinfo/2.1", base),
                "mediaType": "application/json"
            }
        ]
    });

    (
        StatusCode::OK,
        [("content-type", "application/jrd+json; charset=utf-8")],
        Json(response),
    )
}

// ---------------------------------------------------------------------------
// 5. GET /nodeinfo/2.1 — NodeInfo
// ---------------------------------------------------------------------------

pub async fn nodeinfo(State(pool): State<PgPool>) -> AppResult<impl IntoResponse> {
    // Fetch instance settings
    let site_info = sqlx::query_as::<_, SiteInfoRow>(
        r#"SELECT site_name, site_description FROM settings WHERE id = 1"#,
    )
    .fetch_optional(&pool)
    .await?;

    let site_name = site_info
        .as_ref()
        .and_then(|s| s.site_name.as_deref())
        .unwrap_or("PieFed");
    let site_description = site_info
        .as_ref()
        .and_then(|s| s.site_description.as_deref())
        .unwrap_or("A federated link aggregator");

    // Count local users
    let user_count: Option<(i64,)> = sqlx::query_as(
        r#"SELECT COUNT(*) FROM "user" WHERE deleted = FALSE"#,
    )
    .fetch_optional(&pool)
    .await?;

    // Count local posts
    let post_count: Option<(i64,)> = sqlx::query_as(
        r#"SELECT COUNT(*) FROM post WHERE deleted = FALSE"#,
    )
    .fetch_optional(&pool)
    .await?;

    // Count communities
    let community_count: Option<(i64,)> = sqlx::query_as(
        r#"SELECT COUNT(*) FROM community WHERE banned = FALSE"#,
    )
    .fetch_optional(&pool)
    .await?;

    // Count open registrations
    let open_registrations: Option<(bool,)> = sqlx::query_as(
        r#"SELECT (registration_mode = 'open') FROM settings WHERE id = 1"#,
    )
    .fetch_optional(&pool)
    .await?;

    let nodeinfo = json!({
        "version": "2.1",
        "software": {
            "name": "piefed",
            "version": env!("CARGO_PKG_VERSION")
        },
        "protocols": ["activitypub"],
        "services": {
            "outbound": [],
            "inbound": []
        },
        "usage": {
            "users": {
                "total": user_count.map(|(c,)| c).unwrap_or(0),
                "activeHalfyear": 0,
                "activeMonth": 0
            },
            "localPosts": post_count.map(|(c,)| c).unwrap_or(0),
            "localComments": 0
        },
        "openRegistrations": open_registrations.map(|(v,)| v).unwrap_or(true),
        "metadata": {
            "nodeName": site_name,
            "nodeDescription": site_description,
            "theme": "default",
            "adminContact": format!("mailto:admin@{}", domain()),
            "registration": open_registrations
                .map(|(v,)| if v { "open" } else { "closed" })
                .unwrap_or("open"),
            "communityCount": community_count.map(|(c,)| c).unwrap_or(0)
        }
    });

    Ok((
        StatusCode::OK,
        [("content-type", "application/json; charset=utf-8")],
        Json(nodeinfo),
    ))
}

// ---------------------------------------------------------------------------
// 6. POST /inbox — Main ActivityPub inbox
// ---------------------------------------------------------------------------

pub async fn inbox(
    State(pool): State<PgPool>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> AppResult<impl IntoResponse> {
    // Determine activity type for logging
    let activity_type = payload
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();

    let ap_id = payload
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Check Content-Type is application/activity+json or application/ld+json
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let valid_ct = content_type.contains("application/activity+json")
        || content_type.contains("application/ld+json")
        || content_type.contains("application/json");
    if !valid_ct {
        return Err(AppError::BadRequest(
            "Content-Type must be application/activity+json or application/ld+json".into(),
        ));
    }

    // Try to determine source instance from the actor URL
    let source_instance_id = if let Some(actor_url) = payload
        .get("actor")
        .and_then(|v| v.as_str())
    {
        // Extract domain from actor URL (e.g. https://mastodon.social/users/foo)
        let domain_part = actor_url
            .strip_prefix("https://")
            .or_else(|| actor_url.strip_prefix("http://"))
            .and_then(|s| s.split('/').next());

        if let Some(dom) = domain_part {
            sqlx::query_scalar::<_, i64>(
                "SELECT id FROM instance WHERE domain = $1",
            )
            .bind(dom)
            .fetch_optional(&pool)
            .await
            .ok()
            .flatten()
        } else {
            None
        }
    } else {
        None
    };

    // Log the activity
    sqlx::query(
        r#"
        INSERT INTO activity_pub_log (ap_id, status, activity_type, source_instance_id, local, payload, created_at)
        VALUES ($1, 'received', $2, $3, $4, $5, $6)
        "#,
    )
    .bind(&ap_id)
    .bind(&activity_type)
    .bind(source_instance_id)
    .bind(false)
    .bind(&payload)
    .bind(Utc::now())
    .execute(&pool)
    .await?;

    // Return 202 Accepted (standard for ActivityPub inbox)
    Ok((StatusCode::ACCEPTED, Json(json!({ "status": "accepted" }))))
}

// ---------------------------------------------------------------------------
// Router helper — call from main.rs
// ---------------------------------------------------------------------------

pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post};

    axum::Router::new()
        .route("/u/{username}", get(actor))
        .route("/c/{name}", get(community_actor))
        .route("/.well-known/webfinger", get(webfinger))
        .route("/.well-known/nodeinfo", get(nodeinfo_discovery))
        .route("/nodeinfo/2.1", get(nodeinfo))
        .route("/inbox", axum_post(inbox))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_activitystreams_context_structure() {
        let ctx = activitystreams_context();
        // Context is a JSON array
        assert!(ctx.is_array());
        let arr = ctx.as_array().unwrap();
        assert!(!arr.is_empty());
        // First element is the core AS namespace
        assert_eq!(
            arr[0].as_str().unwrap(),
            "https://www.w3.org/ns/activitystreams"
        );
    }

    #[test]
    fn test_domain_helper() {
        // Just verify it doesn't panic — the actual value depends on env
        let d = domain();
        assert!(!d.is_empty());
    }

    #[test]
    fn test_base_url_format() {
        let base = base_url();
        assert!(base.starts_with("https://"));
    }

    #[test]
    fn test_webfinger_parsing() {
        let resource = "acct:alice@example.com";
        assert!(resource.starts_with("acct:"));
        let body = &resource[5..];
        let parts: Vec<&str> = body.split('@').collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], "alice");
        assert_eq!(parts[1], "example.com");
    }

    #[test]
    fn test_webfinger_invalid_prefix() {
        let resource = "https://example.com/user/alice";
        assert!(!resource.starts_with("acct:"));
    }

    #[test]
    fn test_webfinger_invalid_format_no_at() {
        let resource = "acct:aliceexample.com";
        let body = &resource[5..];
        let parts: Vec<&str> = body.split('@').collect();
        assert_eq!(parts.len(), 1); // no @ — invalid
    }
}
