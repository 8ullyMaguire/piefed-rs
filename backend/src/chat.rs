use axum::{
    extract::ws::{WebSocket, WebSocketUpgrade},
    extract::State,
    response::IntoResponse,
    Json,
};
use serde::{Deserialize, Serialize};
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use tokio::sync::broadcast;

#[derive(Debug, Deserialize)]
pub struct CreateConversationRequest {
    pub participant_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct SendMessageRequest {
    pub conversation_id: String,
    pub body: String,
}

#[derive(Debug, Serialize)]
pub struct ConversationResponse {
    pub id: String,
    pub participants: Vec<String>,
    pub last_message: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ChatMessage {
    pub id: String,
    pub conversation_id: String,
    pub sender_id: String,
    pub body: String,
}

pub type ChatState = std::sync::Arc<tokio::sync::RwLock<HashMap<String, broadcast::Sender<String>>>>;

pub fn new_chat_state() -> ChatState {
    std::sync::Arc::new(tokio::sync::RwLock::new(HashMap::new()))
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(_chat_state): State<ChatState>,
) -> impl IntoResponse {
    ws.on_upgrade(handle_socket)
}

async fn handle_socket(mut socket: WebSocket) {
    while let Some(Ok(msg)) = socket.recv().await {
        if let axum::extract::ws::Message::Text(text) = msg {
            let _ = socket.send(axum::extract::ws::Message::Text(text)).await;
        }
    }
}

pub async fn create_conversation(
    Json(req): Json<CreateConversationRequest>,
) -> Result<Json<ConversationResponse>, (axum::http::StatusCode, String)> {
    let conv_id = uuid::Uuid::new_v4().to_string();
    Ok(Json(ConversationResponse {
        id: conv_id,
        participants: req.participant_ids,
        last_message: None,
    }))
}

pub async fn send_message(
    Json(req): Json<SendMessageRequest>,
) -> Result<Json<ChatMessage>, (axum::http::StatusCode, String)> {
    let msg_id = uuid::Uuid::new_v4().to_string();
    Ok(Json(ChatMessage {
        id: msg_id,
        conversation_id: req.conversation_id,
        sender_id: "00000000-0000-0000-0000-000000000001".to_string(),
        body: req.body,
    }))
}

pub async fn list_messages(
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> Result<Json<Vec<ChatMessage>>, (axum::http::StatusCode, String)> {
    let _ = conversation_id;
    Ok(Json(vec![]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_conversation_request() {
        let json = r#"{"participant_ids": ["user-1", "user-2"]}"#;
        let req: CreateConversationRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.participant_ids.len(), 2);
    }

    #[test]
    fn test_send_message_request() {
        let json = r#"{"conversation_id": "conv-1", "body": "Hello!"}"#;
        let req: SendMessageRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.body, "Hello!");
    }
}
