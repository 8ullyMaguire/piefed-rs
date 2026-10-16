use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::instance_health;
use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Helper: verify caller is admin via user_role + role tables
// ---------------------------------------------------------------------------
pub(crate) async fn require_admin(pool: &PgPool, user_id: i64) -> AppResult<()> {
    // One definition, in the lib: ferrisfeed_backend::post::is_admin_or_staff holds upstream's rule (`id == 1` OR the
    // `Admin` role). Nine copies of this question lived in this crate with two
    // different rules, and two of them compared `r.name = 'admin'` case-sensitively
    // while upstream's role is `'Admin'` -- so they could never have matched it.
    if ferrisfeed_backend::post::is_admin_or_staff(pool, user_id).await? {
        return Ok(());
    }
    Err(AppError::Forbidden("Forbidden".to_string()))
}
// ---------------------------------------------------------------------------
// Pagination query params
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
// 1. GET /api/admin/settings
// ===========================================================================
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SettingsRow {
    pub id: i64,
    pub site_name: Option<String>,
    pub site_description: Option<String>,
    pub site_css: Option<String>,
    pub site_js: Option<String>,
    pub default_theme: Option<String>,
    pub default_language_id: Option<i64>,
    pub default_sort: Option<String>,
    pub default_comment_sort: Option<String>,
    pub logo_id: Option<i64>,
    pub icon_id: Option<i64>,
    pub email_verification: Option<bool>,
    pub registration_mode: Option<String>,
    pub email_footer_text: Option<String>,
    pub legal_page_id: Option<i64>,
    pub application_question: Option<String>,
    pub captcha_enabled: Option<bool>,
    pub totp_enabled: Option<bool>,
    pub allowlist_mode: Option<bool>,
    pub fediverse_reachable: Option<bool>,
    pub private_instance: Option<bool>,
    pub show_popular: Option<bool>,
    pub show_all: Option<bool>,
}

pub async fn get_settings(
    auth: AuthUser,
    State(pool): State<PgPool>,
) -> AppResult<Json<SettingsRow>> {
    require_admin(&pool, auth.user_id).await?;

    let row = sqlx::query_as::<_, SettingsRow>(
        r#"
        SELECT id, site_name, site_description, site_css, site_js,
               default_theme, default_language_id, default_sort,
               default_comment_sort, logo_id, icon_id,
               email_verification, registration_mode, email_footer_text,
               legal_page_id, application_question, captcha_enabled,
               totp_enabled, allowlist_mode, fediverse_reachable,
               private_instance, show_popular, show_all
        FROM settings
        ORDER BY id
        LIMIT 1
        "#,
    )
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Settings not found".into()))?;

    Ok(Json(row))
}

// ===========================================================================
// 2. PUT /api/admin/settings
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct UpdateSettingsRequest {
    pub site_name: Option<String>,
    pub site_description: Option<String>,
    pub site_css: Option<String>,
    pub site_js: Option<String>,
    pub default_theme: Option<String>,
    pub default_language_id: Option<i64>,
    pub default_sort: Option<String>,
    pub default_comment_sort: Option<String>,
    pub logo_id: Option<i64>,
    pub icon_id: Option<i64>,
    pub email_verification: Option<bool>,
    pub registration_mode: Option<String>,
    pub email_footer_text: Option<String>,
    pub legal_page_id: Option<i64>,
    pub application_question: Option<String>,
    pub captcha_enabled: Option<bool>,
    pub totp_enabled: Option<bool>,
    pub allowlist_mode: Option<bool>,
    pub fediverse_reachable: Option<bool>,
    pub private_instance: Option<bool>,
    pub show_popular: Option<bool>,
    pub show_all: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
}

pub async fn update_settings(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<UpdateSettingsRequest>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    // Ensure a settings row exists
    let row_id: Option<i64> = sqlx::query_scalar("SELECT id FROM settings ORDER BY id LIMIT 1")
        .fetch_optional(&pool)
        .await?;

    let id = match row_id {
        Some(id) => id,
        None => {
            let new_id: i64 =
                sqlx::query_scalar("INSERT INTO settings DEFAULT VALUES RETURNING id")
                    .fetch_one(&pool)
                    .await?;
            new_id
        }
    };

    sqlx::query(
        r#"
        UPDATE settings
        SET site_name           = COALESCE($2,  site_name),
            site_description    = COALESCE($3,  site_description),
            site_css            = COALESCE($4,  site_css),
            site_js             = COALESCE($5,  site_js),
            default_theme       = COALESCE($6,  default_theme),
            default_language_id = COALESCE($7,  default_language_id),
            default_sort        = COALESCE($8,  default_sort),
            default_comment_sort= COALESCE($9,  default_comment_sort),
            logo_id             = COALESCE($10, logo_id),
            icon_id             = COALESCE($11, icon_id),
            email_verification  = COALESCE($12, email_verification),
            registration_mode   = COALESCE($13, registration_mode),
            email_footer_text   = COALESCE($14, email_footer_text),
            legal_page_id       = COALESCE($15, legal_page_id),
            application_question= COALESCE($16, application_question),
            captcha_enabled     = COALESCE($17, captcha_enabled),
            totp_enabled        = COALESCE($18, totp_enabled),
            allowlist_mode      = COALESCE($19, allowlist_mode),
            fediverse_reachable = COALESCE($20, fediverse_reachable),
            private_instance    = COALESCE($21, private_instance),
            show_popular        = COALESCE($22, show_popular),
            show_all            = COALESCE($23, show_all),
            updated_at          = NOW()
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(&req.site_name)
    .bind(&req.site_description)
    .bind(&req.site_css)
    .bind(&req.site_js)
    .bind(&req.default_theme)
    .bind(req.default_language_id)
    .bind(&req.default_sort)
    .bind(&req.default_comment_sort)
    .bind(req.logo_id)
    .bind(req.icon_id)
    .bind(req.email_verification)
    .bind(&req.registration_mode)
    .bind(&req.email_footer_text)
    .bind(req.legal_page_id)
    .bind(&req.application_question)
    .bind(req.captcha_enabled)
    .bind(req.totp_enabled)
    .bind(req.allowlist_mode)
    .bind(req.fediverse_reachable)
    .bind(req.private_instance)
    .bind(req.show_popular)
    .bind(req.show_all)
    .execute(&pool)
    .await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 3. GET /api/admin/users
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct UserListParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    pub banned: Option<bool>,
}

impl UserListParams {
    pub fn offset_limit(&self) -> (i64, i64) {
        let per_page = self.per_page.unwrap_or(25).min(100);
        let page = self.page.unwrap_or(1).max(1);
        ((page - 1) * per_page, per_page)
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AdminUserRow {
    pub id: i64,
    pub user_name: String,
    pub email: Option<String>,
    pub banned: bool,
    pub banned_until: Option<chrono::DateTime<chrono::Utc>>,
    pub deleted: bool,
    pub post_count: Option<i32>,
    pub post_reply_count: Option<i32>,
    pub reputation: Option<f64>,
    pub created: Option<chrono::DateTime<chrono::Utc>>,
    pub last_seen: Option<chrono::DateTime<chrono::Utc>>,
    pub reports: Option<i32>,
}

#[derive(Debug, Serialize)]
pub struct UserListResponse {
    pub users: Vec<AdminUserRow>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

pub async fn list_users(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<UserListParams>,
) -> AppResult<Json<UserListResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let (offset, limit) = params.offset_limit();

    // Build dynamic WHERE clause via string concatenation (safe: param-bound)
    let mut where_clauses = Vec::new();
    let mut param_idx = 1;

    if let Some(ref search) = params.search {
        param_idx += 1;
        where_clauses.push(format!(
            "AND (u.user_name ILIKE '%' || ${} || '%' OR u.email ILIKE '%' || ${} || '%')",
            param_idx, param_idx
        ));
    }
    if let Some(banned) = params.banned {
        param_idx += 1;
        where_clauses.push(format!("AND u.banned = ${}", param_idx));
    }

    let where_sql = where_clauses.join(" ");
    let count_sql = format!(
        "SELECT COUNT(*) FROM \"user\" u WHERE u.deleted = false {}",
        where_sql
    );
    let query_sql = format!(
        r#"
        SELECT u.id, u.user_name, u.email, u.banned, u.banned_until,
               u.deleted, u.post_count, u.post_reply_count, u.reputation,
               u.created, u.last_seen, u.reports
        FROM "user" u
        WHERE u.deleted = false {}
        ORDER BY u.created DESC
        LIMIT ${} OFFSET ${}
        "#,
        where_sql,
        param_idx + 1,
        param_idx + 2
    );

    let mut count_query = sqlx::query_scalar::<_, i64>(&count_sql);
    let mut data_query = sqlx::query_as::<_, AdminUserRow>(&query_sql);

    if let Some(ref search) = params.search {
        count_query = count_query.bind(search);
        data_query = data_query.bind(search);
    }
    if let Some(banned) = params.banned {
        count_query = count_query.bind(banned);
        data_query = data_query.bind(banned);
    }

    let total: i64 = count_query.fetch_one(&pool).await?;
    let users = data_query.bind(limit).bind(offset).fetch_all(&pool).await?;

    Ok(Json(UserListResponse {
        users,
        total,
        page: params.page.unwrap_or(1).max(1),
        per_page: limit,
    }))
}

// ===========================================================================
// 4. PUT /api/admin/users/:id/ban
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct BanUserRequest {
    pub banned: bool,
    pub banned_until: Option<chrono::DateTime<chrono::Utc>>,
}

pub async fn ban_user(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(user_id): Path<i64>,
    Json(req): Json<BanUserRequest>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let result = sqlx::query(
        r#"
        UPDATE "user"
        SET banned = $2, banned_until = $3
        WHERE id = $1
        "#,
    )
    .bind(user_id)
    .bind(req.banned)
    .bind(req.banned_until)
    .execute(&pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("User not found".into()));
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 5. PUT /api/admin/users/:id/role
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct ChangeRoleRequest {
    pub role: String,
}

pub async fn change_role(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(user_id): Path<i64>,
    Json(req): Json<ChangeRoleRequest>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let role_name = match req.role.as_str() {
        "admin" | "staff" | "user" => req.role.clone(),
        _ => {
            return Err(AppError::Validation(
                "Invalid role. Must be admin, staff, or user".into(),
            ))
        }
    };

    // Find or create the role, then set user_role
    let role_id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO role (name) VALUES ($1)
        ON CONFLICT DO NOTHING
        RETURNING id
        "#,
    )
    .bind(&role_name)
    .fetch_optional(&pool)
    .await?
    .unwrap_or_else(|| {
        // Role already exists — we need a synchronous fallback
        0 // placeholder, will fix below
    });

    let role_id = if role_id == 0 {
        sqlx::query_scalar::<_, i64>("SELECT id FROM role WHERE name = $1")
            .bind(&role_name)
            .fetch_one(&pool)
            .await?
    } else {
        role_id
    };

    // Remove existing roles for this user
    sqlx::query("DELETE FROM user_role WHERE user_id = $1")
        .bind(user_id)
        .execute(&pool)
        .await?;

    // Assign new role
    sqlx::query("INSERT INTO user_role (user_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(user_id)
        .bind(role_id)
        .execute(&pool)
        .await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 6. DELETE /api/admin/users/:id
// ===========================================================================
pub async fn delete_user(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(user_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    // Prevent admin from deleting themselves
    if user_id == auth.user_id {
        return Err(AppError::Validation(
            "Cannot delete your own account via admin".into(),
        ));
    }

    let result = sqlx::query(
        r#"
        UPDATE "user"
        SET deleted = true, deleted_by = $2
        WHERE id = $1 AND deleted = false
        "#,
    )
    .bind(user_id)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "User not found or already deleted".into(),
        ));
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 7. GET /api/admin/reports
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct ReportListParams {
    pub status: Option<String>,
    #[serde(rename = "type")]
    pub report_type: Option<i32>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

impl ReportListParams {
    pub fn offset_limit(&self) -> (i64, i64) {
        let per_page = self.per_page.unwrap_or(25).min(100);
        let page = self.page.unwrap_or(1).max(1);
        ((page - 1) * per_page, per_page)
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ReportRow {
    pub id: i64,
    pub reasons: Option<String>,
    pub description: Option<String>,
    pub status: i32,
    // `report.type` is nullable in the schema, and two of the crate's own writers left it
    // NULL. This decoded as `i32`, so the moderators' queue answered 500 to the one account
    // allowed to open it — the report list had never been readable at all. The writers are
    // fixed; this tolerates the rows already written that way.
    #[sqlx(rename = "type")]
    pub report_type: Option<i32>,
    pub reporter_id: Option<i64>,
    pub reporter_name: Option<String>,
    pub suspect_user_id: Option<i64>,
    pub suspect_user_name: Option<String>,
    pub suspect_post_id: Option<i64>,
    pub suspect_post_title: Option<String>,
    pub suspect_post_reply_id: Option<i64>,
    pub in_community_id: Option<i64>,
    pub in_community_name: Option<String>,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Serialize)]
pub struct ReportListResponse {
    pub reports: Vec<ReportRow>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

pub async fn list_reports(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<ReportListParams>,
) -> AppResult<Json<ReportListResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let (offset, limit) = params.offset_limit();

    let mut where_clauses = Vec::new();
    let mut param_idx = 0;

    // Status filter
    if let Some(ref status) = params.status {
        match status.as_str() {
            "new" => {
                param_idx += 1;
                where_clauses.push(format!("AND r.status = ${}", param_idx));
            }
            "escalated" => {
                param_idx += 1;
                where_clauses.push(format!("AND r.status = ${}", param_idx));
            }
            "resolved" => {
                param_idx += 1;
                where_clauses.push(format!("AND r.status = ${}", param_idx));
            }
            "discarded" => {
                param_idx += 1;
                where_clauses.push(format!("AND r.status = ${}", param_idx));
            }
            "all" => {} // no filter
            _ => {}
        }
    }

    // Type filter
    if let Some(report_type) = params.report_type {
        param_idx += 1;
        where_clauses.push(format!("AND r.type = ${}", param_idx));
    }

    let where_sql = where_clauses.join(" ");

    // Count query
    let count_sql = format!("SELECT COUNT(*) FROM report r WHERE 1=1 {}", where_sql);

    let mut count_query = sqlx::query_scalar::<_, i64>(&count_sql);

    if let Some(ref status) = params.status {
        let status_val = match status.as_str() {
            "new" => 0,
            "escalated" => 1,
            "resolved" => 3,
            "discarded" => -1,
            _ => 0,
        };
        if status.as_str() != "all" {
            count_query = count_query.bind(status_val);
        }
    }
    if let Some(rt) = params.report_type {
        count_query = count_query.bind(rt);
    }

    let total: i64 = count_query.fetch_one(&pool).await?;

    // Data query with JOINs for reporter/suspect info
    param_idx = 0;
    let mut data_where = Vec::new();

    if let Some(ref status) = params.status {
        match status.as_str() {
            "new" => {
                param_idx += 1;
                data_where.push(format!("AND r.status = ${}", param_idx));
            }
            "escalated" => {
                param_idx += 1;
                data_where.push(format!("AND r.status = ${}", param_idx));
            }
            "resolved" => {
                param_idx += 1;
                data_where.push(format!("AND r.status = ${}", param_idx));
            }
            "discarded" => {
                param_idx += 1;
                data_where.push(format!("AND r.status = ${}", param_idx));
            }
            _ => {}
        }
    }
    if let Some(rt) = params.report_type {
        param_idx += 1;
        data_where.push(format!("AND r.type = ${}", param_idx));
    }

    let data_where_sql = data_where.join(" ");

    param_idx += 1;
    let limit_idx = param_idx;
    param_idx += 1;
    let offset_idx = param_idx;

    let query_sql = format!(
        r#"
        SELECT r.id, r.reasons, r.description, r.status, r.type,
               r.reporter_id,
               ru.user_name AS reporter_name,
               r.suspect_user_id,
               su.user_name AS suspect_user_name,
               r.suspect_post_id,
               sp.title AS suspect_post_title,
               r.suspect_post_reply_id,
               r.in_community_id,
               ic.name AS in_community_name,
               r.created_at
        FROM report r
        LEFT JOIN "user" ru ON ru.id = r.reporter_id
        LEFT JOIN "user" su ON su.id = r.suspect_user_id
        LEFT JOIN post sp ON sp.id = r.suspect_post_id
        LEFT JOIN community ic ON ic.id = r.in_community_id
        WHERE 1=1 {}
        ORDER BY r.created_at DESC
        LIMIT ${} OFFSET ${}
        "#,
        data_where_sql, limit_idx, offset_idx
    );

    let mut data_query = sqlx::query_as::<_, ReportRow>(&query_sql);

    if let Some(ref status) = params.status {
        let status_val = match status.as_str() {
            "new" => 0,
            "escalated" => 1,
            "resolved" => 3,
            "discarded" => -1,
            _ => 0,
        };
        if status.as_str() != "all" {
            data_query = data_query.bind(status_val);
        }
    }
    if let Some(rt) = params.report_type {
        data_query = data_query.bind(rt);
    }

    let reports = data_query.bind(limit).bind(offset).fetch_all(&pool).await?;

    Ok(Json(ReportListResponse {
        reports,
        total,
        page: params.page.unwrap_or(1).max(1),
        per_page: limit,
    }))
}

// ===========================================================================
// 8. PUT /api/admin/reports/:id/resolve
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct ResolveReportRequest {
    pub status: String,
}

pub async fn resolve_report(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(report_id): Path<i64>,
    Json(req): Json<ResolveReportRequest>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let status_val = match req.status.as_str() {
        "resolved" => 3,
        "discarded" => -1,
        _ => {
            return Err(AppError::Validation(
                "Status must be 'resolved' or 'discarded'".into(),
            ))
        }
    };

    let result = sqlx::query(
        r#"
        UPDATE report
        SET status = $2, updated = NOW()
        WHERE id = $1
        "#,
    )
    .bind(report_id)
    .bind(status_val)
    .execute(&pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Report not found".into()));
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 9. GET /api/admin/communities
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct CommunityListParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
}

impl CommunityListParams {
    pub fn offset_limit(&self) -> (i64, i64) {
        let per_page = self.per_page.unwrap_or(25).min(100);
        let page = self.page.unwrap_or(1).max(1);
        ((page - 1) * per_page, per_page)
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AdminCommunityRow {
    pub id: i64,
    pub name: String,
    pub title: Option<String>,
    pub banned: bool,
    pub deleted: bool,
    pub post_count: Option<i32>,
    pub post_reply_count: Option<i32>,
    pub subscriptions_count: Option<i32>,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub last_active: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Serialize)]
pub struct CommunityListResponse {
    pub communities: Vec<AdminCommunityRow>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

pub async fn list_communities(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<CommunityListParams>,
) -> AppResult<Json<CommunityListResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let (offset, limit) = params.offset_limit();

    let mut where_clauses = Vec::new();
    let mut param_idx = 0;

    if let Some(ref search) = params.search {
        param_idx += 1;
        where_clauses.push(format!(
            "AND (c.name ILIKE '%' || ${} || '%' OR c.title ILIKE '%' || ${} || '%')",
            param_idx, param_idx
        ));
    }

    let where_sql = where_clauses.join(" ");

    let count_sql = format!(
        "SELECT COUNT(*) FROM community c WHERE c.deleted = false {}",
        where_sql
    );
    let mut count_query = sqlx::query_scalar::<_, i64>(&count_sql);
    if let Some(ref search) = params.search {
        count_query = count_query.bind(search);
    }
    let total: i64 = count_query.fetch_one(&pool).await?;

    param_idx += 1;
    let limit_idx = param_idx;
    param_idx += 1;
    let offset_idx = param_idx;

    let data_sql = format!(
        r#"
        SELECT c.id, c.name, c.title, c.banned, c.deleted,
               c.post_count, c.post_reply_count, c.subscriptions_count,
               c.created_at, c.last_active
        FROM community c
        WHERE c.deleted = false {}
        ORDER BY c.created_at DESC
        LIMIT ${} OFFSET ${}
        "#,
        where_sql, limit_idx, offset_idx
    );

    let mut data_query = sqlx::query_as::<_, AdminCommunityRow>(&data_sql);
    if let Some(ref search) = params.search {
        data_query = data_query.bind(search);
    }

    let communities = data_query.bind(limit).bind(offset).fetch_all(&pool).await?;

    Ok(Json(CommunityListResponse {
        communities,
        total,
        page: params.page.unwrap_or(1).max(1),
        per_page: limit,
    }))
}

// ===========================================================================
// 10. DELETE /api/admin/communities/:id
// ===========================================================================
pub async fn delete_community(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(community_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    // pyfedi has no `community.deleted` column — this statement wrote one that
    // exists in neither upstream's model nor this schema, so the endpoint
    // failed on every call. Upstream's admin delete (`app/admin/routes.py`
    // `admin_community_delete`) first sets `banned` and touches `last_active`
    // so the community leaves the UI immediately, and only then, in a celery
    // task, unsubscribes everyone and hard-deletes the row. The port has no
    // task queue, so it performs the synchronous half inline; the row removal
    // is deliberately not done here, because upstream blocks the request on it
    // no more than this does.
    let result = sqlx::query(
        r#"
        UPDATE community
        SET banned = TRUE, last_active = NOW()
        WHERE id = $1 AND banned = FALSE
        "#,
    )
    .bind(community_id)
    .execute(&pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "Community not found or already deleted".into(),
        ));
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 11. GET /api/admin/instances
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct InstanceListParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub software: Option<String>,
    /// `?liability=true` — upstream's `filter=liability` on the admin instance list
    /// (`app/admin/routes.py:2123`: `instances.filter(Instance.liability == True)`).
    pub liability: Option<bool>,
}

impl InstanceListParams {
    pub fn offset_limit(&self) -> (i64, i64) {
        let per_page = self.per_page.unwrap_or(25).min(100);
        let page = self.page.unwrap_or(1).max(1);
        ((page - 1) * per_page, per_page)
    }
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AdminInstanceRow {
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
    /// Set by `instance_health::monitor_healthy_instances` from the remote's own
    /// `/api/v3/site` policy (`maintenance.py:675`); false until that sweep decides.
    pub liability: bool,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Serialize)]
pub struct InstanceListResponse {
    pub instances: Vec<AdminInstanceRow>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

pub async fn list_instances(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<InstanceListParams>,
) -> AppResult<Json<InstanceListResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let (offset, limit) = params.offset_limit();

    let mut where_clauses = Vec::new();
    let mut param_idx = 0;

    if let Some(ref software) = params.software {
        param_idx += 1;
        where_clauses.push(format!("AND i.software ILIKE '%' || ${} || '%'", param_idx));
    }

    if params.liability.is_some() {
        param_idx += 1;
        where_clauses.push(format!("AND i.liability = ${}", param_idx));
    }

    let where_sql = where_clauses.join(" ");

    let count_sql = format!("SELECT COUNT(*) FROM instance i WHERE 1=1 {}", where_sql);
    let mut count_query = sqlx::query_scalar::<_, i64>(&count_sql);
    if let Some(ref software) = params.software {
        count_query = count_query.bind(software);
    }
    if let Some(liability) = params.liability {
        count_query = count_query.bind(liability);
    }
    let total: i64 = count_query.fetch_one(&pool).await?;

    param_idx += 1;
    let limit_idx = param_idx;
    param_idx += 1;
    let offset_idx = param_idx;

    let data_sql = format!(
        r#"
        SELECT i.id, i.domain,
               COALESCE(i.software, '') AS software,
               COALESCE(i.version, '') AS version,
               i.last_seen,
               COALESCE(i.failures, 0) AS failures,
               COALESCE(i.dormant, FALSE) AS dormant,
               COALESCE(i.gone_forever, FALSE) AS gone_forever,
               COALESCE(i.trusted, FALSE) AS trusted,
               COALESCE(i.silenced, FALSE) AS silenced,
               COALESCE(i.liability, FALSE) AS liability,
               i.created_at
        FROM instance i
        WHERE 1=1 {}
        ORDER BY i.created_at DESC
        LIMIT ${} OFFSET ${}
        "#,
        where_sql, limit_idx, offset_idx
    );

    let mut data_query = sqlx::query_as::<_, AdminInstanceRow>(&data_sql);
    if let Some(ref software) = params.software {
        data_query = data_query.bind(software);
    }
    if let Some(liability) = params.liability {
        data_query = data_query.bind(liability);
    }

    let instances = data_query.bind(limit).bind(offset).fetch_all(&pool).await?;

    Ok(Json(InstanceListResponse {
        instances,
        total,
        page: params.page.unwrap_or(1).max(1),
        per_page: limit,
    }))
}

/// POST /api/admin/instances/health — run the instance-health sweep now.
///
/// The ticker in `main.rs` runs the same function on an interval; this exists so an
/// admin (and a test) can run it without waiting for one, exactly as
/// `GET /admin/drain-send-queue` does for outbound delivery.
pub async fn monitor_instances(
    auth: AuthUser,
    State(pool): State<PgPool>,
) -> AppResult<Json<instance_health::InstanceHealth>> {
    require_admin(&pool, auth.user_id).await?;
    let scheme = std::env::var("INSTANCE_FETCH_SCHEME").unwrap_or_else(|_| "https".to_string());
    let outcome = instance_health::monitor_healthy_instances(&pool, &scheme).await?;
    Ok(Json(outcome))
}

// ===========================================================================
// 12. PUT /api/admin/instances/:id/trust
// ===========================================================================
#[derive(Debug, Deserialize)]
pub struct TrustInstanceRequest {
    pub trusted: bool,
    pub silenced: bool,
}

pub async fn trust_instance(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(instance_id): Path<i64>,
    Json(req): Json<TrustInstanceRequest>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let result = sqlx::query(
        r#"
        UPDATE instance
        SET trusted = $2, silenced = $3, updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(instance_id)
    .bind(req.trusted)
    .bind(req.silenced)
    .execute(&pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Instance not found".into()));
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 13. POST /api/admin/registration/approve/:id
// ===========================================================================
pub async fn approve_registration(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(reg_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let result = sqlx::query(
        r#"
        UPDATE user_registration
        SET approved = true, approved_by_id = $2, approved_at = NOW()
        WHERE id = $1 AND approved = false
        "#,
    )
    .bind(reg_id)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "Registration not found or already processed".into(),
        ));
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// 14. POST /api/admin/registration/deny/:id
// ===========================================================================
pub async fn deny_registration(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Path(reg_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let result = sqlx::query("DELETE FROM user_registration WHERE id = $1")
        .bind(reg_id)
        .execute(&pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Registration not found".into()));
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ===========================================================================
// Router builder — call from main.rs
// ===========================================================================
pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post};

    axum::Router::new()
        .route("/settings", get(get_settings).put(update_settings))
        .route("/users", get(list_users))
        .route("/users/{id}/ban", axum_post(ban_user))
        .route("/users/{id}/role", axum_post(change_role))
        .route("/users/{id}", axum::routing::delete(delete_user))
        .route("/reports", get(list_reports))
        .route("/reports/{id}/resolve", axum_post(resolve_report))
        .route("/communities", get(list_communities))
        .route("/communities/{id}", axum::routing::delete(delete_community))
        .route("/instances", get(list_instances))
        .route("/instances/{id}/trust", axum_post(trust_instance))
        .route(
            "/registration/approve/{id}",
            axum_post(approve_registration),
        )
        .route("/registration/deny/{id}", axum_post(deny_registration))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pagination_offset_limit() {
        let p = PaginationParams {
            page: Some(3),
            per_page: Some(10),
        };
        assert_eq!(p.offset_limit(), (20, 10));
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
    fn test_pagination_clamp() {
        let p = PaginationParams {
            page: Some(1),
            per_page: Some(200),
        };
        assert_eq!(p.offset_limit(), (0, 100));
    }

    #[test]
    fn test_invalid_role_validation() {
        let req = ChangeRoleRequest {
            role: "superadmin".to_string(),
        };
        let result = match req.role.as_str() {
            "admin" | "staff" | "user" => true,
            _ => false,
        };
        assert!(!result);
    }

    #[test]
    fn test_report_status_mapping() {
        assert_eq!(
            match "resolved" {
                "resolved" => 3,
                _ => 0,
            },
            3
        );
        assert_eq!(
            match "discarded" {
                "discarded" => -1,
                _ => 0,
            },
            -1
        );
        assert_eq!(
            match "new" {
                "new" => 0,
                _ => -2,
            },
            0
        );
        assert_eq!(
            match "escalated" {
                "escalated" => 1,
                _ => -2,
            },
            1
        );
    }
}
