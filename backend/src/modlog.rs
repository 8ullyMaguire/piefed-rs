use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ModlogQueryParams {
    pub community_id: Option<i64>,
    pub user_id: Option<i64>,
    pub action: Option<String>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct ModlogEntry {
    pub id: i64,
    pub action: Option<String>,
    pub reason: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub via_ap: bool,
    // Moderator info
    pub moderator_id: Option<i64>,
    pub moderator_username: Option<String>,
    // Target user info
    pub target_user_id: Option<i64>,
    pub target_username: Option<String>,
    // Post info
    pub post_id: Option<i64>,
    pub post_title: Option<String>,
    // Reply info
    pub post_reply_id: Option<i64>,
    // Community info
    pub community_id: Option<i64>,
    pub community_name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PaginatedModlog {
    pub entries: Vec<ModlogEntry>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, sqlx::FromRow)]
struct ModlogRow {
    id: i64,
    action: Option<String>,
    reason: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
    via_ap: bool,
    user_id: Option<i64>,
    moderator_username: Option<String>,
    target_user_id: Option<i64>,
    target_username: Option<String>,
    post_id: Option<i64>,
    post_title: Option<String>,
    post_reply_id: Option<i64>,
    community_id: Option<i64>,
    community_name: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct CountRow {
    count: i64,
}

// ---------------------------------------------------------------------------
// GET /modlog — List modlog entries (PUBLIC)
// ---------------------------------------------------------------------------

pub async fn list(
    State(pool): State<PgPool>,
    Query(params): Query<ModlogQueryParams>,
) -> AppResult<Json<PaginatedModlog>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(25).min(100);
    let offset = (page - 1) * per_page;

    // Build dynamic WHERE clause
    let mut conditions = Vec::new();
    let mut param_index = 1u32;

    if params.community_id.is_some() {
        conditions.push(format!("ml.community_id = ${}", param_index));
        param_index += 1;
    }
    if params.user_id.is_some() {
        conditions.push(format!("ml.user_id = ${}", param_index));
        param_index += 1;
    }
    if params.action.is_some() {
        conditions.push(format!("ml.action = ${}", param_index));
        param_index += 1;
    }

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conditions.join(" AND "))
    };

    // Count query
    let count_sql = format!("SELECT COUNT(*) AS count FROM mod_log ml {}", where_clause);
    let count_query = sqlx::query_as::<_, CountRow>(&count_sql);
    let count_query = if let Some(cid) = params.community_id {
        count_query.bind(cid)
    } else {
        count_query
    };
    let count_query = if let Some(uid) = params.user_id {
        count_query.bind(uid)
    } else {
        count_query
    };
    let count_query = if let Some(ref act) = params.action {
        count_query.bind(act)
    } else {
        count_query
    };
    let count_row = count_query.fetch_one(&pool).await?;

    // Data query with JOINs
    let data_sql = format!(
        r#"
        SELECT
            ml.id,
            ml.action,
            ml.reason,
            ml.created_at,
            ml.via_ap,
            ml.user_id,
            mod_user.user_name AS moderator_username,
            ml.target_user_id,
            tgt_user.user_name AS target_username,
            ml.post_id,
            p.title AS post_title,
            ml.post_reply_id,
            ml.community_id,
            c.name AS community_name
        FROM mod_log ml
        LEFT JOIN "user" mod_user ON mod_user.id = ml.user_id
        LEFT JOIN "user" tgt_user ON tgt_user.id = ml.target_user_id
        LEFT JOIN post p ON p.id = ml.post_id
        LEFT JOIN community c ON c.id = ml.community_id
        {}
        ORDER BY ml.created_at DESC
        LIMIT ${} OFFSET ${}
        "#,
        where_clause,
        param_index,
        param_index + 1
    );

    let data_query = sqlx::query_as::<_, ModlogRow>(&data_sql);
    let data_query = if let Some(cid) = params.community_id {
        data_query.bind(cid)
    } else {
        data_query
    };
    let data_query = if let Some(uid) = params.user_id {
        data_query.bind(uid)
    } else {
        data_query
    };
    let data_query = if let Some(ref act) = params.action {
        data_query.bind(act)
    } else {
        data_query
    };
    let data_query = data_query.bind(per_page).bind(offset);

    let rows = data_query.fetch_all(&pool).await?;

    let entries: Vec<ModlogEntry> = rows
        .into_iter()
        .map(|r| ModlogEntry {
            id: r.id,
            action: r.action,
            reason: r.reason,
            created_at: r.created_at,
            via_ap: r.via_ap,
            moderator_id: r.user_id,
            moderator_username: r.moderator_username,
            target_user_id: r.target_user_id,
            target_username: r.target_username,
            post_id: r.post_id,
            post_title: r.post_title,
            post_reply_id: r.post_reply_id,
            community_id: r.community_id,
            community_name: r.community_name,
        })
        .collect();

    Ok(Json(PaginatedModlog {
        entries,
        total: count_row.count,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// GET /modlog/:id — Get single modlog entry (PUBLIC)
// ---------------------------------------------------------------------------

pub async fn get_entry(
    State(pool): State<PgPool>,
    Path(entry_id): Path<i64>,
) -> AppResult<Json<ModlogEntry>> {
    let row = sqlx::query_as::<_, ModlogRow>(
        r#"
        SELECT
            ml.id,
            ml.action,
            ml.reason,
            ml.created_at,
            ml.via_ap,
            ml.user_id,
            mod_user.user_name AS moderator_username,
            ml.target_user_id,
            tgt_user.user_name AS target_username,
            ml.post_id,
            p.title AS post_title,
            ml.post_reply_id,
            ml.community_id,
            c.name AS community_name
        FROM mod_log ml
        LEFT JOIN "user" mod_user ON mod_user.id = ml.user_id
        LEFT JOIN "user" tgt_user ON tgt_user.id = ml.target_user_id
        LEFT JOIN post p ON p.id = ml.post_id
        LEFT JOIN community c ON c.id = ml.community_id
        WHERE ml.id = $1
        "#,
    )
    .bind(entry_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Modlog entry not found".into()))?;

    Ok(Json(ModlogEntry {
        id: row.id,
        action: row.action,
        reason: row.reason,
        created_at: row.created_at,
        via_ap: row.via_ap,
        moderator_id: row.user_id,
        moderator_username: row.moderator_username,
        target_user_id: row.target_user_id,
        target_username: row.target_username,
        post_id: row.post_id,
        post_title: row.post_title,
        post_reply_id: row.post_reply_id,
        community_id: row.community_id,
        community_name: row.community_name,
    }))
}

// ---------------------------------------------------------------------------
// Helper: Add a modlog entry (used by other modules)
// ---------------------------------------------------------------------------

pub async fn add_modlog_entry(
    pool: &PgPool,
    action: &str,
    post_id: Option<i64>,
    post_reply_id: Option<i64>,
    community_id: Option<i64>,
    user_id: Option<i64>,
    target_user_id: Option<i64>,
    reason: Option<&str>,
    // The column has existed since the schema was written and was hardcoded FALSE here, with
    // nothing calling this function at all. An inbound moderation activity is exactly what it
    // is for (upstream's `add_to_modlog` carries `via_ap`), and the moderators' log is the only
    // place a peer's action becomes visible, so the flag is a parameter now.
    via_ap: bool,
) -> Result<(), sqlx::Error> {
    add_modlog_entry_with_remove_data(
        pool,
        action,
        post_id,
        post_reply_id,
        community_id,
        user_id,
        target_user_id,
        reason,
        via_ap,
        // Existing callers predate ModLog.remove_data (pyfedi v1.9.8); a row
        // logged without the flag is a legacy-null row, not false.
        None,
    )
    .await
}

/// Same insert as [`add_modlog_entry`], plus pyfedi v1.9.8's
/// `mod_log.remove_data` (`TRUE` only for a ban that purged the user's data,
/// `FALSE` for a plain ban, `None` for rows that never had the flag).
#[allow(clippy::too_many_arguments)]
pub async fn add_modlog_entry_with_remove_data(
    pool: &PgPool,
    action: &str,
    post_id: Option<i64>,
    post_reply_id: Option<i64>,
    community_id: Option<i64>,
    user_id: Option<i64>,
    target_user_id: Option<i64>,
    reason: Option<&str>,
    via_ap: bool,
    remove_data: Option<bool>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        INSERT INTO mod_log (action, post_id, post_reply_id, community_id, user_id, target_user_id, reason, created_at, via_ap, remove_data)
        VALUES ($1, $2, $3, $4, $5, $6, $7, NOW(), $8, $9)
        "#,
    )
    .bind(action)
    .bind(post_id)
    .bind(post_reply_id)
    .bind(community_id)
    .bind(user_id)
    .bind(target_user_id)
    .bind(reason)
    .bind(via_ap)
    .bind(remove_data)
    .execute(pool)
    .await?;

    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_modlog_query_defaults() {
        let params: ModlogQueryParams = serde_json::from_str("{}").unwrap();
        assert_eq!(params.community_id, None);
        assert_eq!(params.user_id, None);
        assert_eq!(params.action, None);
        assert_eq!(params.page, None);
        assert_eq!(params.per_page, None);
    }

    #[test]
    fn test_modlog_query_with_filters() {
        let json = r#"{"community_id": 1, "action": "ban_user", "page": 2, "per_page": 10}"#;
        let params: ModlogQueryParams = serde_json::from_str(json).unwrap();
        assert_eq!(params.community_id, Some(1));
        assert_eq!(params.action, Some("ban_user".to_string()));
        assert_eq!(params.page, Some(2));
        assert_eq!(params.per_page, Some(10));
    }

    #[test]
    fn test_modlog_entry_serialize() {
        let entry = ModlogEntry {
            id: 1,
            action: Some("ban_user".to_string()),
            reason: Some("Spam".to_string()),
            created_at: chrono::Utc::now(),
            via_ap: false,
            moderator_id: Some(10),
            moderator_username: Some("admin".to_string()),
            target_user_id: Some(20),
            target_username: Some("spammer".to_string()),
            post_id: None,
            post_title: None,
            post_reply_id: None,
            community_id: Some(5),
            community_name: Some("programming".to_string()),
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"action\":\"ban_user\""));
        assert!(json.contains("\"moderator_username\":\"admin\""));
        assert!(json.contains("\"target_username\":\"spammer\""));
    }
}
