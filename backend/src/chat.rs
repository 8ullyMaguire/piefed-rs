use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct CreateConversationRequest {
    pub recipient_username: String,
    pub body: String,
}

#[derive(Debug, Serialize)]
pub struct ConversationResponse {
    pub id: i64,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub last_message: Option<LastMessage>,
    pub other_user: Option<ConversationParticipant>,
}

#[derive(Debug, Serialize)]
pub struct LastMessage {
    pub body: Option<String>,
    pub sender_username: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Serialize)]
pub struct ConversationParticipant {
    pub user_id: i64,
    pub username: String,
}

#[derive(Debug, Deserialize)]
pub struct PaginationParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct PaginatedConversations {
    pub conversations: Vec<ConversationResponse>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Deserialize)]
pub struct SendMessageRequest {
    pub body: String,
}

#[derive(Debug, Serialize)]
pub struct ChatMessageResponse {
    pub id: i64,
    pub conversation_id: i64,
    pub sender_id: i64,
    pub sender_username: String,
    pub body: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub read: bool,
}

#[derive(Debug, Serialize)]
pub struct PaginatedMessages {
    pub messages: Vec<ChatMessageResponse>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Serialize)]
pub struct SuccessResponse {
    pub success: bool,
}

// ---------------------------------------------------------------------------
// Internal DB rows
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct ConversationRow {
    id: i64,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct LastMessageRow {
    body: Option<String>,
    sender_username: String,
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ParticipantRow {
    user_id: i64,
    username: String,
}

#[derive(Debug, sqlx::FromRow)]
struct ChatMessageRow {
    id: i64,
    conversation_id: i64,
    user_id: i64,
    sender_username: String,
    body: Option<String>,
    created_at: chrono::DateTime<chrono::Utc>,
    read: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct CountRow {
    count: i64,
}

// ---------------------------------------------------------------------------
// WebSocket support (preserved from original)
// ---------------------------------------------------------------------------

pub type ChatState =
    std::sync::Arc<tokio::sync::RwLock<HashMap<String, tokio::sync::broadcast::Sender<String>>>>;

pub fn new_chat_state() -> ChatState {
    std::sync::Arc::new(tokio::sync::RwLock::new(HashMap::new()))
}

pub async fn ws_handler(
    ws: axum::extract::ws::WebSocketUpgrade,
    State(_pool): State<PgPool>,
) -> impl axum::response::IntoResponse {
    ws.on_upgrade(handle_socket)
}

async fn handle_socket(mut socket: axum::extract::ws::WebSocket) {
    while let Some(Ok(msg)) = socket.recv().await {
        if let axum::extract::ws::Message::Text(text) = msg {
            let _ = socket
                .send(axum::extract::ws::Message::Text(text))
                .await;
        }
    }
}

// ---------------------------------------------------------------------------
// POST /conversations — Create a new conversation (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn create_conversation(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<CreateConversationRequest>,
) -> AppResult<Json<ConversationResponse>> {
    // Validate body not empty
    if req.body.trim().is_empty() {
        return Err(AppError::Validation("Message body cannot be empty".into()));
    }

    // Look up the recipient user
    let recipient = sqlx::query_as::<_, ParticipantRow>(
        r#"SELECT id AS user_id, user_name AS username FROM "user" WHERE user_name = $1"#,
    )
    .bind(&req.recipient_username)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User '{}' not found", req.recipient_username)))?;

    // Cannot message yourself
    if recipient.user_id == auth_user.user_id {
        return Err(AppError::Validation(
            "Cannot create conversation with yourself".into(),
        ));
    }

    // Check if a conversation already exists between these two users
    let existing: Option<(i64,)> = sqlx::query_as(
        r#"
        SELECT cm.conversation_id
        FROM conversation_member cm
        WHERE cm.user_id IN ($1, $2)
        GROUP BY cm.conversation_id
        HAVING COUNT(DISTINCT cm.user_id) = 2
        LIMIT 1
        "#,
    )
    .bind(auth_user.user_id)
    .bind(recipient.user_id)
    .fetch_optional(&pool)
    .await?;

    let conversation_id = if let Some((existing_id,)) = existing {
        existing_id
    } else {
        // Create new conversation
        let conv = sqlx::query_as::<_, ConversationRow>(
            r#"
            INSERT INTO conversation (user_id, read, created_at, updated_at)
            VALUES ($1, FALSE, NOW(), NOW())
            RETURNING id, created_at, updated_at
            "#,
        )
        .bind(auth_user.user_id)
        .fetch_one(&pool)
        .await?;

        // Add both members
        sqlx::query(
            "INSERT INTO conversation_member (conversation_id, user_id) VALUES ($1, $2)",
        )
        .bind(conv.id)
        .bind(auth_user.user_id)
        .execute(&pool)
        .await?;

        sqlx::query(
            "INSERT INTO conversation_member (conversation_id, user_id) VALUES ($1, $2)",
        )
        .bind(conv.id)
        .bind(recipient.user_id)
        .execute(&pool)
        .await?;

        conv.id
    };

    // Insert the initial message
    sqlx::query(
        r#"
        INSERT INTO chat_message (conversation_id, user_id, body, created_at, read)
        VALUES ($1, $2, $3, NOW(), FALSE)
        "#,
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .bind(&req.body)
    .execute(&pool)
    .await?;

    // Update conversation timestamp
    sqlx::query(
        "UPDATE conversation SET updated_at = NOW() WHERE id = $1",
    )
    .bind(conversation_id)
    .execute(&pool)
    .await?;

    // Fetch conversation details for response
    let conv = sqlx::query_as::<_, ConversationRow>(
        "SELECT id, created_at, updated_at FROM conversation WHERE id = $1",
    )
    .bind(conversation_id)
    .fetch_one(&pool)
    .await?;

    let last_msg = get_last_message(&pool, conversation_id).await?;
    let other_user = Some(ConversationParticipant {
        user_id: recipient.user_id,
        username: recipient.username,
    });

    Ok(Json(ConversationResponse {
        id: conv.id,
        created_at: conv.created_at,
        updated_at: conv.updated_at,
        last_message: last_msg,
        other_user,
    }))
}

// ---------------------------------------------------------------------------
// GET /conversations — List user's conversations (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn list_conversations(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Query(params): Query<PaginationParams>,
) -> AppResult<Json<PaginatedConversations>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(20).min(100);
    let offset = (page - 1) * per_page;

    // Count total conversations for the user
    let count_row = sqlx::query_as::<_, CountRow>(
        r#"
        SELECT COUNT(*) AS count
        FROM conversation_member cm
        WHERE cm.user_id = $1
        "#,
    )
    .bind(auth_user.user_id)
    .fetch_one(&pool)
    .await?;

    // Fetch conversations with last message preview
    let rows: Vec<(i64, chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>)> =
        sqlx::query_as(
            r#"
            SELECT c.id, c.created_at, c.updated_at
            FROM conversation c
            INNER JOIN conversation_member cm ON cm.conversation_id = c.id
            WHERE cm.user_id = $1
            ORDER BY c.updated_at DESC
            LIMIT $2 OFFSET $3
            "#,
        )
        .bind(auth_user.user_id)
        .bind(per_page)
        .bind(offset)
        .fetch_all(&pool)
        .await?;

    let mut conversations = Vec::with_capacity(rows.len());
    for (id, created_at, updated_at) in rows {
        let last_message = get_last_message(&pool, id).await?;
        let other_user = get_other_participant(&pool, id, auth_user.user_id).await?;

        conversations.push(ConversationResponse {
            id,
            created_at,
            updated_at,
            last_message,
            other_user,
        });
    }

    Ok(Json(PaginatedConversations {
        conversations,
        total: count_row.count,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// GET /conversations/:id — Get conversation messages (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn get_conversation_messages(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(conversation_id): Path<i64>,
    Query(params): Query<PaginationParams>,
) -> AppResult<Json<PaginatedMessages>> {
    // Validate user is a member
    let is_member: Option<(i64,)> = sqlx::query_as(
        "SELECT conversation_id FROM conversation_member WHERE conversation_id = $1 AND user_id = $2",
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .fetch_optional(&pool)
    .await?;

    if is_member.is_none() {
        return Err(AppError::NotFound("Conversation not found".into()));
    }

    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(50).min(200);
    let offset = (page - 1) * per_page;

    // Count total messages
    let count_row = sqlx::query_as::<_, CountRow>(
        "SELECT COUNT(*) AS count FROM chat_message WHERE conversation_id = $1",
    )
    .bind(conversation_id)
    .fetch_one(&pool)
    .await?;

    // Fetch messages
    let rows = sqlx::query_as::<_, ChatMessageRow>(
        r#"
        SELECT
            cm.id,
            cm.conversation_id,
            cm.user_id,
            u.user_name AS sender_username,
            cm.body,
            cm.created_at,
            cm.read
        FROM chat_message cm
        INNER JOIN "user" u ON u.id = cm.user_id
        WHERE cm.conversation_id = $1
        ORDER BY cm.created_at ASC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(conversation_id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&pool)
    .await?;

    // Mark messages from other users as read
    sqlx::query(
        r#"
        UPDATE chat_message
        SET read = TRUE
        WHERE conversation_id = $1
          AND user_id != $2
          AND read = FALSE
        "#,
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .execute(&pool)
    .await?;

    let messages: Vec<ChatMessageResponse> = rows
        .into_iter()
        .map(|r| ChatMessageResponse {
            id: r.id,
            conversation_id: r.conversation_id,
            sender_id: r.user_id,
            sender_username: r.sender_username,
            body: r.body,
            created_at: r.created_at,
            read: r.read,
        })
        .collect();

    Ok(Json(PaginatedMessages {
        messages,
        total: count_row.count,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// POST /conversations/:id/messages — Send message (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn send_message(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(conversation_id): Path<i64>,
    Json(req): Json<SendMessageRequest>,
) -> AppResult<Json<ChatMessageResponse>> {
    // Validate body not empty
    if req.body.trim().is_empty() {
        return Err(AppError::Validation("Message body cannot be empty".into()));
    }

    // Validate user is a member
    let is_member: Option<(i64,)> = sqlx::query_as(
        "SELECT conversation_id FROM conversation_member WHERE conversation_id = $1 AND user_id = $2",
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .fetch_optional(&pool)
    .await?;

    if is_member.is_none() {
        return Err(AppError::NotFound("Conversation not found".into()));
    }

    // Insert message
    let row = sqlx::query_as::<_, ChatMessageRow>(
        r#"
        INSERT INTO chat_message (conversation_id, user_id, body, created_at, read)
        VALUES ($1, $2, $3, NOW(), FALSE)
        RETURNING
            id,
            conversation_id,
            user_id,
            (SELECT user_name FROM "user" WHERE id = $2) AS sender_username,
            body,
            created_at,
            read
        "#,
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .bind(&req.body)
    .fetch_one(&pool)
    .await?;

    // Update conversation timestamp
    sqlx::query(
        "UPDATE conversation SET updated_at = NOW(), read = FALSE WHERE id = $1",
    )
    .bind(conversation_id)
    .execute(&pool)
    .await?;

    Ok(Json(ChatMessageResponse {
        id: row.id,
        conversation_id: row.conversation_id,
        sender_id: row.user_id,
        sender_username: row.sender_username,
        body: row.body,
        created_at: row.created_at,
        read: row.read,
    }))
}

// ---------------------------------------------------------------------------
// DELETE /conversations/:id — Leave conversation (REQUIRES AUTH)
// ---------------------------------------------------------------------------

pub async fn leave_conversation(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(conversation_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    // Validate user is a member
    let is_member: Option<(i64,)> = sqlx::query_as(
        "SELECT conversation_id FROM conversation_member WHERE conversation_id = $1 AND user_id = $2",
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .fetch_optional(&pool)
    .await?;

    if is_member.is_none() {
        return Err(AppError::NotFound("Conversation not found".into()));
    }

    // Remove the user from the conversation
    sqlx::query(
        "DELETE FROM conversation_member WHERE conversation_id = $1 AND user_id = $2",
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .execute(&pool)
    .await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

async fn get_last_message(
    pool: &PgPool,
    conversation_id: i64,
) -> Result<Option<LastMessage>, sqlx::Error> {
    let row: Option<LastMessageRow> = sqlx::query_as(
        r#"
        SELECT
            cm.body,
            u.user_name AS sender_username,
            cm.created_at
        FROM chat_message cm
        INNER JOIN "user" u ON u.id = cm.user_id
        WHERE cm.conversation_id = $1
        ORDER BY cm.created_at DESC
        LIMIT 1
        "#,
    )
    .bind(conversation_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| LastMessage {
        body: r.body,
        sender_username: r.sender_username,
        created_at: r.created_at,
    }))
}

async fn get_other_participant(
    pool: &PgPool,
    conversation_id: i64,
    current_user_id: i64,
) -> Result<Option<ConversationParticipant>, sqlx::Error> {
    let row: Option<ParticipantRow> = sqlx::query_as(
        r#"
        SELECT
            cm.user_id,
            u.user_name AS username
        FROM conversation_member cm
        INNER JOIN "user" u ON u.id = cm.user_id
        WHERE cm.conversation_id = $1 AND cm.user_id != $2
        LIMIT 1
        "#,
    )
    .bind(conversation_id)
    .bind(current_user_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| ConversationParticipant {
        user_id: r.user_id,
        username: r.username,
    }))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_conversation_request_deserialize() {
        let json = r#"{"recipient_username": "alice", "body": "Hello!"}"#;
        let req: CreateConversationRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.recipient_username, "alice");
        assert_eq!(req.body, "Hello!");
    }

    #[test]
    fn test_send_message_request_deserialize() {
        let json = r#"{"body": "Hello!"}"#;
        let req: SendMessageRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.body, "Hello!");
    }

    #[test]
    fn test_pagination_defaults() {
        let params: PaginationParams = serde_json::from_str("{}").unwrap();
        assert_eq!(params.page, None);
        assert_eq!(params.per_page, None);
    }

    #[test]
    fn test_success_response_serialize() {
        let resp = SuccessResponse { success: true };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"success\":true"));
    }
}
