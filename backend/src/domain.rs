//! Domains — external link domain management (pyfedi `app/domain/`).
//!
//! A Domain row is created from a post URL host (see `domain_from_url`),
//! tracking `posts_count`. Users can block/unblock a domain via
//! `domain_block` (per-user). Admins can ban/unban site-wide
//! (`domain.banned`) and opt into moderator/admin notifications for new
//! posts from a domain (`notify_mods` / `notify_admins`).

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Row};

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ListDomainsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    /// If true, only return domains with at least one post.
    pub active_only: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct DomainResponse {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub posts_count: i32,
    pub banned: bool,
    pub notify_mods: bool,
    pub notify_admins: bool,
    pub post_warning: Option<String>,
    pub warning_type: i32,
    pub created_at: Option<DateTime<Utc>>,
    pub blocked_by_me: bool,
}

#[derive(Debug, Serialize)]
pub struct DomainListResponse {
    pub domains: Vec<DomainResponse>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Deserialize)]
pub struct UpdateDomainRequest {
    pub description: Option<String>,
    pub notify_mods: Option<bool>,
    pub notify_admins: Option<bool>,
    pub post_warning: Option<String>,
    pub warning_type: Option<i32>,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct DomainStatsResponse {
    pub domain_id: i64,
    pub name: String,
    pub posts_count: i64,
    pub unique_authors: i64,
    pub unique_communities: i64,
    pub last_post_at: Option<DateTime<Utc>>,
}

// ---------------------------------------------------------------------------
// Internal row types
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct DomainRow {
    id: i64,
    name: String,
    description: Option<String>,
    posts_count: Option<i32>,
    banned: Option<bool>,
    notify_mods: Option<bool>,
    notify_admins: Option<bool>,
    post_warning: Option<String>,
    warning_type: Option<i32>,
    created_at: Option<DateTime<Utc>>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Extract the hostname (minus 'www.') from a URL, matching upstream
/// `domain_from_url`. Returns None for non-URL strings.
fn domain_from_url(url: &str) -> Option<String> {
    let lower = url.trim().to_lowercase().replace("www.", "");
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    // strip port
    let host = host.split(':').next().unwrap_or(host);
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

async fn domain_row_by_id(pool: &PgPool, domain_id: i64) -> AppResult<DomainRow> {
    sqlx::query_as::<_, DomainRow>(
        r#"
        SELECT id, name, description, posts_count, banned, notify_mods,
               notify_admins, post_warning, warning_type, created_at
        FROM domain
        WHERE id = $1
        "#,
    )
    .bind(domain_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Domain {} not found", domain_id)))
}

async fn domain_row_by_name(pool: &PgPool, name: &str) -> AppResult<DomainRow> {
    sqlx::query_as::<_, DomainRow>(
        r#"
        SELECT id, name, description, posts_count, banned, notify_mods,
               notify_admins, post_warning, warning_type, created_at
        FROM domain
        WHERE LOWER(name) = LOWER($1)
        "#,
    )
    .bind(name)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Domain '{}' not found", name)))
}

/// Find or create the domain row for a URL host (upstream `domain_from_url`
/// with create=true).
pub async fn get_or_create_domain(pool: &PgPool, url: &str) -> AppResult<Option<i64>> {
    let Some(name) = domain_from_url(url) else {
        return Ok(None);
    };
    let id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO domain (name, posts_count) VALUES ($1, 0) \
         ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
    )
    .bind(&name)
    .fetch_optional(pool)
    .await?;
    Ok(id)
}

async fn build_domain_response(
    pool: &PgPool,
    row: &DomainRow,
    user_id: Option<i64>,
) -> AppResult<DomainResponse> {
    let blocked_by_me =
        match user_id {
            Some(uid) => sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM domain_block WHERE domain_id = $1 AND user_id = $2)",
            )
            .bind(row.id)
            .bind(uid)
            .fetch_one(pool)
            .await?,
            None => false,
        };
    Ok(DomainResponse {
        id: row.id,
        name: row.name.clone(),
        description: row.description.clone(),
        posts_count: row.posts_count.unwrap_or(0),
        banned: row.banned.unwrap_or(false),
        notify_mods: row.notify_mods.unwrap_or(false),
        notify_admins: row.notify_admins.unwrap_or(false),
        post_warning: row.post_warning.clone(),
        warning_type: row.warning_type.unwrap_or(0),
        created_at: row.created_at,
        blocked_by_me,
    })
}

async fn require_admin(pool: &PgPool, user_id: i64) -> AppResult<()> {
    // Delegates so the twelve admin endpoints behind this agree with every other admin check in
    // the port -- including upstream's `id == 1` rule, without which none of them are reachable
    // on a fresh instance.
    if ferrisfeed_backend::post::is_admin_or_staff(pool, user_id).await? {
        Ok(())
    } else {
        Err(AppError::Forbidden("Forbidden".to_string()))
    }
}

// ---------------------------------------------------------------------------
// 1. GET /domains — list known domains
// ---------------------------------------------------------------------------

pub async fn list_domains(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(params): Query<ListDomainsQuery>,
) -> AppResult<Json<DomainListResponse>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(100).clamp(1, 100);
    let offset = (page - 1) * per_page;

    let mut where_clauses: Vec<String> = Vec::new();
    // Only show non-banned domains to regular users; admins see everything
    let is_admin = match &auth.0 {
        Some(u) => require_admin(&pool, u.user_id)
            .await
            .map(|_| true)
            .unwrap_or(false),
        None => false,
    };
    if !is_admin {
        where_clauses.push("d.banned = FALSE".to_string());
    }
    if params.active_only.unwrap_or(false) {
        where_clauses.push("d.posts_count > 0".to_string());
    }
    let where_sql = if where_clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", where_clauses.join(" AND "))
    };

    let total: i64 = if let Some(ref search) = params.search {
        if search.trim().is_empty() {
            sqlx::query_scalar(&format!("SELECT COUNT(*) FROM domain d {}", where_sql))
                .fetch_one(&pool)
                .await?
        } else {
            sqlx::query_scalar(&format!(
                "SELECT COUNT(*) FROM domain d {} AND d.name ILIKE '%' || $1 || '%'",
                where_sql
            ))
            .bind(search)
            .fetch_one(&pool)
            .await?
        }
    } else {
        sqlx::query_scalar(&format!("SELECT COUNT(*) FROM domain d {}", where_sql))
            .fetch_one(&pool)
            .await?
    };

    let data_sql = format!(
        r#"
        SELECT id, name, description, posts_count, banned, notify_mods,
               notify_admins, post_warning, warning_type, created_at
        FROM domain d
        {}
        ORDER BY d.name ASC
        LIMIT {} OFFSET {}
        "#,
        where_sql, per_page, offset
    );

    let rows: Vec<DomainRow> = if let Some(ref search) = params.search {
        if search.trim().is_empty() {
            sqlx::query_as::<_, DomainRow>(&data_sql)
                .fetch_all(&pool)
                .await?
        } else {
            sqlx::query_as::<_, DomainRow>(&format!(
                "{} AND d.name ILIKE '%' || $1 || '%'",
                data_sql
            ))
            .bind(search)
            .fetch_all(&pool)
            .await?
        }
    } else {
        sqlx::query_as::<_, DomainRow>(&data_sql)
            .fetch_all(&pool)
            .await?
    };

    let uid = auth.0.as_ref().map(|u| u.user_id);
    let mut domains = Vec::with_capacity(rows.len());
    for row in &rows {
        domains.push(build_domain_response(&pool, row, uid).await?);
    }

    Ok(Json(DomainListResponse {
        domains,
        total,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// 2. GET /domains/:name_or_id — get a domain by name or id
// ---------------------------------------------------------------------------

pub async fn get_domain(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Path(name_or_id): Path<String>,
) -> AppResult<Json<DomainResponse>> {
    let row = if let Ok(id) = name_or_id.parse::<i64>() {
        domain_row_by_id(&pool, id).await?
    } else {
        domain_row_by_name(&pool, &name_or_id).await?
    };
    // Banned domains are hidden from non-admin users (upstream returns 404)
    let is_admin = match &auth.0 {
        Some(u) => require_admin(&pool, u.user_id)
            .await
            .map(|_| true)
            .unwrap_or(false),
        None => false,
    };
    if row.banned.unwrap_or(false) && !is_admin {
        return Err(AppError::NotFound(format!(
            "Domain '{}' not found",
            name_or_id
        )));
    }
    let resp = build_domain_response(&pool, &row, auth.0.as_ref().map(|u| u.user_id)).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 3. GET /domains/:id/posts — posts linking to this domain
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct DomainPostsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct DomainPostsResponse {
    pub posts: Vec<serde_json::Value>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

pub async fn domain_posts(
    State(pool): State<PgPool>,
    Path(domain_id): Path<i64>,
    Query(params): Query<DomainPostsQuery>,
) -> AppResult<Json<DomainPostsResponse>> {
    let row = domain_row_by_id(&pool, domain_id).await?;
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(100).clamp(1, 100);
    let offset = (page - 1) * per_page;

    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM post WHERE domain_id = $1 AND deleted = FALSE")
            .bind(row.id)
            .fetch_one(&pool)
            .await?;

    let rows: Vec<serde_json::Value> = sqlx::query(
        r#"
        SELECT
            p.id, p.title, p.body, p.body_html, p.url, p.slug,
            p.community_id, c.name AS community_name,
            p.user_id, u.user_name AS author_username,
            p.created_at, p.posted_at, p.edited_at,
            p.score, p.up_votes, p.down_votes, p.reply_count,
            p.comments_enabled, p.nsfw, p.nsfl, p.sticky, p.deleted, p.type
        FROM post p
        LEFT JOIN community c ON c.id = p.community_id
        LEFT JOIN "user" u ON u.id = p.user_id
        WHERE p.domain_id = $1 AND p.deleted = FALSE
        ORDER BY p.posted_at DESC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(row.id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&pool)
    .await?
    .into_iter()
    .map(|r| {
        serde_json::json!({
            "id": r.get::<i64, _>("id"),
            "title": r.get::<String, _>("title"),
            "body": r.get::<Option<String>, _>("body"),
            "url": r.get::<Option<String>, _>("url"),
            "slug": r.get::<Option<String>, _>("slug"),
            "community_id": r.get::<Option<i64>, _>("community_id"),
            "community_name": r.get::<Option<String>, _>("community_name"),
            "user_id": r.get::<Option<i64>, _>("user_id"),
            "author_username": r.get::<Option<String>, _>("author_username"),
            "posted_at": r.get::<chrono::DateTime<Utc>, _>("posted_at"),
            "score": r.get::<i32, _>("score"),
            "reply_count": r.get::<i32, _>("reply_count"),
            "nsfw": r.get::<bool, _>("nsfw"),
            "type": r.get::<String, _>("type"),
        })
    })
    .collect();

    Ok(Json(DomainPostsResponse {
        posts: rows,
        total,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// 4. POST /domains/:id/block — block a domain for the current user
// ---------------------------------------------------------------------------

pub async fn block_domain(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(domain_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    domain_row_by_id(&pool, domain_id).await?;
    sqlx::query(
        "INSERT INTO domain_block (domain_id, user_id, created_at) VALUES ($1, $2, NOW()) \
         ON CONFLICT DO NOTHING",
    )
    .bind(domain_id)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;
    Ok(Json(SuccessResponse {
        success: true,
        message: "Domain blocked".into(),
    }))
}

// ---------------------------------------------------------------------------
// 5. POST /domains/:id/unblock — unblock a domain for the current user
// ---------------------------------------------------------------------------

pub async fn unblock_domain(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(domain_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    domain_row_by_id(&pool, domain_id).await?;
    let deleted = sqlx::query("DELETE FROM domain_block WHERE domain_id = $1 AND user_id = $2")
        .bind(domain_id)
        .bind(auth.user_id)
        .execute(&pool)
        .await?
        .rows_affected();
    if deleted == 0 {
        return Err(AppError::NotFound("Domain is not blocked by you".into()));
    }
    Ok(Json(SuccessResponse {
        success: true,
        message: "Domain unblocked".into(),
    }))
}

// ---------------------------------------------------------------------------
// 6. GET /domains/blocked — domains the current user has blocked
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct BlockedDomainsResponse {
    pub domains: Vec<DomainResponse>,
    pub total: i64,
}

pub async fn blocked_domains(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<BlockedDomainsResponse>> {
    let rows = sqlx::query_as::<_, DomainRow>(
        r#"
        SELECT d.id, d.name, d.description, d.posts_count, d.banned, d.notify_mods,
               d.notify_admins, d.post_warning, d.warning_type, d.created_at
        FROM domain_block db
        JOIN domain d ON d.id = db.domain_id
        WHERE db.user_id = $1
        ORDER BY d.name ASC
        "#,
    )
    .bind(auth.user_id)
    .fetch_all(&pool)
    .await?;
    let total = rows.len() as i64;
    let mut domains = Vec::with_capacity(rows.len());
    for row in &rows {
        domains.push(build_domain_response(&pool, row, Some(auth.user_id)).await?);
    }
    Ok(Json(BlockedDomainsResponse { domains, total }))
}

// ---------------------------------------------------------------------------
// 7. POST /domains/:id/ban — ban a domain site-wide (admin only)
// ---------------------------------------------------------------------------

pub async fn ban_domain(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(domain_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;
    domain_row_by_id(&pool, domain_id).await?;
    sqlx::query("UPDATE domain SET banned = TRUE WHERE id = $1")
        .bind(domain_id)
        .execute(&pool)
        .await?;
    Ok(Json(SuccessResponse {
        success: true,
        message: "Domain banned for all users".into(),
    }))
}

// ---------------------------------------------------------------------------
// 8. POST /domains/:id/unban — unban a domain site-wide (admin only)
// ---------------------------------------------------------------------------

pub async fn unban_domain(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(domain_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;
    domain_row_by_id(&pool, domain_id).await?;
    sqlx::query("UPDATE domain SET banned = FALSE WHERE id = $1")
        .bind(domain_id)
        .execute(&pool)
        .await?;
    Ok(Json(SuccessResponse {
        success: true,
        message: "Domain unbanned for all users".into(),
    }))
}

// ---------------------------------------------------------------------------
// 9. GET /domains/banned — list site-wide banned domains (admin only)
// ---------------------------------------------------------------------------

pub async fn banned_domains(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(params): Query<ListDomainsQuery>,
) -> AppResult<Json<DomainListResponse>> {
    require_admin(&pool, auth.user_id).await?;
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(100).clamp(1, 100);
    let offset = (page - 1) * per_page;

    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM domain WHERE banned = TRUE")
        .fetch_one(&pool)
        .await?;

    let rows = sqlx::query_as::<_, DomainRow>(
        r#"
        SELECT id, name, description, posts_count, banned, notify_mods,
               notify_admins, post_warning, warning_type, created_at
        FROM domain
        WHERE banned = TRUE
        ORDER BY name ASC
        LIMIT $1 OFFSET $2
        "#,
    )
    .bind(per_page)
    .bind(offset)
    .fetch_all(&pool)
    .await?;

    let mut domains = Vec::with_capacity(rows.len());
    for row in &rows {
        domains.push(build_domain_response(&pool, row, Some(auth.user_id)).await?);
    }
    Ok(Json(DomainListResponse {
        domains,
        total,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// 10. POST /domains/:id — update domain metadata (admin only)
// ---------------------------------------------------------------------------

pub async fn update_domain(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(domain_id): Path<i64>,
    Json(req): Json<UpdateDomainRequest>,
) -> AppResult<Json<DomainResponse>> {
    require_admin(&pool, auth.user_id).await?;
    domain_row_by_id(&pool, domain_id).await?;

    sqlx::query(
        r#"
        UPDATE domain SET
            description = COALESCE($2, description),
            notify_mods = COALESCE($3, notify_mods),
            notify_admins = COALESCE($4, notify_admins),
            post_warning = COALESCE($5, post_warning),
            warning_type = COALESCE($6, warning_type)
        WHERE id = $1
        "#,
    )
    .bind(domain_id)
    .bind(&req.description)
    .bind(req.notify_mods)
    .bind(req.notify_admins)
    .bind(&req.post_warning)
    .bind(req.warning_type)
    .execute(&pool)
    .await?;

    let full = domain_row_by_id(&pool, domain_id).await?;
    let resp = build_domain_response(&pool, &full, Some(auth.user_id)).await?;
    Ok(Json(resp))
}

// ---------------------------------------------------------------------------
// 11. GET /domains/:id/stats — post stats for a domain
// ---------------------------------------------------------------------------

pub async fn domain_stats(
    State(pool): State<PgPool>,
    Path(domain_id): Path<i64>,
) -> AppResult<Json<DomainStatsResponse>> {
    let row = domain_row_by_id(&pool, domain_id).await?;
    let posts_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM post WHERE domain_id = $1 AND deleted = FALSE")
            .bind(domain_id)
            .fetch_one(&pool)
            .await?;
    let unique_authors: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT user_id) FROM post WHERE domain_id = $1 AND deleted = FALSE AND user_id IS NOT NULL",
    )
    .bind(domain_id)
    .fetch_one(&pool)
    .await?;
    let unique_communities: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT community_id) FROM post WHERE domain_id = $1 AND deleted = FALSE AND community_id IS NOT NULL",
    )
    .bind(domain_id)
    .fetch_one(&pool)
    .await?;
    let last_post_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT MAX(posted_at) FROM post WHERE domain_id = $1 AND deleted = FALSE",
    )
    .bind(domain_id)
    .fetch_one(&pool)
    .await?;

    Ok(Json(DomainStatsResponse {
        domain_id: row.id,
        name: row.name,
        posts_count,
        unique_authors,
        unique_communities,
        last_post_at,
    }))
}

// ---------------------------------------------------------------------------
// Router builder — call from main.rs (register under /api/domains)
// ---------------------------------------------------------------------------

pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post};

    axum::Router::new()
        .route("/", get(list_domains))
        .route("/blocked", get(blocked_domains))
        .route("/banned", get(banned_domains))
        .route("/{id}", get(get_domain))
        .route("/{id}", axum_post(update_domain))
        .route("/{id}/posts", get(domain_posts))
        .route("/{id}/stats", get(domain_stats))
        .route("/{id}/block", axum_post(block_domain))
        .route("/{id}/unblock", axum_post(unblock_domain))
        .route("/{id}/ban", axum_post(ban_domain))
        .route("/{id}/unban", axum_post(unban_domain))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_domain_from_url_basic() {
        assert_eq!(
            domain_from_url("https://example.com/article/1"),
            Some("example.com".to_string())
        );
        assert_eq!(
            domain_from_url("https://www.example.com/"),
            Some("example.com".to_string())
        );
        assert_eq!(
            domain_from_url("http://sub.example.org:8080/x"),
            Some("sub.example.org".to_string())
        );
    }

    #[test]
    fn test_domain_from_url_invalid() {
        assert_eq!(domain_from_url("not a url"), None);
        assert_eq!(domain_from_url(""), None);
        assert_eq!(domain_from_url("example"), None); // no TLD dot
    }

    #[test]
    fn test_list_domains_query_defaults() {
        let q: ListDomainsQuery = serde_json::from_str("{}").unwrap();
        assert!(q.search.is_none());
        assert!(q.active_only.is_none());
    }

    #[test]
    fn test_domain_response_serialize() {
        let resp = DomainResponse {
            id: 1,
            name: "example.com".to_string(),
            description: None,
            posts_count: 10,
            banned: false,
            notify_mods: false,
            notify_admins: false,
            post_warning: None,
            warning_type: 0,
            created_at: None,
            blocked_by_me: false,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"name\":\"example.com\""));
        assert!(json.contains("\"posts_count\":10"));
    }

    #[test]
    fn test_update_domain_request_partial() {
        let json = r#"{"notify_mods": true}"#;
        let req: UpdateDomainRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.notify_mods, Some(true));
        assert!(req.description.is_none());
    }
}
