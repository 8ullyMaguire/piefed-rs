use axum::{extract::State, Json};
use serde::Serialize;
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize)]
pub struct ModLogEntry {
    pub id: String,
    pub action: String,
    pub target_type: String,
    pub target_id: String,
    pub reason: Option<String>,
    pub moderator_id: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ModLogRow {
    id: String,
    action: String,
    target_type: String,
    target_id: String,
    reason: Option<String>,
    moderator_id: String,
    created_at: DateTime<Utc>,
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<ModLogEntry>>, (axum::http::StatusCode, String)> {
    let entries = sqlx::query_as::<_, ModLogRow>(
        r#"
        SELECT id, action, target_type, target_id, reason, moderator_id, created_at
        FROM mod_log
        ORDER BY created_at DESC
        LIMIT 100
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(entries.into_iter().map(|e| ModLogEntry {
        id: e.id,
        action: e.action,
        target_type: e.target_type,
        target_id: e.target_id,
        reason: e.reason,
        moderator_id: e.moderator_id,
        created_at: e.created_at,
    }).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_modlog_entry_serialize() {
        let entry = ModLogEntry {
            id: "1".to_string(),
            action: "ban_user".to_string(),
            target_type: "user".to_string(),
            target_id: "user-123".to_string(),
            reason: Some("Spam".to_string()),
            moderator_id: "mod-456".to_string(),
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains(""action":"ban_user""));
    }
}
