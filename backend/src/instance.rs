use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::env;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn base_url() -> String {
    env::var("BASE_URL").unwrap_or_else(|_| {
        let domain = env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string());
        let scheme = env::var("SCHEME").unwrap_or_else(|_| "https".to_string());
        format!("{}://{}", scheme, domain)
    })
}

fn site_domain() -> String {
    env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string())
}

// ---------------------------------------------------------------------------
// Pagination
// ---------------------------------------------------------------------------
#[derive(Debug, Deserialize)]
pub struct PaginationParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

impl PaginationParams {
    pub fn offset_limit(&self) -> (i64, i64) {
        let per_page = self.per_page.unwrap_or(25).min(100);
        let page = self.page.unwrap_or(1).max(1);
        ((page - 1) * per_page, per_page)
    }
}

// ===========================================================================
// 1. GET /api/instances — List known instances
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct InstanceListParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub software: Option<String>,
}

impl InstanceListParams {
    pub fn offset_limit(&self) -> (i64, i64) {
        let per_page = self.per_page.unwrap_or(25).min(100);
        let page = self.page.unwrap_or(1).max(1);
        ((page - 1) * per_page, per_page)
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct InstanceRow {
    pub id: i64,
    pub domain: String,
    pub software: Option<String>,
    pub version: Option<String>,
    /// `instance.active_1mo` / `active_6mo` (`app/models.py:113-114`) — what
    /// `/statistics` sorts and renders.
    pub active_1mo: Option<i32>,
    pub active_6mo: Option<i32>,
    pub last_seen: Option<chrono::DateTime<chrono::Utc>>,
    pub failures: Option<i32>,
    pub dormant: bool,
    pub gone_forever: bool,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Serialize)]
pub struct InstanceListResponse {
    pub instances: Vec<InstanceRow>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

/// This port's name, as it appears in the `instance` table.
pub const SOFTWARE: &str = "piefed-rs";

/// Create this instance's own row if it is missing, and return its id.
///
/// pyfedi creates it at init, and nothing in this port did: a fresh database had
/// **zero** instance rows. Three things then quietly did nothing, and none of
/// them reported an error, because a missing row is indistinguishable from an
/// unconfigured one:
///
/// - the site-wide posting warning had nowhere to live (`WHERE domain = $1`
///   matched nothing, and the empty result reads as "no warning configured"), so
///   the setting could not be read on the instance that owns it;
/// - resolving the local instance by domain (`SELECT id FROM instance WHERE
///   domain = $1`) returned nothing;
/// - the two "federated instances" lists had to guess which row was local, and
///   both guessed `id = 1` — true only until something else inserts a row first.
///
/// The conflict arm refreshes `software` and nothing else. That distinction is
/// load-bearing in both directions: `software` is identity, so a row that already
/// exists as this instance repairs itself (a database that had `localhost` from a
/// test run would otherwise keep showing the instance as `unknown` in every list
/// that renders it) — while an admin's own fields (the posting warning, the
/// description) must survive a restart, so the arm does not touch them.
///
/// Writing *nothing* on conflict was the first attempt, and it was wrong in a way
/// only a database with pre-existing residue shows: the row is found, the test
/// asserting its software fails, and the fix looks applied.
pub async fn ensure_local_instance(pool: &PgPool, domain: &str) -> AppResult<i64> {
    ensure_local_instance_in(&mut *pool.acquire().await?, domain).await
}

/// The same upsert on a caller's connection, so a post insert can create the
/// local instance row inside its own transaction rather than in a second one.
pub async fn ensure_local_instance_in(
    conn: &mut sqlx::PgConnection,
    domain: &str,
) -> AppResult<i64> {
    let id = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO instance (domain, software) VALUES ($1, $2)
        ON CONFLICT (domain) DO UPDATE SET software = EXCLUDED.software
        RETURNING id
        "#,
    )
    .bind(domain)
    .bind(SOFTWARE)
    .fetch_one(conn)
    .await?;
    Ok(id)
}

/// `activitypub/util.py:71-73` — local accounts seen in the last month.
///
/// The predicate is upstream's, not an approximation: `ap_id IS NULL` means the
/// account was created here (a federated account's `ap_id` is its remote URL),
/// and the three flags keep banned, deleted and unverified accounts out of the
/// count. The partial index `idx_user_local_active_last_seen` exists for exactly
/// this WHERE clause.
pub async fn active_month(conn: &mut sqlx::PgConnection) -> AppResult<i64> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM \"user\" \
         WHERE last_seen >= CURRENT_DATE - INTERVAL '1 month' \
           AND ap_id IS NULL AND verified IS TRUE AND banned IS FALSE AND deleted IS FALSE",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(n)
}

/// `activitypub/util.py:66-68` — the same count over six months.
pub async fn active_half_year(conn: &mut sqlx::PgConnection) -> AppResult<i64> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM \"user\" \
         WHERE last_seen >= CURRENT_DATE - INTERVAL '6 months' \
           AND ap_id IS NULL AND verified IS TRUE AND banned IS FALSE AND deleted IS FALSE",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(n)
}

/// `main/routes.py:1326-1331` — refresh this instance's own row before it is
/// published: the counts are cached on the row and recomputed at most once a
/// day, because they are a full scan of the local accounts and `/statistics` is
/// a public page.
///
/// Upstream's condition is `active_1mo is None or updated_at < utcnow() -
/// timedelta(days=1)`; both arms are kept. The row is the local one, resolved by
/// domain rather than by `id = 1` — this database has more than one instance row
/// and only one of them is this server.
pub async fn refresh_local_activity(pool: &PgPool) -> AppResult<()> {
    let domain = site_domain();
    let mut tx = pool.begin().await?;
    let stale: Option<(Option<i32>, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "SELECT active_1mo, updated_at FROM instance WHERE domain = $1",
    )
    .bind(&domain)
    .fetch_optional(&mut *tx)
    .await?;

    let needs = match stale {
        None => false, // no row: `ensure_local_instance` creates it elsewhere
        Some((active_1mo, updated_at)) => {
            active_1mo.is_none()
                || updated_at < chrono::Utc::now() - chrono::Duration::days(1)
        }
    };

    if needs {
        let month = active_month(&mut tx).await?;
        let half = active_half_year(&mut tx).await?;
        sqlx::query(
            "UPDATE instance SET active_1mo = $2, active_6mo = $3, version = $4, \
                                updated_at = now() \
             WHERE domain = $1",
        )
        .bind(&domain)
        .bind(month as i32)
        .bind(half as i32)
        // `main/routes.py:1330` writes `version = VERSION` in the same branch:
        // the row is the instance's advertisement of itself, so its version is
        // refreshed wherever its counts are.
        .bind(env!("CARGO_PKG_VERSION"))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

// ===========================================================================
// GET /api/statistics — the instance table `/statistics` renders
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct StatisticsParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// pyfedi's `software` argument, matched case-insensitively against the
    /// whole value (`main/routes.py:1335-1338`).
    pub software: Option<String>,
}

/// `main/routes.py:1318-1353`.
///
/// Two differences from `/api/instances` are the point of the endpoint, so they
/// live here and not as flags on that one:
///
/// * the filters — `gone_forever = false AND active_1mo IS NOT NULL AND
///   active_1mo > 0` — are what make the page a list of *live* instances rather
///   than of every host ever seen;
/// * the order is `active_1mo DESC`, the page's own sort.
///
/// `software` is compared with `LOWER(software) = LOWER($1)`, not `ILIKE
/// '%…%'`: upstream lowercases the argument and compares for equality, so
/// `software=pie` is an empty list there and must be one here.
pub async fn statistics(
    State(pool): State<PgPool>,
    Query(params): Query<StatisticsParams>,
) -> AppResult<Json<InstanceListResponse>> {
    let per_page = params.per_page.unwrap_or(100).max(1).min(200);
    let page = params.page.unwrap_or(1).max(1);
    let offset = (page - 1) * per_page;

    if let Err(e) = refresh_local_activity(&pool).await {
        tracing::warn!("could not refresh this instance's activity counts: {e}");
    }

    let software = params
        .software
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase);

    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM instance i \
         WHERE i.gone_forever = FALSE AND i.active_1mo IS NOT NULL AND i.active_1mo > 0 \
           AND ($1::text IS NULL OR LOWER(i.software) = $1)",
    )
    .bind(&software)
    .fetch_one(&pool)
    .await?;

    let rows = sqlx::query_as::<_, InstanceRow>(
        "SELECT i.id, i.domain, i.software, i.version, i.active_1mo, i.active_6mo, \
                i.last_seen, i.failures, i.dormant, i.gone_forever, i.created_at \
         FROM instance i \
         WHERE i.gone_forever = FALSE AND i.active_1mo IS NOT NULL AND i.active_1mo > 0 \
           AND ($1::text IS NULL OR LOWER(i.software) = $1) \
         ORDER BY i.active_1mo DESC, i.domain ASC \
         LIMIT $2 OFFSET $3",
    )
    .bind(&software)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&pool)
    .await?;

    Ok(Json(InstanceListResponse {
        instances: rows,
        total,
        page,
        per_page,
    }))
}

pub async fn list_instances(
    State(pool): State<PgPool>,
    Query(params): Query<InstanceListParams>,
) -> AppResult<Json<InstanceListResponse>> {
    let (offset, limit) = params.offset_limit();

    // The local row's cached activity counts are refreshed at most once a day,
    // so a caller never reads a value that the instance itself has moved past
    // (`main/routes.py:1326-1331`).
    if let Err(e) = refresh_local_activity(&pool).await {
        tracing::warn!("could not refresh this instance's activity counts: {e}");
    }

    let mut where_clauses = Vec::new();
    let mut param_idx = 0;

    if let Some(ref software) = params.software {
        param_idx += 1;
        where_clauses.push(format!("AND i.software ILIKE '%' || ${} || '%'", param_idx));
    }

    let where_sql = where_clauses.join(" ");

    let count_sql = format!("SELECT COUNT(*) FROM instance i WHERE 1=1 {}", where_sql);
    let mut count_query = sqlx::query_scalar::<_, i64>(&count_sql);
    if let Some(ref software) = params.software {
        count_query = count_query.bind(software);
    }
    let total: i64 = count_query.fetch_one(&pool).await?;

    param_idx += 1;
    let limit_idx = param_idx;
    param_idx += 1;
    let offset_idx = param_idx;

    let data_sql = format!(
        r#"
        SELECT i.id, i.domain, i.software, i.version, i.active_1mo, i.active_6mo,
               i.last_seen, i.failures, i.dormant, i.gone_forever, i.created_at
        FROM instance i
        WHERE 1=1 {}
        ORDER BY i.domain ASC
        LIMIT ${} OFFSET ${}
        "#,
        where_sql, limit_idx, offset_idx
    );

    let mut data_query = sqlx::query_as::<_, InstanceRow>(&data_sql);
    if let Some(ref software) = params.software {
        data_query = data_query.bind(software);
    }

    let instances = data_query.bind(limit).bind(offset).fetch_all(&pool).await?;

    Ok(Json(InstanceListResponse {
        instances,
        total,
        page: params.page.unwrap_or(1).max(1),
        per_page: limit,
    }))
}

// ===========================================================================
// 2. GET /api/instances/:domain — Get instance details
// ===========================================================================
#[derive(Debug, Serialize)]
pub struct InstanceDetailResponse {
    pub id: i64,
    pub domain: String,
    pub software: Option<String>,
    pub version: Option<String>,
    pub last_seen: Option<chrono::DateTime<chrono::Utc>>,
    pub failures: Option<i32>,
    pub dormant: bool,
    pub gone_forever: bool,
    pub trusted: bool,
    pub silenced: bool,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub post_count: i64,
    pub user_count: i64,
}

pub async fn get_instance(
    State(pool): State<PgPool>,
    Path(domain): Path<String>,
) -> AppResult<Json<InstanceDetailResponse>> {
    let instance = sqlx::query_as::<_, InstanceRow>(
        r#"
        SELECT id, domain, software, version, last_seen,
               failures, dormant, gone_forever, created_at
        FROM instance
        WHERE domain = $1
        "#,
    )
    .bind(&domain)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Instance not found".into()))?;

    // Count posts from this instance
    let post_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM post p JOIN instance i ON i.id = p.instance_id WHERE i.domain = $1",
    )
    .bind(&domain)
    .fetch_one(&pool)
    .await?;

    // Count users from this instance
    let user_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM \"user\" u JOIN instance i ON i.id = u.instance_id WHERE i.domain = $1",
    )
    .bind(&domain)
    .fetch_one(&pool)
    .await?;

    // Get trust/silence flags
    let flags = sqlx::query_as::<_, (bool, bool)>(
        "SELECT trusted, silenced FROM instance WHERE domain = $1",
    )
    .bind(&domain)
    .fetch_one(&pool)
    .await?;

    Ok(Json(InstanceDetailResponse {
        id: instance.id,
        domain: instance.domain,
        software: instance.software,
        version: instance.version,
        last_seen: instance.last_seen,
        failures: instance.failures,
        dormant: instance.dormant,
        gone_forever: instance.gone_forever,
        trusted: flags.0,
        silenced: flags.1,
        created_at: instance.created_at,
        post_count,
        user_count,
    }))
}

// ===========================================================================
// 3. POST /api/instances/:domain/block — Block instance (REQUIRES AUTH)
// ===========================================================================
#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
}

pub async fn block_instance(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(domain): Path<String>,
) -> AppResult<Json<SuccessResponse>> {
    // Resolve instance by domain
    let instance_id: i64 = sqlx::query_scalar("SELECT id FROM instance WHERE domain = $1")
        .bind(&domain)
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Instance not found".into()))?;

    sqlx::query(
        r#"
        INSERT INTO instance_block (user_id, instance_id)
        VALUES ($1, $2)
        ON CONFLICT (user_id, instance_id) DO NOTHING
        "#,
    )
    .bind(auth.user_id)
    .bind(instance_id)
    .execute(&pool)
    .await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 4. POST /api/instances/:domain/unblock — Unblock instance (REQUIRES AUTH)
// ===========================================================================
pub async fn unblock_instance(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(domain): Path<String>,
) -> AppResult<Json<SuccessResponse>> {
    let instance_id: i64 = sqlx::query_scalar("SELECT id FROM instance WHERE domain = $1")
        .bind(&domain)
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Instance not found".into()))?;

    sqlx::query("DELETE FROM instance_block WHERE user_id = $1 AND instance_id = $2")
        .bind(auth.user_id)
        .bind(instance_id)
        .execute(&pool)
        .await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 5. GET /api/instances/blocks — List blocked instances (REQUIRES AUTH)
// ===========================================================================
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct BlockedInstanceRow {
    pub instance_id: i64,
    pub domain: String,
    pub software: Option<String>,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub async fn list_blocked_instances(
    auth: AuthUser,
    State(pool): State<PgPool>,
) -> AppResult<Json<Vec<BlockedInstanceRow>>> {
    let blocked = sqlx::query_as::<_, BlockedInstanceRow>(
        r#"
        SELECT ib.instance_id, i.domain, i.software, ib.created_at
        FROM instance_block ib
        JOIN instance i ON i.id = ib.instance_id
        WHERE ib.user_id = $1
        ORDER BY ib.created_at DESC
        "#,
    )
    .bind(auth.user_id)
    .fetch_all(&pool)
    .await?;

    Ok(Json(blocked))
}

// ===========================================================================
// 6. GET /.well-known/webfinger — WebFinger endpoint
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct WebfingerQuery {
    pub resource: String,
}

#[derive(Debug, Serialize)]
pub struct WebfingerResponse {
    #[serde(rename = "subject")]
    pub subject: String,
    #[serde(rename = "aliases")]
    pub aliases: Vec<String>,
    #[serde(rename = "links")]
    pub links: Vec<WebfingerLink>,
}

#[derive(Debug, Serialize)]
pub struct WebfingerLink {
    #[serde(rename = "rel")]
    pub rel: String,
    #[serde(rename = "type")]
    pub link_type: String,
    #[serde(rename = "href")]
    pub href: String,
}

pub async fn webfinger(Query(query): Query<WebfingerQuery>) -> AppResult<Json<WebfingerResponse>> {
    // Parse acct:user@domain
    let resource = &query.resource;
    if !resource.starts_with("acct:") {
        return Err(AppError::BadRequest("Invalid resource format".into()));
    }

    let acct = &resource[5..]; // strip "acct:"
    let parts: Vec<&str> = acct.splitn(2, '@').collect();
    if parts.len() != 2 {
        return Err(AppError::BadRequest("Invalid acct format".into()));
    }

    let username = parts[0];
    let domain = parts[1];
    let base = base_url();

    // Only serve webfinger for our own domain
    if domain != site_domain() {
        return Err(AppError::NotFound("User not found on this instance".into()));
    }

    Ok(Json(WebfingerResponse {
        subject: format!("acct:{}@{}", username, domain),
        aliases: vec![format!("{}/user/{}", base, username)],
        links: vec![
            WebfingerLink {
                rel: "self".to_string(),
                link_type: "application/activity+json".to_string(),
                href: format!("{}/user/{}", base, username),
            },
            WebfingerLink {
                rel: "http://webfinger.net/rel/profile-page".to_string(),
                link_type: "text/html".to_string(),
                href: format!("{}/user/{}", base, username),
            },
        ],
    }))
}

// ===========================================================================
// 7. GET /.well-known/nodeinfo — NodeInfo discovery
// ===========================================================================
#[derive(Debug, Serialize)]
pub struct NodeInfoDiscovery {
    pub links: Vec<NodeInfoLink>,
}

#[derive(Debug, Serialize)]
pub struct NodeInfoLink {
    pub rel: String,
    #[serde(rename = "type")]
    pub link_type: String,
    pub href: String,
}

pub async fn nodeinfo_discovery() -> Json<NodeInfoDiscovery> {
    let base = base_url();

    Json(NodeInfoDiscovery {
        links: vec![NodeInfoLink {
            rel: "http://nodeinfo.diaspora.software/ns/schema/2.1".to_string(),
            link_type: "application/json".to_string(),
            href: format!("{}/nodeinfo/2.1", base),
        }],
    })
}

// ===========================================================================
// 8. GET /nodeinfo/2.1 — NodeInfo 2.1
// ===========================================================================
#[derive(Debug, Serialize)]
pub struct NodeInfo {
    pub version: String,
    pub software: NodeInfoSoftware,
    pub protocols: Vec<String>,
    pub usage: NodeInfoUsage,
    pub open_registrations: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<NodeInfoMetadata>,
}

#[derive(Debug, Serialize)]
pub struct NodeInfoSoftware {
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct NodeInfoUsage {
    pub users: NodeInfoUsers,
    pub posts: NodeInfoPosts,
    pub comments: NodeInfoComments,
}

#[derive(Debug, Serialize)]
pub struct NodeInfoUsers {
    pub total: i64,
    pub active_month: i64,
    pub active_week: i64,
    pub active_day: i64,
}

#[derive(Debug, Serialize)]
pub struct NodeInfoPosts {
    pub total: i64,
}

#[derive(Debug, Serialize)]
pub struct NodeInfoComments {
    pub total: i64,
}

#[derive(Debug, Serialize)]
pub struct NodeInfoMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub federated: bool,
}

pub async fn nodeinfo(State(pool): State<PgPool>) -> AppResult<Json<NodeInfo>> {
    // Total users
    let total_users: i64 =
        sqlx::query_scalar(r#"SELECT COUNT(*) FROM "user" WHERE deleted = false"#)
            .fetch_one(&pool)
            .await?;

    // Active users (30 days)
    let active_month: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user" WHERE deleted = false AND last_seen >= NOW() - INTERVAL '30 days'"#,
    )
    .fetch_one(&pool)
    .await?;

    // Active users (7 days)
    let active_week: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user" WHERE deleted = false AND last_seen >= NOW() - INTERVAL '7 days'"#,
    )
    .fetch_one(&pool)
    .await?;

    // Active users (1 day)
    let active_day: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user" WHERE deleted = false AND last_seen >= NOW() - INTERVAL '1 day'"#,
    )
    .fetch_one(&pool)
    .await?;

    // Total posts
    let total_posts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM post WHERE deleted = false")
        .fetch_one(&pool)
        .await?;

    // Total comments
    let total_comments: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM post_reply WHERE deleted = false")
            .fetch_one(&pool)
            .await?;

    // Site settings for metadata
    let settings = sqlx::query_as::<_, (Option<String>, Option<String>, bool)>(
        "SELECT site_name, site_description, private_instance FROM settings ORDER BY id LIMIT 1",
    )
    .fetch_optional(&pool)
    .await?;

    let (site_name, site_description, private) = settings.unwrap_or((None, None, false));

    // Registration mode
    let open_registrations: bool = sqlx::query_scalar::<_, Option<String>>(
        "SELECT registration_mode FROM settings ORDER BY id LIMIT 1",
    )
    .fetch_optional(&pool)
    .await?
    .flatten()
    .map(|m| m == "open")
    .unwrap_or(true);

    Ok(Json(NodeInfo {
        version: "2.1".to_string(),
        software: NodeInfoSoftware {
            name: "piefed".to_string(),
            version: "1.7.0".to_string(),
            repository: Some("https://github.com/piefed/piefed-rs".to_string()),
        },
        protocols: vec!["activitypub".to_string()],
        usage: NodeInfoUsage {
            users: NodeInfoUsers {
                total: total_users,
                active_month,
                active_week,
                active_day,
            },
            posts: NodeInfoPosts { total: total_posts },
            comments: NodeInfoComments {
                total: total_comments,
            },
        },
        open_registrations,
        metadata: Some(NodeInfoMetadata {
            site_name,
            description: site_description,
            federated: !private,
        }),
    }))
}

// ===========================================================================
// Router builder — call from main.rs
// ===========================================================================
pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post};

    axum::Router::new()
        .route("", get(list_instances))
        .route("/blocks", get(list_blocked_instances))
        .route("/{domain}", get(get_instance))
        .route("/{domain}/block", axum_post(block_instance))
        .route("/{domain}/unblock", axum_post(unblock_instance))
}

/// Returns well-known and nodeinfo routes (no state type — mounted at top level)
pub fn well_known_routes() -> axum::Router<PgPool> {
    use axum::routing::get;

    axum::Router::new()
        .route("/.well-known/webfinger", get(webfinger))
        .route("/.well-known/nodeinfo", get(nodeinfo_discovery))
        .route("/nodeinfo/2.1", get(nodeinfo))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pagination_offset_limit() {
        let p = PaginationParams {
            page: Some(2),
            per_page: Some(50),
        };
        assert_eq!(p.offset_limit(), (50, 50));
    }

    #[test]
    fn test_pagination_defaults() {
        let p = PaginationParams {
            page: None,
            per_page: None,
        };
        assert_eq!(p.offset_limit(), (0, 25));
    }

    #[test]
    fn test_pagination_max_per_page() {
        let p = PaginationParams {
            page: Some(1),
            per_page: Some(500),
        };
        assert_eq!(p.offset_limit(), (0, 100));
    }
}
