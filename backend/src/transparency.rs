//! Public transparency surfaces gated by `SHOW_TRANSPARENCY`
//! (`app/main/routes.py:1375-1510`). The port serves them as JSON for the SPA.

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::error::{AppError, AppResult};

#[derive(Debug, Deserialize, Default)]
pub struct RetentionQuery {
    pub page: Option<i64>,
}

fn transparency_enabled() -> bool {
    match std::env::var("SHOW_TRANSPARENCY") {
        Ok(v) => {
            let v = v.trim();
            !v.is_empty() && !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no")
        }
        Err(_) => false,
    }
}

fn retention_label(days: i32) -> String {
    match days {
        7 => "1 week".into(),
        14 => "2 weeks".into(),
        28 => "1 month".into(),
        56 => "2 months".into(),
        84 => "3 months".into(),
        168 => "6 months".into(),
        365 => "1 year".into(),
        730 => "2 years".into(),
        1825 => "5 years".into(),
        3650 => "10 years".into(),
        other => format!("{other} days"),
    }
}

#[derive(sqlx::FromRow)]
struct RetentionRow {
    id: i64,
    name: String,
    title: Option<String>,
    content_retention: Option<i32>,
}

/// `GET /api/communities/retention` — upstream's `/communities/retention`
/// page: 404 unless SHOW_TRANSPARENCY is set; communities with
/// `content_retention != -1`, ordered by name, 100 per page.
pub async fn community_content_retention(
    State(pool): State<PgPool>,
    Query(params): Query<RetentionQuery>,
) -> AppResult<Json<Value>> {
    if !transparency_enabled() {
        return Err(AppError::NotFound("Not found".into()));
    }
    Ok(Json(retention_page(&pool, params.page.unwrap_or(1).max(1)).await?))
}

/// The page payload itself, split out so it can be exercised without HTTP
/// extractors and with an explicit page number.
pub async fn retention_page(pool: &PgPool, page: i64) -> AppResult<Value> {
    let per_page: i64 = 100;
    let offset = (page - 1) * per_page;
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM community WHERE content_retention IS NOT NULL AND content_retention != -1",
    )
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query_as::<_, RetentionRow>(
        r#"
        SELECT id, name, title, content_retention
        FROM community
        WHERE content_retention IS NOT NULL AND content_retention != -1
        ORDER BY name
        LIMIT $1 OFFSET $2
        "#,
    )
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let communities: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let days = r.content_retention.unwrap_or(0);
            json!({
                "id": r.id,
                "name": r.name,
                "title": r.title,
                "content_retention": days,
                "retention_label": retention_label(days),
            })
        })
        .collect();
    let has_next = offset + (communities.len() as i64) < total;
    Ok(json!({
        "title": "Content retention",
        "description": "Communities whose old posts and comments are automatically deleted, and after how long.",
        "communities": communities,
        "page": page,
        "per_page": per_page,
        "total": total,
        "next_page": if has_next { Some((page + 1).to_string()) } else { None },
        "prev_page": if page > 1 { Some((page - 1).to_string()) } else { None },
    }))
}

#[derive(sqlx::FromRow)]
struct BannedCommunityRow {
    id: i64,
    name: String,
    title: Option<String>,
}

#[derive(sqlx::FromRow)]
struct BannedUserRow {
    id: i64,
    user_name: String,
}

/// `GET /api/communities/banned` — upstream's `/communities/banned` page:
/// 404 unless SHOW_TRANSPARENCY is set; banned communities ordered by name,
/// 100 per page.
pub async fn banned_communities(
    State(pool): State<PgPool>,
    Query(params): Query<RetentionQuery>,
) -> AppResult<Json<Value>> {
    if !transparency_enabled() {
        return Err(AppError::NotFound("Not found".into()));
    }
    Ok(Json(banned_communities_page(&pool, params.page.unwrap_or(1).max(1)).await?))
}

pub async fn banned_communities_page(pool: &PgPool, page: i64) -> AppResult<Value> {
    let per_page: i64 = 100;
    let offset = (page - 1) * per_page;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM community WHERE banned = TRUE")
        .fetch_one(pool)
        .await?;
    let rows = sqlx::query_as::<_, BannedCommunityRow>(
        "SELECT id, name, title FROM community WHERE banned = TRUE ORDER BY name LIMIT $1 OFFSET $2",
    )
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let communities: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "title": r.title,
                "link": format!("{}/c/{}", crate::activitypub::base_url(), r.name),
            })
        })
        .collect();
    let has_next = offset + (communities.len() as i64) < total;
    Ok(json!({
        "title": "Banned communities",
        "communities": communities,
        "page": page,
        "per_page": per_page,
        "total": total,
        "next_page": if has_next { Some((page + 1).to_string()) } else { None },
        "prev_page": if page > 1 { Some((page - 1).to_string()) } else { None },
    }))
}

/// `GET /api/users/banned` — upstream's `/users/banned` page, same gating and
/// 100-per-page ordering by user_name.
pub async fn banned_users(
    State(pool): State<PgPool>,
    Query(params): Query<RetentionQuery>,
) -> AppResult<Json<Value>> {
    if !transparency_enabled() {
        return Err(AppError::NotFound("Not found".into()));
    }
    Ok(Json(banned_users_page(&pool, params.page.unwrap_or(1).max(1)).await?))
}

pub async fn banned_users_page(pool: &PgPool, page: i64) -> AppResult<Value> {
    let per_page: i64 = 100;
    let offset = (page - 1) * per_page;
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM \"user\" WHERE banned = TRUE")
        .fetch_one(pool)
        .await?;
    let rows = sqlx::query_as::<_, BannedUserRow>(
        "SELECT id, user_name FROM \"user\" WHERE banned = TRUE ORDER BY user_name LIMIT $1 OFFSET $2",
    )
    .bind(per_page)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let users: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "user_name": r.user_name,
                "link": format!("{}/u/{}", crate::activitypub::base_url(), r.user_name),
                "modlog_link": format!("{}/modlog?username={}", crate::activitypub::base_url(), r.user_name),
            })
        })
        .collect();
    let has_next = offset + (users.len() as i64) < total;
    Ok(json!({
        "title": "Banned users",
        "users": users,
        "page": page,
        "per_page": per_page,
        "total": total,
        "next_page": if has_next { Some((page + 1).to_string()) } else { None },
        "prev_page": if page > 1 { Some((page - 1).to_string()) } else { None },
    }))
}
