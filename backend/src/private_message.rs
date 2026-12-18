//! Tier 2 (/api/alpha) private message endpoints.
//!
//! These mirror pyfedi's `app/api/alpha/routes.py` private_message_bp:
//!
//!   GET    /private_message/list
//!   GET    /private_message/conversation
//!   POST   /private_message/conversation/leave
//!   POST   /private_message
//!   PUT    /private_message
//!   POST   /private_message/mark_as_read
//!   POST   /private_message/delete
//!   POST   /private_message/report
//!   POST   /private_message/conversation/report
//!   GET    /private_message/report/list
//!   GET    /private_message/conversation/report/list
//!   PUT    /private_message/report/resolve
//!   PUT    /private_message/conversation/report/resolve
//!
//! Backed by the existing `conversation` / `chat_message` /
//! `conversation_member` / `report` tables (migration 002 adds the parity
//! columns `chat_message.deleted|reported|body_html` and
//! `conversation_member.joined`).
//!
//! `chat_message.user_id` holds the *sender*; the recipient is the other
//! member of the conversation (pyfedi stores a `recipient_id` column, the
//! port's schema does not). Sender-only actions (edit/delete) and
//! recipient-only actions (mark_as_read/report) are enforced accordingly.

use axum::{
    extract::{Query, State},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

pub const REPORT_TYPE_MESSAGE: i32 = 4;
pub const REPORT_STATE_NEW: i32 = 0;
pub const REPORT_STATE_RESOLVED: i32 = 3;

// ---------------------------------------------------------------------------
// Request / response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ListPrivateMessagesParams {
    pub page: Option<i64>,
    pub limit: Option<i64>,
    pub unread_only: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ConversationParams {
    pub person_id: Option<i64>,
    pub conversation_id: Option<i64>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct LeaveConversationRequest {
    pub conversation_id: i64,
}

#[derive(Debug, Deserialize)]
pub struct CreatePrivateMessageRequest {
    pub content: String,
    pub recipient_id: i64,
}

#[derive(Debug, Deserialize)]
pub struct EditPrivateMessageRequest {
    pub private_message_id: i64,
    pub content: String,
}

#[derive(Debug, Deserialize)]
pub struct MarkPrivateMessageAsReadRequest {
    pub private_message_id: i64,
    pub read: bool,
}

#[derive(Debug, Deserialize)]
pub struct DeletePrivateMessageRequest {
    pub private_message_id: i64,
    pub deleted: bool,
}

#[derive(Debug, Deserialize)]
pub struct ReportPrivateMessageRequest {
    pub private_message_id: i64,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
pub struct ReportConversationRequest {
    pub conversation_id: i64,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
pub struct PmReportListParams {
    pub conversation_id: Option<i64>,
    pub private_message_id: Option<i64>,
    pub limit: Option<i64>,
    pub page: Option<i64>,
    pub unresolved_only: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ConversationReportListParams {
    pub conversation_id: Option<i64>,
    pub limit: Option<i64>,
    pub page: Option<i64>,
    pub unresolved_only: Option<bool>,
    pub message_history_limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct PutReportResolveRequest {
    pub report_id: i64,
    pub resolved: bool,
}

#[derive(Debug, Serialize)]
pub struct PrivateMessageView {
    pub private_message: PrivateMessage,
    pub creator: serde_json::Value,
    pub recipient: serde_json::Value,
    pub conversation_id: i64,
}

#[derive(Debug, Serialize)]
pub struct PrivateMessage {
    pub id: i64,
    pub creator_id: i64,
    pub recipient_id: i64,
    pub content: String,
    pub deleted: bool,
    pub read: bool,
    pub published: DateTime<Utc>,
    pub ap_id: String,
    pub local: bool,
}

#[derive(Debug, Serialize)]
pub struct PrivateMessageListResponse {
    pub private_messages: Vec<PrivateMessageView>,
    pub next_page: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PrivateMessageResponse {
    pub private_message_view: PrivateMessageView,
}

#[derive(Debug, Serialize)]
pub struct PmReportListResponse {
    pub private_message_reports: Vec<serde_json::Value>,
    pub next_page: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ConversationReportListResponse {
    pub conversation_reports: Vec<serde_json::Value>,
    pub next_page: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
}

// ---------------------------------------------------------------------------
// Internal row types
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct MessageRow {
    id: i64,
    conversation_id: i64,
    sender_id: Option<i64>,
    recipient_id: Option<i64>,
    body: Option<String>,
    created_at: DateTime<Utc>,
    read: bool,
    deleted: bool,
    reported: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct PersonRow {
    id: i64,
    user_name: String,
    title: Option<String>,
    banned: bool,
    deleted: bool,
    bot: bool,
    created: DateTime<Utc>,
    instance_id: Option<i64>,
    about: Option<String>,
    about_html: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct ReportRow {
    id: i64,
    reasons: Option<String>,
    description: Option<String>,
    status: i32,
    reporter_id: Option<i64>,
    suspect_message_id: Option<i64>,
    suspect_conversation_id: Option<i64>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct CountRow {
    count: i64,
}

const MESSAGE_SELECT: &str = r#"
    SELECT cm.id, cm.conversation_id, cm.user_id AS sender_id,
           (SELECT cm2.user_id FROM conversation_member cm2
             WHERE cm2.conversation_id = cm.conversation_id
               AND cm2.user_id != cm.user_id
             ORDER BY cm2.user_id LIMIT 1) AS recipient_id,
           cm.body, cm.created_at, cm.read, cm.deleted, cm.reported
    FROM chat_message cm
"#;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn person_json(row: &PersonRow) -> serde_json::Value {
    let mut v = json!({
        "id": row.id,
        "user_name": row.user_name,
        "title": row.title.clone().unwrap_or_else(|| row.user_name.clone()),
        "banned": row.banned,
        "deleted": row.deleted,
        "bot": row.bot,
        "published": row.created,
        "actor_id": format!("/user/{}", row.user_name),
        "local": true,
        "instance_id": row.instance_id.unwrap_or(1),
    });
    if let Some(about) = &row.about {
        v["about"] = json!(about);
    }
    if let Some(about_html) = &row.about_html {
        v["about_html"] = json!(about_html);
    }
    v
}

async fn fetch_person(pool: &PgPool, user_id: i64) -> AppResult<PersonRow> {
    sqlx::query_as::<_, PersonRow>(
        r#"
        SELECT id, user_name, title, banned, deleted, bot, created, instance_id, about, about_html
        FROM "user" WHERE id = $1
        "#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User {} not found", user_id)))
}

/// Fetch the recipient of a message: the other member of the conversation.
async fn other_member(pool: &PgPool, conversation_id: i64, sender_id: i64) -> AppResult<i64> {
    sqlx::query_scalar(
        r#"
        SELECT user_id FROM conversation_member
        WHERE conversation_id = $1 AND user_id != $2
        LIMIT 1
        "#,
    )
    .bind(conversation_id)
    .bind(sender_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Conversation member not found".to_string()))
}

fn pm_json(
    row: &MessageRow,
    creator: &PersonRow,
    recipient: &PersonRow,
    local: bool,
) -> PrivateMessageView {
    PrivateMessageView {
        private_message: PrivateMessage {
            id: row.id,
            creator_id: row.sender_id.unwrap_or(0),
            recipient_id: row.recipient_id.unwrap_or(0),
            content: if row.deleted {
                "Deleted by author".to_string()
            } else {
                row.body.clone().unwrap_or_default()
            },
            deleted: row.deleted,
            read: row.read,
            published: row.created_at,
            ap_id: format!("/private_message/{}", row.id),
            local,
        },
        creator: person_json(creator),
        recipient: person_json(recipient),
        conversation_id: row.conversation_id,
    }
}

async fn message_row_to_view(pool: &PgPool, row: &MessageRow) -> AppResult<PrivateMessageView> {
    let sender_id = row.sender_id.unwrap_or(0);
    // Resolve the recipient (other conversation member) when the row does not
    // carry an explicit recipient_id (e.g. INSERT..RETURNING).
    let recipient_id = match row.recipient_id {
        Some(id) => id,
        None => other_member(pool, row.conversation_id, sender_id).await?,
    };
    let creator = fetch_person(pool, sender_id).await?;
    let recipient = fetch_person(pool, recipient_id).await?;
    let local = creator.instance_id.unwrap_or(1) == 1 && recipient.instance_id.unwrap_or(1) == 1;
    Ok(pm_json(row, &creator, &recipient, local))
}

/// Fetch a message and verify `user_id` is a member of its conversation.
/// `as_sender` selects who the caller must be: the sender (chat_message.user_id)
/// or the recipient (the other member).
async fn fetch_message_for(
    pool: &PgPool,
    message_id: i64,
    user_id: i64,
    as_sender: bool,
) -> AppResult<MessageRow> {
    let row = sqlx::query_as::<_, MessageRow>(&format!("{} WHERE cm.id = $1", MESSAGE_SELECT))
        .bind(message_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Private message {} not found", message_id)))?;

    let is_member = is_member_of(pool, row.conversation_id, user_id).await?;
    if !is_member {
        return Err(AppError::NotFound(format!(
            "Private message {} not found",
            message_id
        )));
    }

    let is_sender = row.sender_id == Some(user_id);
    if as_sender && !is_sender {
        return Err(AppError::Forbidden(
            "You can only modify your own messages".to_string(),
        ));
    }
    if !as_sender && is_sender {
        return Err(AppError::Forbidden(
            "You may only act on messages you received".to_string(),
        ));
    }

    Ok(row)
}

async fn is_member_of(pool: &PgPool, conversation_id: i64, user_id: i64) -> AppResult<bool> {
    let is_member: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM conversation_member WHERE conversation_id = $1 AND user_id = $2)",
    )
    .bind(conversation_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(is_member)
}

async fn require_admin(pool: &PgPool, user_id: i64) -> AppResult<()> {
    // One definition, in the lib: piefed_backend::post::is_admin_or_staff holds upstream's rule (`id == 1` OR the
    // `Admin` role). Nine copies of this question lived in this crate with two
    // different rules, and two of them compared `r.name = 'admin'` case-sensitively
    // while upstream's role is `'Admin'` -- so they could never have matched it.
    if piefed_backend::post::is_admin_or_staff(pool, user_id).await? {
        return Ok(());
    }
    Err(AppError::Forbidden("incorrect login".to_string()))
}

/// Notify every admin about a private message / conversation report.
async fn notify_admins(
    pool: &PgPool,
    reporter_id: i64,
    targets: &serde_json::Value,
) -> AppResult<()> {
    let admin_ids = piefed_backend::post::admin_ids(pool).await?;

    for admin_id in admin_ids {
        // pyfedi: NOTIF_REPORT (20), subtype 'chat_conversation_reported'
        // (app/api/alpha/utils/private_message.py:254).
        sqlx::query(
            r#"
            INSERT INTO notification (user_id, author_id, title, url, notif_type, subtype, targets, read)
            VALUES ($1, $2, $3, '/admin/reports', 20, 'chat_conversation_reported', $4, FALSE)
            "#,
        )
        .bind(admin_id)
        .bind(reporter_id)
        .bind("Reported conversation with user".to_string())
        .bind(targets)
        .execute(pool)
        .await?;
        sqlx::query(
            "UPDATE \"user\" SET unread_notifications = unread_notifications + 1 WHERE id = $1",
        )
        .bind(admin_id)
        .execute(pool)
        .await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. GET /private_message/list
// ---------------------------------------------------------------------------

pub async fn list(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<ListPrivateMessagesParams>,
) -> AppResult<Json<PrivateMessageListResponse>> {
    let page = params.page.unwrap_or(1).max(1);
    let limit = params.limit.unwrap_or(10).clamp(1, 100);
    let unread_only = params.unread_only.unwrap_or(false);
    let offset = (page - 1) * limit;

    let unread_sql = if unread_only {
        "AND cm.read = FALSE"
    } else {
        ""
    };

    let query_sql = format!(
        r#"
        {select}
        JOIN conversation_member m ON m.conversation_id = cm.conversation_id AND m.user_id = $1
        WHERE m.joined = TRUE
          AND (cm.user_id = $1 OR cm.user_id = (
                SELECT cm2.user_id FROM conversation_member cm2
                WHERE cm2.conversation_id = cm.conversation_id AND cm2.user_id != $1
                LIMIT 1))
          {unread}
        ORDER BY cm.created_at DESC
        LIMIT $2 OFFSET $3
        "#,
        select = MESSAGE_SELECT,
        unread = unread_sql,
    );

    let rows = sqlx::query_as::<_, MessageRow>(&query_sql)
        .bind(auth.user_id)
        .bind(limit)
        .bind(offset)
        .fetch_all(&pool)
        .await?;

    let total: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM chat_message cm
        JOIN conversation_member m ON m.conversation_id = cm.conversation_id AND m.user_id = $1
        WHERE m.joined = TRUE
          AND (cm.user_id = $1 OR cm.user_id = (
                SELECT cm2.user_id FROM conversation_member cm2
                WHERE cm2.conversation_id = cm.conversation_id AND cm2.user_id != $1
                LIMIT 1))
        "#,
    )
    .bind(auth.user_id)
    .fetch_one(&pool)
    .await?;

    let mut messages = Vec::with_capacity(rows.len());
    for row in rows {
        messages.push(message_row_to_view(&pool, &row).await?);
    }

    let next_page = if (offset + limit) < total {
        Some((page + 1).to_string())
    } else {
        None
    };

    Ok(Json(PrivateMessageListResponse {
        private_messages: messages,
        next_page,
    }))
}

// ---------------------------------------------------------------------------
// 2. GET /private_message/conversation
// ---------------------------------------------------------------------------

pub async fn conversation(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<ConversationParams>,
) -> AppResult<Json<PrivateMessageListResponse>> {
    let page = params.page.unwrap_or(1).max(1);
    let limit = params.limit.unwrap_or(10).clamp(1, 100);
    let offset = (page - 1) * limit;
    let user_id = auth.user_id;

    // pyfedi v1.9.8 get_private_message_conversation: `person_id` is optional.
    // With neither parameter the result is an empty list, not a validation
    // error; with conversation_id that id is the only conversation considered.
    let mut conversation_ids: Vec<i64> = Vec::new();
    if let Some(cid) = params.conversation_id {
        let conversation_exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM conversation WHERE id = $1)")
                .bind(cid)
                .fetch_one(&pool)
                .await?;
        if !conversation_exists || !is_member_of(&pool, cid, user_id).await? {
            return Err(AppError::Forbidden(
                "User is not a member of this conversation".to_string(),
            ));
        }
        conversation_ids.push(cid);
    } else if let Some(person_id) = params.person_id {
        conversation_ids = sqlx::query_scalar(
            "SELECT conversation_id FROM conversation_member WHERE user_id = $1",
        )
        .bind(person_id)
        .fetch_all(&pool)
        .await?;
    }

    let joined_conversations: Vec<i64> = sqlx::query_scalar(
        "SELECT conversation_id FROM conversation_member WHERE user_id = $1 AND joined = TRUE",
    )
    .bind(user_id)
    .fetch_all(&pool)
    .await?;
    conversation_ids.retain(|cid| joined_conversations.contains(cid));
    // Upstream `in_` over both sets: the candidate list already reflects
    // both; sorting is not semantic (the message ordering is by created_at).
    conversation_ids.sort_unstable();
    conversation_ids.dedup();

    if conversation_ids.is_empty() || joined_conversations.is_empty() {
        return Ok(Json(PrivateMessageListResponse {
            private_messages: vec![],
            next_page: None,
        }));
    }

    let query_sql = format!(
        r#"
        {select}
        JOIN conversation_member m ON m.conversation_id = cm.conversation_id AND m.user_id = $1
        WHERE m.joined = TRUE
          AND cm.conversation_id = ANY($2)
          AND (cm.user_id = $1 OR (
                SELECT cm2.user_id FROM conversation_member cm2
                WHERE cm2.conversation_id = cm.conversation_id AND cm2.user_id != cm.user_id
                ORDER BY cm2.user_id LIMIT 1) = $1)
        ORDER BY cm.created_at DESC
        LIMIT $3 OFFSET $4
        "#,
        select = MESSAGE_SELECT,
    );

    let rows = sqlx::query_as::<_, MessageRow>(&query_sql)
        .bind(user_id)
        .bind(&conversation_ids)
        .bind(limit)
        .bind(offset)
        .fetch_all(&pool)
        .await?;

    let total: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*)
        FROM chat_message cm
        JOIN conversation_member m ON m.conversation_id = cm.conversation_id AND m.user_id = $1
        WHERE m.joined = TRUE
          AND cm.conversation_id = ANY($2)
          AND (cm.user_id = $1 OR (
                SELECT cm2.user_id FROM conversation_member cm2
                WHERE cm2.conversation_id = cm.conversation_id AND cm2.user_id != cm.user_id
                ORDER BY cm2.user_id LIMIT 1) = $1)
        "#,
    )
    .bind(user_id)
    .bind(&conversation_ids)
    .fetch_one(&pool)
    .await?;

    let mut messages = Vec::with_capacity(rows.len());
    for row in rows {
        messages.push(message_row_to_view(&pool, &row).await?);
    }

    let next_page = if (offset + limit) < total {
        Some((page + 1).to_string())
    } else {
        None
    };

    Ok(Json(PrivateMessageListResponse {
        private_messages: messages,
        next_page,
    }))
}

// ---------------------------------------------------------------------------
// 3. POST /private_message/conversation/leave
// ---------------------------------------------------------------------------

pub async fn leave_conversation(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<LeaveConversationRequest>,
) -> AppResult<Json<SuccessResponse>> {
    let is_member = is_member_of(&pool, req.conversation_id, auth.user_id).await?;
    if !is_member {
        return Err(AppError::BadRequest(
            "You are not a part of this conversation".to_string(),
        ));
    }

    sqlx::query(
        "UPDATE conversation_member SET joined = FALSE WHERE conversation_id = $1 AND user_id = $2",
    )
    .bind(req.conversation_id)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    // If no member remains joined, delete the conversation (like pyfedi's
    // conversation.delete_if_abandoned()).
    let remaining: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM conversation_member WHERE conversation_id = $1 AND joined = TRUE",
    )
    .bind(req.conversation_id)
    .fetch_one(&pool)
    .await?;

    if remaining == 0 {
        sqlx::query("DELETE FROM conversation WHERE id = $1")
            .bind(req.conversation_id)
            .execute(&pool)
            .await?;
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
// 4. POST /private_message
// ---------------------------------------------------------------------------

pub async fn create(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<CreatePrivateMessageRequest>,
) -> AppResult<Json<PrivateMessageResponse>> {
    let content = req.content.trim();
    if content.is_empty() {
        return Err(AppError::Validation("Content cannot be empty".to_string()));
    }
    if req.recipient_id == auth.user_id {
        return Err(AppError::Validation(
            "Cannot send a private message to yourself".to_string(),
        ));
    }

    // Recipient must exist, not be deleted, and accept PMs; sender must be
    // allowed to send PMs.
    let sender_info: (bool,) = sqlx::query_as(r#"SELECT can_send_pm FROM "user" WHERE id = $1"#)
        .bind(auth.user_id)
        .fetch_one(&pool)
        .await?;
    if !sender_info.0 {
        return Err(AppError::Forbidden(
            "You are not permitted to send a private message at this time".to_string(),
        ));
    }

    let recipient_info: Option<(String, Option<String>, bool)> = sqlx::query_as(
        r#"SELECT user_name, receive_message_mode, deleted FROM "user" WHERE id = $1"#,
    )
    .bind(req.recipient_id)
    .fetch_optional(&pool)
    .await?;
    let (_, receive_mode, deleted) =
        recipient_info.ok_or_else(|| AppError::NotFound("Recipient not found".to_string()))?;
    if deleted {
        return Err(AppError::BadRequest("Recipient not found".to_string()));
    }
    if receive_mode.as_deref().unwrap_or("anyone") == "none" {
        return Err(AppError::Forbidden(
            "You are not permitted to send a private message at this time to this recipient, likely because your account is too new."
                .to_string(),
        ));
    }

    // Find an existing conversation between the two users.
    let existing: Option<(i64,)> = sqlx::query_as(
        r#"
        SELECT cm1.conversation_id
        FROM conversation_member cm1
        JOIN conversation_member cm2 ON cm2.conversation_id = cm1.conversation_id
        WHERE cm1.user_id = $1 AND cm2.user_id = $2
        LIMIT 1
        "#,
    )
    .bind(auth.user_id)
    .bind(req.recipient_id)
    .fetch_optional(&pool)
    .await?;

    let conversation_id = if let Some((cid,)) = existing {
        // Re-join if the sender had left the conversation.
        sqlx::query(
            "UPDATE conversation_member SET joined = TRUE WHERE conversation_id = $1 AND user_id = $2",
        )
        .bind(cid)
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
        cid
    } else {
        let conv: (i64,) = sqlx::query_as(
            r#"
            INSERT INTO conversation (user_id, read, created_at, updated_at)
            VALUES ($1, FALSE, NOW(), NOW())
            RETURNING id
            "#,
        )
        .bind(auth.user_id)
        .fetch_one(&pool)
        .await?;

        sqlx::query(
            "INSERT INTO conversation_member (conversation_id, user_id, joined) VALUES ($1, $2, TRUE)",
        )
        .bind(conv.0)
        .bind(auth.user_id)
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO conversation_member (conversation_id, user_id, joined) VALUES ($1, $2, TRUE)",
        )
        .bind(conv.0)
        .bind(req.recipient_id)
        .execute(&pool)
        .await?;

        conv.0
    };

    let message = sqlx::query_as::<_, MessageRow>(
        r#"
        INSERT INTO chat_message (conversation_id, user_id, body, body_html, created_at, read)
        VALUES ($1, $2, $3, $4, NOW(), FALSE)
        RETURNING id, conversation_id, user_id AS sender_id, NULL::BIGINT AS recipient_id,
                  body, created_at, read, deleted, reported
        "#,
    )
    .bind(conversation_id)
    .bind(auth.user_id)
    .bind(content)
    .bind(crate::markdown::to_html(content))
    .fetch_one(&pool)
    .await?;

    sqlx::query("UPDATE conversation SET updated_at = NOW(), read = FALSE WHERE id = $1")
        .bind(conversation_id)
        .execute(&pool)
        .await?;

    // Notify the recipient (notif_type 7 = NOTIF_MESSAGE, subtype 'chat_message'
    // — app/api/alpha/utils/private_message.py:171).
    sqlx::query(
        r#"
        INSERT INTO notification (user_id, author_id, title, url, notif_type, subtype, targets, read)
        VALUES ($1, $2, $3, $4, 7, 'chat_message', $5, FALSE)
        "#,
    )
    .bind(req.recipient_id)
    .bind(auth.user_id)
    .bind(format!("New message from {}", auth.username))
    .bind(format!("/chat/{conversation_id}#message_{}", message.id))
    .bind(json!({"gen": "0", "conversation_id": conversation_id, "message_id": message.id}))
    .execute(&pool)
    .await?;

    sqlx::query(
        "UPDATE \"user\" SET unread_notifications = unread_notifications + 1 WHERE id = $1",
    )
    .bind(req.recipient_id)
    .execute(&pool)
    .await?;

    let view = message_row_to_view(&pool, &message).await?;
    Ok(Json(PrivateMessageResponse {
        private_message_view: view,
    }))
}

// ---------------------------------------------------------------------------
// 5. PUT /private_message — edit own message (sender only)
// ---------------------------------------------------------------------------

pub async fn edit(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<EditPrivateMessageRequest>,
) -> AppResult<Json<PrivateMessageResponse>> {
    let content = req.content.trim();
    if content.is_empty() {
        return Err(AppError::Validation("Content cannot be empty".to_string()));
    }

    let message = fetch_message_for(&pool, req.private_message_id, auth.user_id, true).await?;

    let message = sqlx::query_as::<_, MessageRow>(
        r#"
        UPDATE chat_message
        SET body = $1, body_html = $2
        WHERE id = $3 AND user_id = $4 AND deleted = FALSE
        RETURNING id, conversation_id, user_id AS sender_id, NULL::BIGINT AS recipient_id,
                  body, created_at, read, deleted, reported
        "#,
    )
    .bind(content)
    .bind(crate::markdown::to_html(content))
    .bind(req.private_message_id)
    .bind(auth.user_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Private message not found".to_string()))?;
    let _ = message.conversation_id; // silence unused warning on fetched row

    let view = message_row_to_view(&pool, &message).await?;
    Ok(Json(PrivateMessageResponse {
        private_message_view: view,
    }))
}

// ---------------------------------------------------------------------------
// 6. POST /private_message/mark_as_read — recipient only
// ---------------------------------------------------------------------------

pub async fn mark_as_read(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<MarkPrivateMessageAsReadRequest>,
) -> AppResult<Json<PrivateMessageResponse>> {
    let message = fetch_message_for(&pool, req.private_message_id, auth.user_id, false).await?;

    let message = sqlx::query_as::<_, MessageRow>(
        r#"
        UPDATE chat_message
        SET read = $1
        WHERE id = $2
        RETURNING id, conversation_id, user_id AS sender_id, NULL::BIGINT AS recipient_id,
                  body, created_at, read, deleted, reported
        "#,
    )
    .bind(req.read)
    .bind(req.private_message_id)
    .fetch_one(&pool)
    .await?;

    // Mark the matching chat notification read/unread.
    let notif_read = !req.read;
    sqlx::query(
        r#"
        UPDATE notification
        SET read = $1
        WHERE user_id = $2 AND notif_type = 7 AND read = $3
          AND targets ->> 'message_id' = $4::text
        "#,
    )
    .bind(req.read)
    .bind(auth.user_id)
    .bind(notif_read)
    .bind(message.id.to_string())
    .execute(&pool)
    .await?;

    sqlx::query(
        r#"
        UPDATE "user" SET unread_notifications = GREATEST(0, unread_notifications + $2)
        WHERE id = $1
        "#,
    )
    .bind(auth.user_id)
    .bind(if req.read { -1 } else { 1 })
    .execute(&pool)
    .await?;

    let view = message_row_to_view(&pool, &message).await?;
    Ok(Json(PrivateMessageResponse {
        private_message_view: view,
    }))
}

// ---------------------------------------------------------------------------
// 7. POST /private_message/delete — sender only
// ---------------------------------------------------------------------------

pub async fn delete(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<DeletePrivateMessageRequest>,
) -> AppResult<Json<PrivateMessageResponse>> {
    let message = fetch_message_for(&pool, req.private_message_id, auth.user_id, true).await?;

    let message = sqlx::query_as::<_, MessageRow>(
        r#"
        UPDATE chat_message
        SET deleted = $1
        WHERE id = $2 AND user_id = $3
        RETURNING id, conversation_id, user_id AS sender_id, NULL::BIGINT AS recipient_id,
                  body, created_at, read, deleted, reported
        "#,
    )
    .bind(req.deleted)
    .bind(req.private_message_id)
    .bind(auth.user_id)
    .fetch_one(&pool)
    .await?;
    let _ = message.conversation_id;

    let view = message_row_to_view(&pool, &message).await?;
    Ok(Json(PrivateMessageResponse {
        private_message_view: view,
    }))
}

// ---------------------------------------------------------------------------
// 8. POST /private_message/report — recipient only
// ---------------------------------------------------------------------------

pub async fn report(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<ReportPrivateMessageRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // User may only report received messages.
    let message = fetch_message_for(&pool, req.private_message_id, auth.user_id, false).await?;

    let targets = json!({
        "gen": "0",
        "suspect_conversation_id": message.conversation_id,
        "reporter_id": auth.user_id,
        "suspect_message_id": message.id,
    });

    let report: ReportRow = sqlx::query_as(
        r#"
        INSERT INTO report (reasons, description, status, type, reporter_id,
                            suspect_conversation_id, source_instance_id, targets, created_at, updated)
        VALUES ($1, '', 0, 4, $2, $3, 1, $4, NOW(), NOW())
        RETURNING id, reasons, description, status, reporter_id,
                  NULL::BIGINT AS suspect_message_id, suspect_conversation_id, created_at
        "#,
    )
    .bind(&req.reason)
    .bind(auth.user_id)
    .bind(message.conversation_id)
    .bind(&targets)
    .fetch_one(&pool)
    .await?;

    sqlx::query("UPDATE chat_message SET reported = TRUE WHERE id = $1")
        .bind(message.id)
        .execute(&pool)
        .await?;

    notify_admins(&pool, auth.user_id, &targets).await?;

    let creator = fetch_person(&pool, message.sender_id.unwrap_or(0)).await?;
    let report_view = pm_report_view(&message, &creator, &report);

    Ok(Json(json!({ "private_message_report_view": report_view })))
}

// ---------------------------------------------------------------------------
// 9. POST /private_message/conversation/report
// ---------------------------------------------------------------------------

pub async fn report_conversation(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<ReportConversationRequest>,
) -> AppResult<Json<SuccessResponse>> {
    if !is_member_of(&pool, req.conversation_id, auth.user_id).await? {
        return Err(AppError::Forbidden(
            "You are not a part of this conversation".to_string(),
        ));
    }

    let targets = json!({
        "gen": "0",
        "suspect_conversation_id": req.conversation_id,
        "reporter_id": auth.user_id,
    });

    sqlx::query(
        r#"
        INSERT INTO report (reasons, description, status, type, reporter_id,
                            suspect_conversation_id, source_instance_id, targets, created_at, updated)
        VALUES ($1, '', 0, 4, $2, $3, 1, $4, NOW(), NOW())
        "#,
    )
    .bind(&req.reason)
    .bind(auth.user_id)
    .bind(req.conversation_id)
    .bind(&targets)
    .execute(&pool)
    .await?;

    notify_admins(&pool, auth.user_id, &targets).await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
// 10. GET /private_message/report/list — admin
// ---------------------------------------------------------------------------

pub async fn report_list(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<PmReportListParams>,
) -> AppResult<Json<PmReportListResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let page = params.page.unwrap_or(1).max(1);
    let limit = params.limit.unwrap_or(20).clamp(1, 100);
    let unresolved_only = params.unresolved_only.unwrap_or(true);
    let offset = (page - 1) * limit;
    let unresolved_sql = if unresolved_only {
        "AND r.status < 3"
    } else {
        ""
    };

    // pyfedi precedence: private_message_id > conversation_id > all.
    let (rows, total): (Vec<ReportRow>, i64) = if let Some(pmid) = params.private_message_id {
        let sql = format!(
            r#"
            SELECT r.id, r.reasons, r.description, r.status, r.reporter_id,
                   (r.targets ->> 'suspect_message_id')::BIGINT AS suspect_message_id,
                   r.suspect_conversation_id, r.created_at
            FROM report r
            WHERE r.type = 4 AND r.targets ->> 'suspect_message_id' = $1 {unresolved}
            ORDER BY r.created_at DESC LIMIT $2 OFFSET $3
            "#,
            unresolved = unresolved_sql
        );
        let rows = sqlx::query_as::<_, ReportRow>(&sql)
            .bind(pmid.to_string())
            .bind(limit)
            .bind(offset)
            .fetch_all(&pool)
            .await?;
        let count_sql = format!(
            "SELECT COUNT(*) AS count FROM report r WHERE r.type = 4 AND r.targets ->> 'suspect_message_id' = $1 {unresolved}",
            unresolved = unresolved_sql
        );
        let total: i64 = sqlx::query_as::<_, CountRow>(&count_sql)
            .bind(pmid.to_string())
            .fetch_one(&pool)
            .await?
            .count;
        (rows, total)
    } else if let Some(cid) = params.conversation_id {
        let sql = format!(
            r#"
            SELECT r.id, r.reasons, r.description, r.status, r.reporter_id,
                   (r.targets ->> 'suspect_message_id')::BIGINT AS suspect_message_id,
                   r.suspect_conversation_id, r.created_at
            FROM report r
            WHERE r.type = 4 AND r.suspect_conversation_id = $1
              AND r.targets ->> 'suspect_message_id' IS NOT NULL {unresolved}
            ORDER BY r.created_at DESC LIMIT $2 OFFSET $3
            "#,
            unresolved = unresolved_sql
        );
        let rows = sqlx::query_as::<_, ReportRow>(&sql)
            .bind(cid)
            .bind(limit)
            .bind(offset)
            .fetch_all(&pool)
            .await?;
        let count_sql = format!(
            r#"SELECT COUNT(*) AS count FROM report r WHERE r.type = 4 AND r.suspect_conversation_id = $1 AND r.targets ->> 'suspect_message_id' IS NOT NULL {unresolved}"#,
            unresolved = unresolved_sql
        );
        let total: i64 = sqlx::query_as::<_, CountRow>(&count_sql)
            .bind(cid)
            .fetch_one(&pool)
            .await?
            .count;
        (rows, total)
    } else {
        let sql = format!(
            r#"
            SELECT r.id, r.reasons, r.description, r.status, r.reporter_id,
                   (r.targets ->> 'suspect_message_id')::BIGINT AS suspect_message_id,
                   r.suspect_conversation_id, r.created_at
            FROM report r
            WHERE r.type = 4 AND r.targets ->> 'suspect_message_id' IS NOT NULL {unresolved}
            ORDER BY r.created_at DESC LIMIT $1 OFFSET $2
            "#,
            unresolved = unresolved_sql
        );
        let rows = sqlx::query_as::<_, ReportRow>(&sql)
            .bind(limit)
            .bind(offset)
            .fetch_all(&pool)
            .await?;
        let count_sql = format!(
            r#"SELECT COUNT(*) AS count FROM report r WHERE r.type = 4 AND r.targets ->> 'suspect_message_id' IS NOT NULL {unresolved}"#,
            unresolved = unresolved_sql
        );
        let total: i64 = sqlx::query_as::<_, CountRow>(&count_sql)
            .fetch_one(&pool)
            .await?
            .count;
        (rows, total)
    };

    let mut list = Vec::with_capacity(rows.len());
    for report in rows {
        if let Some(msg_id) = report.suspect_message_id {
            if let Ok(row) = fetch_message_for_any(&pool, msg_id).await {
                if let Ok(creator) = fetch_person(&pool, row.sender_id.unwrap_or(0)).await {
                    list.push(pm_report_view(&row, &creator, &report));
                }
            }
        }
    }

    let next_page = if (offset + limit) < total {
        Some((page + 1).to_string())
    } else {
        None
    };

    Ok(Json(PmReportListResponse {
        private_message_reports: list,
        next_page,
    }))
}

async fn fetch_message_for_any(pool: &PgPool, message_id: i64) -> AppResult<MessageRow> {
    sqlx::query_as::<_, MessageRow>(&format!("{} WHERE cm.id = $1", MESSAGE_SELECT))
        .bind(message_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Private message {} not found", message_id)))
}

// ---------------------------------------------------------------------------
// 11. GET /private_message/conversation/report/list — admin
// ---------------------------------------------------------------------------

pub async fn conversation_report_list(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<ConversationReportListParams>,
) -> AppResult<Json<ConversationReportListResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let page = params.page.unwrap_or(1).max(1);
    let limit = params.limit.unwrap_or(20).clamp(1, 100);
    let unresolved_only = params.unresolved_only.unwrap_or(true);
    let message_history_limit = params.message_history_limit.unwrap_or(5).clamp(1, 50);
    let offset = (page - 1) * limit;
    let unresolved_sql = if unresolved_only {
        "AND r.status < 3"
    } else {
        ""
    };

    let rows: Vec<ReportRow> = if let Some(cid) = params.conversation_id {
        let sql = format!(
            r#"
            SELECT r.id, r.reasons, r.description, r.status, r.reporter_id,
                   NULL::BIGINT AS suspect_message_id, r.suspect_conversation_id, r.created_at
            FROM report r
            WHERE r.type = 4 AND r.suspect_conversation_id = $1 {unresolved}
            ORDER BY r.created_at DESC LIMIT $2 OFFSET $3
            "#,
            unresolved = unresolved_sql
        );
        sqlx::query_as::<_, ReportRow>(&sql)
            .bind(cid)
            .bind(limit)
            .bind(offset)
            .fetch_all(&pool)
            .await?
    } else {
        let sql = format!(
            r#"
            SELECT r.id, r.reasons, r.description, r.status, r.reporter_id,
                   NULL::BIGINT AS suspect_message_id, r.suspect_conversation_id, r.created_at
            FROM report r
            WHERE r.type = 4 AND r.suspect_conversation_id IS NOT NULL {unresolved}
            ORDER BY r.created_at DESC LIMIT $1 OFFSET $2
            "#,
            unresolved = unresolved_sql
        );
        sqlx::query_as::<_, ReportRow>(&sql)
            .bind(limit)
            .bind(offset)
            .fetch_all(&pool)
            .await?
    };

    let mut list = Vec::with_capacity(rows.len());
    for report in rows {
        let conv_id = report.suspect_conversation_id.unwrap_or(0);

        let history_rows = sqlx::query_as::<_, MessageRow>(
            r#"
            SELECT cm.id, cm.conversation_id, cm.user_id AS sender_id,
                   (SELECT cm2.user_id FROM conversation_member cm2
                     WHERE cm2.conversation_id = cm.conversation_id
                       AND cm2.user_id != cm.user_id
                     ORDER BY cm2.user_id LIMIT 1) AS recipient_id,
                   cm.body, cm.created_at, cm.read, cm.deleted, cm.reported
            FROM chat_message cm
            WHERE cm.conversation_id = $1
            ORDER BY cm.created_at DESC
            LIMIT $2
            "#,
        )
        .bind(conv_id)
        .bind(message_history_limit)
        .fetch_all(&pool)
        .await?;

        let mut message_history = Vec::with_capacity(history_rows.len());
        for row in history_rows {
            if let Ok(view) = message_row_to_view(&pool, &row).await {
                message_history.push(view);
            }
        }

        let members: Vec<serde_json::Value> = sqlx::query_as::<_, PersonRow>(
            r#"
            SELECT u.id, u.user_name, u.title, u.banned, u.deleted, u.bot, u.created, u.instance_id, u.about, u.about_html
            FROM conversation_member cm
            JOIN "user" u ON u.id = cm.user_id
            WHERE cm.conversation_id = $1
            "#,
        )
        .bind(conv_id)
        .fetch_all(&pool)
        .await?
        .iter()
        .map(person_json)
        .collect();

        let conv_info: Option<(i64, DateTime<Utc>, DateTime<Utc>)> = sqlx::query_as(
            "SELECT user_id, created_at, updated_at FROM conversation WHERE id = $1",
        )
        .bind(conv_id)
        .fetch_optional(&pool)
        .await?;

        let (conv_creator_id, conv_created, conv_updated) =
            conv_info.unwrap_or((0, Utc::now(), Utc::now()));

        let creator = match fetch_person(&pool, report.reporter_id.unwrap_or(0)).await {
            Ok(p) => person_json(&p),
            Err(_) => json!({"id": report.reporter_id}),
        };

        list.push(json!({
            "conversation_report": {
                "id": report.id,
                "creator_id": report.reporter_id,
                "conversation_id": conv_id,
                "reason": report.reasons,
                "description": report.description,
                "resolved": report.status == REPORT_STATE_RESOLVED,
                "published": report.created_at,
            },
            "conversation_information": {
                "id": conv_id,
                "members": members,
                "creator_id": conv_creator_id,
                "published": conv_created,
                "updated": conv_updated,
            },
            "message_history": message_history,
            "creator": creator,
        }));
    }

    Ok(Json(ConversationReportListResponse {
        conversation_reports: list,
        next_page: None,
    }))
}

// ---------------------------------------------------------------------------
// 12. PUT /private_message/report/resolve — admin
// ---------------------------------------------------------------------------

pub async fn resolve_report(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<PutReportResolveRequest>,
) -> AppResult<Json<serde_json::Value>> {
    require_admin(&pool, auth.user_id).await?;

    let status = if req.resolved {
        REPORT_STATE_RESOLVED
    } else {
        REPORT_STATE_NEW
    };

    let report: Option<ReportRow> = sqlx::query_as(
        r#"
        UPDATE report
        SET status = $1, updated = NOW()
        WHERE id = $2 AND type = 4 AND targets ->> 'suspect_message_id' IS NOT NULL
        RETURNING id, reasons, description, status, reporter_id,
                  (targets ->> 'suspect_message_id')::BIGINT AS suspect_message_id,
                  suspect_conversation_id, created_at
        "#,
    )
    .bind(status)
    .bind(req.report_id)
    .fetch_optional(&pool)
    .await?;

    let report =
        report.ok_or_else(|| AppError::BadRequest("invalid target of resolution".to_string()))?;

    let msg_id = report.suspect_message_id.unwrap_or(0);
    let message = fetch_message_for_any(&pool, msg_id).await?;
    let creator = fetch_person(&pool, message.sender_id.unwrap_or(0)).await?;

    Ok(Json(json!({
        "private_message_report_view": pm_report_view(&message, &creator, &report)
    })))
}

// ---------------------------------------------------------------------------
// 13. PUT /private_message/conversation/report/resolve — admin
// ---------------------------------------------------------------------------

pub async fn resolve_conversation_report(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<PutReportResolveRequest>,
) -> AppResult<Json<SuccessResponse>> {
    require_admin(&pool, auth.user_id).await?;

    let status = if req.resolved {
        REPORT_STATE_RESOLVED
    } else {
        REPORT_STATE_NEW
    };

    let result = sqlx::query(
        r#"
        UPDATE report
        SET status = $1, updated = NOW()
        WHERE id = $2 AND type = 4 AND suspect_conversation_id IS NOT NULL
        "#,
    )
    .bind(status)
    .bind(req.report_id)
    .execute(&pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::BadRequest(
            "invalid target of resolution".to_string(),
        ));
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
// Router builder
// ---------------------------------------------------------------------------

pub fn router() -> Router<PgPool> {
    use axum::routing::{get, post as axum_post, put};

    Router::new()
        .route("/list", get(list))
        .route("/conversation", get(conversation))
        .route("/conversation/leave", axum_post(leave_conversation))
        .route("/", axum_post(create))
        .route("/", put(edit))
        .route("/mark_as_read", axum_post(mark_as_read))
        .route("/delete", axum_post(delete))
        .route("/report", axum_post(report))
        .route("/conversation/report", axum_post(report_conversation))
        .route("/report/list", get(report_list))
        .route("/conversation/report/list", get(conversation_report_list))
        .route("/report/resolve", put(resolve_report))
        .route(
            "/conversation/report/resolve",
            put(resolve_conversation_report),
        )
}

fn pm_report_view(row: &MessageRow, creator: &PersonRow, report: &ReportRow) -> serde_json::Value {
    let recipient_id = row.recipient_id.unwrap_or(0);
    let local = creator.instance_id.unwrap_or(1) == 1 && recipient_id != 0;
    json!({
        "private_message_report": {
            "id": report.id,
            "creator_id": report.reporter_id,
            "private_message_id": row.id,
            "original_pm_text": row.body.clone().unwrap_or_default(),
            "reason": report.reasons,
            "resolved": report.status == REPORT_STATE_RESOLVED,
            "published": report.created_at,
        },
        "private_message": {
            "id": row.id,
            "creator_id": row.sender_id.unwrap_or(0),
            "recipient_id": recipient_id,
            "content": if row.deleted {
                "Deleted by author".to_string()
            } else {
                row.body.clone().unwrap_or_default()
            },
            "deleted": row.deleted,
            "read": row.read,
            "published": row.created_at,
            "ap_id": format!("/private_message/{}", row.id),
            "local": local,
        },
        "private_message_creator": person_json(creator),
        "creator": json!({ "id": report.reporter_id }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_private_message_request_deserialize() {
        let json = r#"{"content": "Hello", "recipient_id": 42}"#;
        let req: CreatePrivateMessageRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.content, "Hello");
        assert_eq!(req.recipient_id, 42);
    }

    #[test]
    fn test_edit_private_message_request_deserialize() {
        let json = r#"{"private_message_id": 7, "content": "Edited"}"#;
        let req: EditPrivateMessageRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.private_message_id, 7);
        assert_eq!(req.content, "Edited");
    }

    #[test]
    fn test_mark_read_request_deserialize() {
        let json = r#"{"private_message_id": 7, "read": true}"#;
        let req: MarkPrivateMessageAsReadRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.read, true);
    }

    #[test]
    fn test_report_resolve_request_deserialize() {
        let json = r#"{"report_id": 7, "resolved": true}"#;
        let req: PutReportResolveRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.report_id, 7);
        assert_eq!(req.resolved, true);
    }

    #[test]
    fn test_pm_json_deleted_content() {
        let row = MessageRow {
            id: 1,
            conversation_id: 2,
            sender_id: Some(3),
            recipient_id: Some(4),
            body: Some("secret".to_string()),
            created_at: Utc::now(),
            read: false,
            deleted: true,
            reported: false,
        };
        let creator = PersonRow {
            id: 3,
            user_name: "alice".to_string(),
            title: None,
            banned: false,
            deleted: false,
            bot: false,
            created: Utc::now(),
            instance_id: Some(1),
            about: None,
            about_html: None,
        };
        let recipient = PersonRow {
            id: 4,
            user_name: "bob".to_string(),
            title: None,
            banned: false,
            deleted: false,
            bot: false,
            created: Utc::now(),
            instance_id: Some(1),
            about: None,
            about_html: None,
        };
        let view = pm_json(&row, &creator, &recipient, true);
        assert_eq!(view.private_message.content, "Deleted by author");
        assert!(view.private_message.deleted);
    }
}
