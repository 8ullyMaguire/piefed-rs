use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, Query, State,
    },
    routing::{delete, get, post as axum_post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::broadcast;
use tokio::sync::RwLock;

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

pub type ChatState = Arc<RwLock<HashMap<String, broadcast::Sender<String>>>>;

/// Process-global chat hub, lazily initialized. Handlers only need
/// `State<PgPool>`; the broadcast registry lives here so the router can stay
/// a plain `Router<PgPool>`.
pub fn chat_state() -> &'static ChatState {
    static STATE: std::sync::OnceLock<ChatState> = std::sync::OnceLock::new();
    STATE.get_or_init(|| Arc::new(RwLock::new(HashMap::new())))
}

pub fn new_chat_state() -> ChatState {
    Arc::new(RwLock::new(HashMap::new()))
}

/// Shared helper: persist a chat message and notify the recipient.
///
/// Inserts into `chat_message`, bumps the conversation `updated_at`, and
/// creates a `notification` row (notif_type 7 = NOTIF_MESSAGE) for every
/// other member. Returns the inserted message id.
pub async fn persist_and_notify(
    pool: &PgPool,
    conversation_id: i64,
    sender_id: i64,
    sender_username: &str,
    body: &str,
) -> AppResult<i64> {
    let message_id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO chat_message (conversation_id, user_id, body, created_at, read)
        VALUES ($1, $2, $3, NOW(), FALSE)
        RETURNING id
        "#,
    )
    .bind(conversation_id)
    .bind(sender_id)
    .bind(body)
    .fetch_one(pool)
    .await?;

    sqlx::query("UPDATE conversation SET updated_at = NOW(), read = FALSE WHERE id = $1")
        .bind(conversation_id)
        .execute(pool)
        .await?;

    // Notify every other conversation member.
    let targets = json!({
        "gen": "0",
        "conversation_id": conversation_id,
        "message_id": message_id
    });
    let recipients: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM conversation_member WHERE conversation_id = $1 AND user_id != $2",
    )
    .bind(conversation_id)
    .bind(sender_id)
    .fetch_all(pool)
    .await?;

    for recipient_id in recipients {
        // pyfedi: NOTIF_MESSAGE with subtype 'chat_message'
        // (app/api/alpha/utils/private_message.py:171).
        sqlx::query(
            r#"
            INSERT INTO notification (
                user_id, author_id, title, url, notif_type, subtype, targets, read
            )
            VALUES ($1, $2, $3, $4, 7, 'chat_message', $5, FALSE)
            "#,
        )
        .bind(recipient_id)
        .bind(sender_id)
        .bind(format!("New message from {}", sender_username))
        .bind(format!("/chat/{conversation_id}#message_{message_id}"))
        .bind(&targets)
        .execute(pool)
        .await?;

        sqlx::query(
            "UPDATE \"user\" SET unread_notifications = unread_notifications + 1 WHERE id = $1",
        )
        .bind(recipient_id)
        .execute(pool)
        .await?;
    }

    Ok(message_id)
}

/// WebSocket chat endpoint.
///
/// Authentication: `?token=<jwt>` query param. The first client frame must be
/// `{"type": "join", "conversation_id": N}` — the server verifies membership
/// before subscribing. Afterwards, frames `{"type": "message", "body": "..."}`
/// are persisted (chat_message), a notification is created for the recipient,
/// and the message is broadcast to every subscriber of the conversation.
///
/// Outgoing frames: `{"type": "message", "conversation_id", "message": {...}}`
pub async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(params): Query<HashMap<String, String>>,
    State(pool): State<PgPool>,
) -> impl axum::response::IntoResponse {
    let user = params
        .get("token")
        .and_then(|t| crate::auth_middleware::verify_token(t).ok())
        .map(|c| AuthUser::from_claims(&c));

    ws.on_upgrade(move |socket| handle_socket(socket, pool, chat_state().clone(), user))
}

async fn handle_socket(
    socket: WebSocket,
    pool: PgPool,
    chat_state: ChatState,
    user: Option<AuthUser>,
) {
    let (mut sender, mut receiver) = socket.split();

    // Wait for the join frame.
    let join = receiver.next().await;
    if let Some(Ok(Message::Text(text))) = join {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) {
            if parsed.get("type").and_then(|t| t.as_str()) == Some("join") {
                if let (Some(user), Some(cid)) = (
                    user.clone(),
                    parsed.get("conversation_id").and_then(|c| c.as_i64()),
                ) {
                    // Membership check against the DB.
                    let is_member: bool = sqlx::query_scalar(
                        "SELECT EXISTS(SELECT 1 FROM conversation_member WHERE conversation_id = $1 AND user_id = $2)",
                    )
                    .bind(cid)
                    .bind(user.user_id)
                    .fetch_one(&pool)
                    .await
                    .unwrap_or(false);

                    if is_member {
                        // Subscribe to this conversation's broadcast channel, and
                        // RELEASE the hub's write lock before entering the
                        // message loop.
                        //
                        // The lock is taken only to get-or-create the channel.
                        // Holding it across the loop was a deadlock, for two
                        // separate reasons:
                        //
                        //  1. The loop takes a READ lock on the same RwLock to
                        //     broadcast (the old `chat_state.read().await`).
                        //     Tokio's RwLock is not reentrant and is
                        //     write-preferring, so a read requested by a task
                        //     that still holds the write guard never completes —
                        //     the connection hung on its first message. The
                        //     `drop(tx)` that was supposed to end the guard's
                        //     life dropped a `&mut Sender` instead (a no-op the
                        //     compiler flagged), and shadowing the guard did not
                        //     release it either.
                        //  2. The hub is process-global. One connection holding
                        //     the write lock blocks every OTHER chat
                        //     connection's join, so a single stuck client
                        //     silenced the whole feature.
                        //
                        // Cloning the `Sender` also removes the lock from the
                        // broadcast path entirely: the channel this connection
                        // subscribed to is the one it broadcasts on, so the map
                        // lookup it used to do was both unnecessary and a second
                        // way to deadlock.
                        let (tx, mut rx) = {
                            let mut guard = chat_state.write().await;
                            let sender = guard
                                .entry(cid.to_string())
                                .or_insert_with(|| broadcast::channel(128).0);
                            (sender.clone(), sender.subscribe())
                        };

                        let _ = sender
                            .send(Message::Text(
                                json!({"type": "joined", "conversation_id": cid})
                                    .to_string()
                                    .into(),
                            ))
                            .await;

                        // Forward broadcasts to this socket.
                        let send_task = tokio::spawn(async move {
                            while let Ok(msg) = rx.recv().await {
                                if sender.send(Message::Text(msg.into())).await.is_err() {
                                    break;
                                }
                            }
                        });

                        while let Some(Ok(frame)) = receiver.next().await {
                            match frame {
                                Message::Text(text) => {
                                    let Ok(parsed) =
                                        serde_json::from_str::<serde_json::Value>(&text)
                                    else {
                                        continue;
                                    };
                                    if parsed.get("type").and_then(|t| t.as_str())
                                        != Some("message")
                                    {
                                        continue;
                                    }
                                    let Some(body) = parsed.get("body").and_then(|b| b.as_str())
                                    else {
                                        continue;
                                    };
                                    if body.trim().is_empty() {
                                        continue;
                                    }

                                    let persisted = persist_and_notify(
                                        &pool,
                                        cid,
                                        user.user_id,
                                        &user.username,
                                        body,
                                    )
                                    .await;
                                    let Ok(message_id) = persisted else {
                                        continue;
                                    };

                                    let outbound = json!({
                                        "type": "message",
                                        "conversation_id": cid,
                                        "message": {
                                            "id": message_id,
                                            "conversation_id": cid,
                                            "sender_id": user.user_id,
                                            "sender_username": user.username,
                                            "body": body,
                                            "created_at": Utc::now(),
                                            "read": false,
                                        }
                                    })
                                    .to_string();

                                    // Broadcast on the channel this connection
                                    // subscribed to — no lock, no map lookup, and
                                    // no way to deadlock on the hub.
                                    let _ = tx.send(outbound);
                                }
                                Message::Close(_) => break,
                                _ => {}
                            }
                        }

                        send_task.abort();
                    } else {
                        let _ = sender
                            .send(Message::Text(
                                json!({"type": "error", "error": "not a member"})
                                    .to_string()
                                    .into(),
                            ))
                            .await;
                        let _ = sender.send(Message::Close(None)).await;
                    }
                } else {
                    let _ = sender.send(Message::Close(None)).await;
                }
            } else {
                let _ = sender.send(Message::Close(None)).await;
            }
        } else {
            let _ = sender.send(Message::Close(None)).await;
        }
    } else {
        let _ = sender.send(Message::Close(None)).await;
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
        sqlx::query("INSERT INTO conversation_member (conversation_id, user_id) VALUES ($1, $2)")
            .bind(conv.id)
            .bind(auth_user.user_id)
            .execute(&pool)
            .await?;

        sqlx::query("INSERT INTO conversation_member (conversation_id, user_id) VALUES ($1, $2)")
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
    sqlx::query("UPDATE conversation SET updated_at = NOW() WHERE id = $1")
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
    let rows: Vec<(
        i64,
        chrono::DateTime<chrono::Utc>,
        chrono::DateTime<chrono::Utc>,
    )> = sqlx::query_as(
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

    let message_id = persist_and_notify(
        &pool,
        conversation_id,
        auth_user.user_id,
        &auth_user.username,
        &req.body,
    )
    .await?;

    let response = ChatMessageResponse {
        id: message_id,
        conversation_id,
        sender_id: auth_user.user_id,
        sender_username: auth_user.username,
        body: Some(req.body),
        created_at: Utc::now(),
        read: false,
    };

    // Broadcast to everyone subscribed to this conversation (including the
    // sender's other devices).
    let outbound = json!({
        "type": "message",
        "conversation_id": conversation_id,
        "message": {
            "id": response.id,
            "conversation_id": response.conversation_id,
            "sender_id": response.sender_id,
            "sender_username": response.sender_username,
            "body": response.body,
            "created_at": response.created_at,
            "read": response.read,
        }
    })
    .to_string();
    let tx = chat_state().read().await;
    if let Some(tx) = tx.get(&conversation_id.to_string()) {
        let _ = tx.send(outbound);
    }
    drop(tx);

    Ok(Json(response))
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
    sqlx::query("DELETE FROM conversation_member WHERE conversation_id = $1 AND user_id = $2")
        .bind(conversation_id)
        .bind(auth_user.user_id)
        .execute(&pool)
        .await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
// DELETE /conversations/:id/message/:message_id — Delete a message
// (sender, conversation member, community mod, or admin may delete)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct DeleteMessageRequest {
    /// Optional body replacement (pyfedi keeps the row with `deleted = true`).
    #[serde(default)]
    pub replace_with: Option<String>,
}

pub async fn delete_message(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path((conversation_id, message_id)): Path<(i64, i64)>,
    Json(req): Json<DeleteMessageRequest>,
) -> AppResult<Json<SuccessResponse>> {
    // Fetch the message and confirm it belongs to this conversation.
    let msg: Option<(i64, Option<i64>)> =
        sqlx::query_as("SELECT user_id, conversation_id FROM chat_message WHERE id = $1")
            .bind(message_id)
            .fetch_optional(&pool)
            .await?;
    let (sender_id, actual_conv) =
        msg.ok_or_else(|| AppError::NotFound("Message not found".into()))?;
    if actual_conv != Some(conversation_id) {
        return Err(AppError::NotFound(
            "Message not found in conversation".into(),
        ));
    }

    // Permission: the sender, any conversation member, a moderator of a
    // community the sender belongs to, or an admin may delete.
    let is_member: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM conversation_member WHERE conversation_id = $1 AND user_id = $2)",
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .fetch_one(&pool)
    .await?;

    let is_mod = {
        let moderated: Vec<i64> = sqlx::query_scalar(
            r#"
            SELECT cm.community_id
            FROM community_member cm
            JOIN community_member sender_m ON sender_m.community_id = cm.community_id
            WHERE cm.user_id = $1 AND cm.role >= 2 AND sender_m.user_id = $2
            "#,
        )
        .bind(auth_user.user_id)
        .bind(sender_id)
        .fetch_all(&pool)
        .await?;
        !moderated.is_empty()
    };

    let is_admin: bool =
        ferrisfeed_backend::post::is_admin_or_staff(&pool, auth_user.user_id).await?;

    if auth_user.user_id != sender_id && !is_member && !is_mod && !is_admin {
        return Err(AppError::Forbidden("Forbidden".into()));
    }

    // Soft delete: keep the row (parity with pyfedi's `deleted` flag) but blank
    // the body. If the caller supplied a replacement, use it.
    let replacement = req
        .replace_with
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "[deleted]".to_string());
    sqlx::query("UPDATE chat_message SET body = $1 WHERE id = $2")
        .bind(replacement)
        .bind(message_id)
        .execute(&pool)
        .await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
// POST /conversations/:id/report — Report a conversation (member or admin)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ReportConversationRequest {
    pub reasons: String,
    #[serde(default)]
    pub description: Option<String>,
}

pub async fn report_conversation(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(conversation_id): Path<i64>,
    Json(req): Json<ReportConversationRequest>,
) -> AppResult<Json<SuccessResponse>> {
    if req.reasons.trim().is_empty() {
        return Err(AppError::Validation(
            "Report reasons cannot be empty".into(),
        ));
    }

    let is_member: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM conversation_member WHERE conversation_id = $1 AND user_id = $2)",
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .fetch_one(&pool)
    .await?;

    let is_admin: bool =
        ferrisfeed_backend::post::is_admin_or_staff(&pool, auth_user.user_id).await?;

    if !is_member && !is_admin {
        return Err(AppError::Forbidden("Forbidden".into()));
    }

    let targets = json!({
        "gen": "0",
        "suspect_conversation_id": conversation_id,
        "reporter_id": auth_user.user_id
    });

    // type=4 is REPORT_TYPE_MESSAGE (pyfedi constants).
    sqlx::query(
        r#"
        INSERT INTO report (
            reasons, description, type, reporter_id,
            suspect_conversation_id, source_instance_id, targets, created_at, updated
        )
        VALUES ($1, $2, 4, $3, $4, NULL, $5, NOW(), NOW())
        "#,
    )
    .bind(req.reasons.trim())
    .bind(req.description)
    .bind(auth_user.user_id)
    .bind(conversation_id)
    .bind(&targets)
    .execute(&pool)
    .await?;

    // Flag the conversation as reported.
    sqlx::query("UPDATE conversation SET reported = TRUE WHERE id = $1")
        .bind(conversation_id)
        .execute(&pool)
        .await?;

    // Notify site admins (notif_type 20 = NOTIF_REPORT).
    let admins = ferrisfeed_backend::post::admin_ids(&pool).await?;

    for admin_id in admins {
        // pyfedi: NOTIF_REPORT (20) with subtype 'chat_conversation_reported'
        // (app/api/alpha/utils/private_message.py:254).
        sqlx::query(
            r#"
            INSERT INTO notification (
                user_id, author_id, title, url, notif_type, subtype, targets, read
            )
            VALUES ($1, $2, $3, $4, 20, 'chat_conversation_reported', $5, FALSE)
            "#,
        )
        .bind(admin_id)
        .bind(auth_user.user_id)
        .bind("Reported conversation with user")
        .bind("/admin/reports")
        .bind(&targets)
        .execute(&pool)
        .await?;
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
// POST /conversations/ban-from-mod — Community mod bans a user from chat
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct BanFromModRequest {
    pub community_id: i64,
    pub user_id: i64,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub banned_until: Option<DateTime<Utc>>,
}

pub async fn ban_from_mod(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<BanFromModRequest>,
) -> AppResult<Json<SuccessResponse>> {
    // Require mod/owner of the community, by the crate's one moderator check.
    if !crate::community::is_community_mod(&pool, auth_user.user_id, req.community_id).await? {
        return Err(AppError::Forbidden("Forbidden".into()));
    }

    if req.user_id == auth_user.user_id {
        return Err(AppError::BadRequest("Cannot ban yourself".into()));
    }

    let already_banned = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM community_ban WHERE user_id = $1 AND community_id = $2)",
    )
    .bind(req.user_id)
    .bind(req.community_id)
    .fetch_one(&pool)
    .await?;

    if !already_banned {
        sqlx::query(
            r#"
            INSERT INTO community_ban (
                user_id, community_id, banned_until, initiator_id, reason, created_at
            )
            VALUES ($1, $2, $3, $4, $5, NOW())
            "#,
        )
        .bind(req.user_id)
        .bind(req.community_id)
        .bind(req.banned_until)
        .bind(auth_user.user_id)
        .bind(&req.reason)
        .execute(&pool)
        .await?;
    }

    // Remove the user from any conversation that involves the banned user.
    let convs: Vec<i64> = sqlx::query_scalar(
        r#"
        SELECT DISTINCT cm.conversation_id
        FROM conversation_member cm
        WHERE cm.user_id = $1
        "#,
    )
    .bind(req.user_id)
    .fetch_all(&pool)
    .await?;

    for conv in convs {
        sqlx::query("DELETE FROM conversation_member WHERE conversation_id = $1 AND user_id = $2")
            .bind(conv)
            .bind(req.user_id)
            .execute(&pool)
            .await?;
    }

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
// POST /conversations/:id/block-instance — Block the instance of the other
// participant (member or admin)
// ---------------------------------------------------------------------------

pub async fn block_instance(
    auth_user: AuthUser,
    State(pool): State<PgPool>,
    Path(conversation_id): Path<i64>,
) -> AppResult<Json<SuccessResponse>> {
    let is_member: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM conversation_member WHERE conversation_id = $1 AND user_id = $2)",
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .fetch_one(&pool)
    .await?;

    let is_admin: bool =
        ferrisfeed_backend::post::is_admin_or_staff(&pool, auth_user.user_id).await?;

    if !is_member && !is_admin {
        return Err(AppError::Forbidden("Forbidden".into()));
    }

    // Find the other participant's instance (their own instance_id).
    let other_instance: Option<i64> = sqlx::query_scalar(
        r#"
        SELECT u.instance_id
        FROM conversation_member cm
        JOIN "user" u ON u.id = cm.user_id
        WHERE cm.conversation_id = $1
          AND cm.user_id != $2
        LIMIT 1
        "#,
    )
    .bind(conversation_id)
    .bind(auth_user.user_id)
    .fetch_optional(&pool)
    .await?;

    let instance_id =
        other_instance.ok_or_else(|| AppError::NotFound("No remote participant found".into()))?;

    sqlx::query(
        r#"
        INSERT INTO instance_block (user_id, instance_id)
        VALUES ($1, $2)
        ON CONFLICT (user_id, instance_id) DO NOTHING
        "#,
    )
    .bind(auth_user.user_id)
    .bind(instance_id)
    .execute(&pool)
    .await?;

    Ok(Json(SuccessResponse { success: true }))
}

// ---------------------------------------------------------------------------
/// Router helper — call from main.rs:
///   .merge(chat::router().with_state(pool.clone()))
/// (The WebSocket broadcast hub is process-global; see `chat_state()`.)
// ---------------------------------------------------------------------------

pub fn router() -> Router<PgPool> {
    Router::new()
        .route("/ws", get(ws_handler))
        .route("/conversations", axum_post(create_conversation))
        .route("/conversations", get(list_conversations))
        .route("/conversations/{id}", get(get_conversation_messages))
        .route("/conversations/{id}/messages", axum_post(send_message))
        .route("/conversations/{id}/leave", axum_post(leave_conversation))
        .route(
            "/conversations/{id}/message/{message_id}",
            delete(delete_message),
        )
        .route("/conversations/{id}/report", axum_post(report_conversation))
        .route("/conversations/ban-from-mod", axum_post(ban_from_mod))
        .route(
            "/conversations/{id}/block-instance",
            axum_post(block_instance),
        )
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
