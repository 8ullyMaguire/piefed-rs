//! Chat WebSocket tests — the broadcast hub's lock discipline.
//!
//! **The defect this file was written for.** `backend/src/chat.rs` took the
//! hub's *write* lock to subscribe and then **shadowed** the guard instead of
//! dropping it:
//!
//! ```text
//! let mut tx = chat_state.write().await;   // the guard
//! let tx = tx.entry(...)...;                // SHADOWS it — Rust does not drop
//! let mut rx = tx.subscribe();              //   the original on shadowing
//! drop(tx);                                 // drops a &mut Sender: a no-op
//! ```
//!
//! Rust keeps a shadowed binding alive until the end of its scope, so the
//! write guard survived the whole message loop — and inside that loop the
//! handler takes a **read** lock on the same `RwLock` to broadcast. Tokio's
//! `RwLock` is not reentrant and is write-preferring, so the read cannot
//! proceed while the task still holds the write guard: **the connection
//! deadlocks the moment the reader sends its first message**.
//!
//! The symptom is not a wrong value; it is a hung task holding the hub's
//! write lock, which stalls *every other* chat connection on the process.
//!
//! The test drives the real WebSocket endpoint: it joins, sends a message,
//! and requires that the broadcast comes back. Against the unfixed backend
//! the read never arrives and the test fails on the timeout — which is the
//! point: the failure is a hang, and a hang is what a timeout can catch.
//!
//! Requires a running server at PIEFED_TEST_URL (no default) (PORT env supported).

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_tungstenite::tungstenite::Message as WsMessage;

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on \
         purpose: the binary defaults to port 8006, which an unrelated service \
         holds on the build host, so a defaulted run silently tests the wrong \
         server and reports API failures that are not bugs.",
    )
}

fn ws_url(path: &str, token: &str) -> String {
    let http = base_url();
    let host = http
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/');
    let scheme = if http.starts_with("https://") {
        "wss"
    } else {
        "ws"
    };
    format!("{scheme}://{host}{path}?token={token}")
}

fn unique(suffix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    format!(
        "{}_{}_{:x}_{}",
        suffix,
        std::process::id(),
        ts as u64,
        N.fetch_add(1, Ordering::Relaxed)
    )
}

async fn register_user(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let email = format!("{username}@test.com");
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": &email,
            "password": "pass123456"
        }))
        .send()
        .await
        .expect("register failed");
    assert!(
        resp.status().is_success(),
        "register failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("register non-JSON");
    let token = body["token"]
        .as_str()
        .expect("no token in register response")
        .to_string();
    (username, token)
}

/// A conversation between two users, so the join's membership check passes.
async fn create_conversation(
    client: &reqwest::Client,
    token: &str,
    recipient: &str,
) -> i64 {
    let resp = client
        .post(&format!("{}/api/chat/conversations", base_url()))
        .bearer_auth(token)
        .json(&json!({
            "recipient_username": recipient,
            "body": "hello"
        }))
        .send()
        .await
        .expect("create conversation failed");
    assert!(
        resp.status().is_success(),
        "create conversation failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("conversation non-JSON");
    body["id"]
        .as_i64()
        .expect("conversation has no id")
}

/// Read the next text frame, or `None` if none arrives within `timeout`.
///
/// **The timeout is the assertion.** The defect under test is a hang, so a
/// test that waited forever would hang forever — and a hung test is a
/// diagnosis, not a verdict.
async fn next_text<S>(socket: &mut S, timeout: Duration) -> Option<String>
where
    S: StreamExt<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    // A loop, not a recursion: an async fn that calls itself needs boxing, and
    // the loop is the clearer shape anyway — one deadline for the whole wait,
    // so a stream of ping frames cannot extend it indefinitely.
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match tokio::time::timeout(remaining, socket.next()).await {
            Ok(Some(Ok(WsMessage::Text(text)))) => return Some(text.to_string()),
            Ok(Some(Ok(WsMessage::Close(_)))) => return None,
            // A non-text frame (a ping, a pong) is not the answer; keep reading.
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(e))) => panic!("websocket error: {e}"),
            Ok(None) => return None,
            Err(_) => return None,
        }
    }
}

/// The regression test: a client that sends a message gets the broadcast back.
///
/// Before the fix this times out, because the handler deadlocks on its own
/// `chat_state.read()` while still holding the write guard.
#[tokio::test]
async fn a_message_sent_over_the_socket_is_broadcast_back_to_the_sender() {
    let client = reqwest::Client::new();
    let (_sender_name, sender_token) = register_user(&client, "chatsend").await;
    let (recipient_name, _recipient_token) = register_user(&client, "chatrecv").await;

    let conversation_id = create_conversation(&client, &sender_token, &recipient_name).await;

    let (mut socket, _) = tokio_tungstenite::connect_async(ws_url("/api/chat/ws", &sender_token))
        .await
        .expect("websocket connect failed");

    // Join the conversation.
    socket
        .send(WsMessage::Text(
            json!({"type": "join", "conversation_id": conversation_id})
                .to_string()
                .into(),
        ))
        .await
        .expect("send join failed");

    let joined = next_text(&mut socket, Duration::from_secs(10))
        .await
        .expect("no 'joined' frame — the server did not acknowledge the join");
    let joined: Value = serde_json::from_str(&joined).expect("joined frame is not JSON");
    assert_eq!(
        joined["type"], "joined",
        "the first frame after a join is not the acknowledgement: {joined}"
    );

    // Now send a message. The server persists it, broadcasts it, and the
    // broadcast comes back to this same socket — which is exactly the path
    // that deadlocks when the write guard is still held.
    socket
        .send(WsMessage::Text(
            json!({"type": "message", "body": "hello from the test"})
                .to_string()
                .into(),
        ))
        .await
        .expect("send message failed");

    let echoed = next_text(&mut socket, Duration::from_secs(10)).await;
    let echoed = echoed.expect(
        "the message was sent but no broadcast came back within 10s — the handler \
         is stuck holding the chat hub's write lock while it waits for a read lock \
         on the same lock (see the note on chat.rs's join path)",
    );
    let echoed: Value = serde_json::from_str(&echoed).expect("broadcast frame is not JSON");
    assert_eq!(
        echoed["type"], "message",
        "the frame after a message is not the broadcast: {echoed}"
    );
    assert_eq!(
        echoed["conversation_id"].as_i64(),
        Some(conversation_id),
        "the broadcast names a different conversation: {echoed}"
    );
    assert_eq!(
        echoed["message"]["body"], "hello from the test",
        "the broadcast carries a different body: {echoed}"
    );
}

/// The positive control for the test above: the join is acknowledged, so the
/// endpoint, the auth and the membership check all work. Without this, a
/// failure in the first test could be any of them.
#[tokio::test]
async fn a_join_is_acknowledged() {
    let client = reqwest::Client::new();
    let (_name, token) = register_user(&client, "chatjoin").await;
    let (recipient, _) = register_user(&client, "chatjoin2").await;
    let conversation_id = create_conversation(&client, &token, &recipient).await;

    let (mut socket, _) = tokio_tungstenite::connect_async(ws_url("/api/chat/ws", &token))
        .await
        .expect("websocket connect failed");

    socket
        .send(WsMessage::Text(
            json!({"type": "join", "conversation_id": conversation_id})
                .to_string()
                .into(),
        ))
        .await
        .expect("send join failed");

    let frame = next_text(&mut socket, Duration::from_secs(10))
        .await
        .expect("no frame after the join");
    let frame: Value = serde_json::from_str(&frame).expect("frame is not JSON");
    assert_eq!(frame["type"], "joined", "unexpected frame: {frame}");
    assert_eq!(
        frame["conversation_id"].as_i64(),
        Some(conversation_id),
        "the acknowledgement names a different conversation: {frame}"
    );
}

/// The second lock the fix has to get right: **the second connection must not
/// be blocked by the first one's subscription.** This is the blast radius of
/// the original defect — one client that sends a message stalled every other
/// chat connection on the process, because the stalled task held the hub's
/// write lock.
#[tokio::test]
async fn a_second_client_can_join_while_another_is_connected() {
    let client = reqwest::Client::new();
    let (_name, token_a) = register_user(&client, "chattwo").await;
    let (recipient, token_b) = register_user(&client, "chattwo2").await;
    let conversation_id = create_conversation(&client, &token_a, &recipient).await;

    let (mut socket_a, _) = tokio_tungstenite::connect_async(ws_url("/api/chat/ws", &token_a))
        .await
        .expect("socket A connect failed");
    socket_a
        .send(WsMessage::Text(
            json!({"type": "join", "conversation_id": conversation_id})
                .to_string()
                .into(),
        ))
        .await
        .expect("send join failed");
    let joined = next_text(&mut socket_a, Duration::from_secs(10))
        .await
        .expect("client A was not acknowledged");
    assert!(joined.contains("joined"), "unexpected frame: {joined}");

    // A second client, on a different conversation, must not be blocked.
    let (recipient2, token_c) = register_user(&client, "chattwo3").await;
    let other_conversation = create_conversation(&client, &token_b, &recipient2).await;

    let (mut socket_c, _) = tokio_tungstenite::connect_async(ws_url("/api/chat/ws", &token_c))
        .await
        .expect("socket C connect failed");
    socket_c
        .send(WsMessage::Text(
            json!({"type": "join", "conversation_id": other_conversation})
                .to_string()
                .into(),
        ))
        .await
        .expect("send join failed");
    let joined_c = next_text(&mut socket_c, Duration::from_secs(10))
        .await
        .expect("client C was never acknowledged — it was blocked by client A");
    assert!(joined_c.contains("joined"), "unexpected frame: {joined_c}");
}
