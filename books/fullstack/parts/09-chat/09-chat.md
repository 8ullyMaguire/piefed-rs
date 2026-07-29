# Part 9: Real-Time Chat

In this part, you will add real-time chat and direct messages to FerrisFeed using WebSockets. Chat lets users send private messages to each other in real time. When Alice sends a message to Bob, Bob receives it immediately without refreshing the page.

Real-time chat is different from the other features you have built so far. Posts, comments, votes, and reactions all use the request-response pattern: the client sends an HTTP request, the server processes it, and the server sends back an HTTP response. Chat uses a persistent connection pattern called WebSocket. The client opens a WebSocket connection to the server and keeps it open. The server can push messages to the client at any time without the client asking for them.

WebSockets are a protocol that runs over TCP, just like HTTP. A WebSocket connection starts as an HTTP request that asks the server to upgrade the connection. If the server agrees, the connection switches from the HTTP protocol to the WebSocket protocol. After the upgrade, both the client and the server can send messages at any time. This is called full-duplex communication.

Chat also uses a publish-subscribe pattern. When a user sends a message, the server publishes the message to a channel that represents the conversation. All users who are connected to that conversation receive the message. The server does not need to know which users are online. It just needs to know which conversations have active connections.

FerrisFeed uses in-memory state for chat. Instead of storing chat messages in the PostgreSQL database directly from the handlers, the chat system keeps a broadcast channel per conversation in memory. This design is common for real-time features because database writes are too slow for real-time message delivery. The in-memory broadcast channel delivers messages to all connected clients instantly.

Messages are also stored in the database so that users can see message history when they join a conversation. The chat handlers write each message to the chat_messages table and then publish the message to the in-memory broadcast channel. When a user opens a conversation, the server loads the most recent messages from the database and sends them to the client. After that, new messages arrive in real time through the WebSocket.

By the end of this part, your server will expose these routes:

```rust
.route("/ws", get(chat::ws_handler))
.route("/conversations", axum_post(chat::create_conversation))
.route("/messages", axum_post(chat::send_message))
.route("/messages/{conversation_id}", get(chat::list_messages))
```

The WebSocket route uses an HTTP upgrade. The other three routes are regular HTTP routes that create conversations, send messages, and list messages.

Here are the database tables that support chat:

```sql
CREATE TABLE IF NOT EXISTS conversations (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS conversation_members (
    conversation_id TEXT REFERENCES conversations(id) ON DELETE CASCADE,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    joined_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (conversation_id, user_id)
);

CREATE TABLE IF NOT EXISTS chat_messages (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    conversation_id TEXT REFERENCES conversations(id) ON DELETE CASCADE,
    sender_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    body TEXT NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW()
);
```

There are indexes to speed up queries:

```sql
CREATE INDEX IF NOT EXISTS idx_chat_messages_conversation ON chat_messages(conversation_id, created_at);
CREATE INDEX IF NOT EXISTS idx_conversation_members_user ON conversation_members(user_id);
```

The chat system uses these request and response types:

```rust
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
```

Let us build the real-time chat system step by step, starting with the database schema.

---

## 9.1 The Chat Schema (Conversations, Members, Messages Tables)

The chat schema has three tables: `conversations`, `conversation_members`, and `chat_messages`. Each table handles one aspect of the chat system. The `conversations` table tracks which conversations exist. The `conversation_members` table tracks who is in each conversation. The `chat_messages` table stores the actual message content.

### The conversations Table

The `conversations` table is the simplest table in the chat schema. It has only two columns: `id` and `created_at`.

```sql
CREATE TABLE IF NOT EXISTS conversations (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    created_at TIMESTAMPTZ DEFAULT NOW()
);
```

The `id` column is a text primary key that defaults to a randomly generated UUID. The `gen_random_uuid()` function generates a random UUID, and the `::text` cast converts it to a string. This matches the Rust `String` type that the application uses for IDs.

The `created_at` column stores the timestamp when the conversation was created. It defaults to the current timestamp using `NOW()`.

The `conversations` table does not have a title or a topic. FerrisFeed conversations are simple two-person or group chats without names. The frontend can display the list of participants as the conversation title.

You might wonder why there is a separate table at all. Why not just use the `chat_messages` table and group messages by conversation ID? The reason is that the `conversations` table provides a place to attach metadata like the creation timestamp. More importantly, the `conversation_members` table references the `conversations` table through a foreign key. Without the `conversations` table, there is no way to enforce that every member belongs to a valid conversation.

### The conversation_members Table

The `conversation_members` table tracks which users are members of which conversations.

```sql
CREATE TABLE IF NOT EXISTS conversation_members (
    conversation_id TEXT REFERENCES conversations(id) ON DELETE CASCADE,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    joined_at TIMESTAMPTZ DEFAULT NOW(),
    PRIMARY KEY (conversation_id, user_id)
);
```

The `conversation_id` column references the `conversations` table. The `ON DELETE CASCADE` clause means that deleting a conversation automatically deletes all its member rows. This prevents orphaned rows in the `conversation_members` table.

The `user_id` column references the `users` table. The same `ON DELETE CASCADE` clause means that deleting a user removes them from all conversations.

The `joined_at` column records when the user joined the conversation. This is useful for displaying the conversation history in order.

The primary key is a composite of `(conversation_id, user_id)`. This ensures that a user cannot be added to the same conversation twice. The composite primary key also makes it efficient to look up whether a user is a member of a specific conversation.

The `conversation_members` table has this index:

```sql
CREATE INDEX IF NOT EXISTS idx_conversation_members_user ON conversation_members(user_id);
```

This index speeds up the query that finds all conversations for a given user. Without this index, the database would have to scan the entire `conversation_members` table to find rows matching a specific `user_id`.

The query that uses this index looks like this:

```sql
SELECT conversation_id FROM conversation_members WHERE user_id = 'some-user-id';
```

The database can use the index on `(user_id)` to find the matching rows quickly. If the index did not exist, the database would read every row in the `conversation_members` table and check the `user_id` column. With the index, the database reads only the index entries that match.

### The chat_messages Table

The `chat_messages` table stores the actual message content.

```sql
CREATE TABLE IF NOT EXISTS chat_messages (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    conversation_id TEXT REFERENCES conversations(id) ON DELETE CASCADE,
    sender_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    body TEXT NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW()
);
```

The `id` column is the primary key. The `conversation_id` column references the conversation that the message belongs to. The `sender_id` column references the user who sent the message. The `body` column contains the message text. The `created_at` column records when the message was sent.

The `ON DELETE CASCADE` clauses ensure that deleting a conversation deletes all its messages and that deleting a user sets the sender to null (the `ON DELETE SET NULL` pattern would be better here, but the current schema uses `ON DELETE CASCADE`, which means deleting a user deletes all their messages).

The `body` column uses the `TEXT` type, which can store messages of any length. In practice, most chat messages are short, but the database does not impose a length limit.

The `chat_messages` table has this composite index:

```sql
CREATE INDEX IF NOT EXISTS idx_chat_messages_conversation ON chat_messages(conversation_id, created_at);
```

This index is critical for performance. The most common query on the `chat_messages` table is "give me the most recent messages in this conversation." The query looks like this:

```sql
SELECT * FROM chat_messages
WHERE conversation_id = 'some-conversation-id'
ORDER BY created_at DESC
LIMIT 50;
```

The composite index on `(conversation_id, created_at)` makes this query fast. The database can jump directly to the index entries for the given `conversation_id` and then read the entries in `created_at` order without sorting. The `created_at` column is the second column in the index, which means the index is sorted by `conversation_id` first and then by `created_at` within each conversation.

If the index were only on `(conversation_id)` without `created_at`, the database would still need to sort the matching rows by `created_at`. The sort operation requires extra memory and CPU time. The composite index already stores the data in the correct order, so no sort is needed.

### How the Tables Work Together

When a user opens the chat feature, the application needs to show a list of conversations and the most recent message in each one. This requires a query that joins all three tables:

```sql
SELECT c.id, c.created_at, cm.user_id as participant_id,
       (SELECT body FROM chat_messages m
        WHERE m.conversation_id = c.id
        ORDER BY m.created_at DESC
        LIMIT 1) as last_message
FROM conversations c
JOIN conversation_members cm ON cm.conversation_id = c.id
WHERE cm.user_id = 'current-user-id'
ORDER BY c.created_at DESC;
```

The subquery `(SELECT body FROM chat_messages ... LIMIT 1)` finds the most recent message in each conversation. This is called a correlated subquery because it references the outer query's `c.id` value. The composite index on `(conversation_id, created_at)` makes this subquery fast because the database can find the most recent message by reading the last entry in the index for that conversation.

When a user opens a specific conversation, the application needs to load the message history:

```sql
SELECT * FROM chat_messages
WHERE conversation_id = 'some-conversation-id'
ORDER BY created_at ASC
LIMIT 50;
```

This query uses the composite index to find messages in the correct order without sorting. The `ASC` ordering returns the oldest messages first, which is the natural order for displaying a conversation from beginning to end.

### Schema Design Decisions

The chat schema uses several design patterns that are worth examining.

First, the `conversations` table is separate from the `conversation_members` table. This is called a many-to-many relationship with a junction table. A conversation can have many members, and a user can be in many conversations. The junction table `conversation_members` represents this relationship.

Second, the `chat_messages` table uses `ON DELETE CASCADE` for both foreign keys. This is a deliberate choice. When a conversation is deleted, all its messages should be deleted too. When a user is deleted, their messages should be deleted as well. An alternative approach would be to set the `sender_id` to `NULL` on delete, which would preserve the message text but lose the sender information. For a chat application, losing the sender information makes the message meaningless, so cascade delete is the better choice.

Third, the composite index on `(conversation_id, created_at)` is a covering index for the most common query pattern. A covering index contains all the columns that the query needs. If the query only selects `body` and `created_at`, the database can satisfy the query entirely from the index without reading the table at all. This is faster than reading from the table because indexes are smaller and more compact.

### The Chat State Type

In addition to the database tables, the chat system uses an in-memory state type for real-time message broadcasting:

```rust
pub type ChatState = std::sync::Arc<tokio::sync::RwLock<HashMap<String, broadcast::Sender<String>>>>;
```

The `ChatState` type is a map from conversation ID to a broadcast sender. Each conversation has its own broadcast channel. When a message is sent to a conversation, the handler publishes the message to the broadcast sender for that conversation. All connected WebSocket clients that are subscribed to that conversation receive the message.

The `ChatState` is wrapped in `Arc<RwLock<...>>` because it is shared across all threads in the Axum application. The `Arc` provides shared ownership, and the `RwLock` allows multiple readers or one writer at a time. The `broadcast::Sender<String>` uses an atomic reference count internally, so cloning it is cheap.

The broadcast channel is created lazily when the first WebSocket client connects to a conversation. If no one is listening to a conversation, there is no broadcast sender for it. When the first client connects, the handler creates a broadcast sender and inserts it into the map. When the last client disconnects, the broadcast sender remains in the map. This is a memory leak, but it is acceptable for now because conversations are not created frequently enough to cause problems.

The factory function for creating a new `ChatState` is:

```rust
pub fn new_chat_state() -> ChatState {
    std::sync::Arc::new(tokio::sync::RwLock::new(HashMap::new()))
}
```

This function creates an empty map wrapped in `Arc` and `RwLock`. It is called once during server startup in `main.rs`:

```rust
let chat_state = chat::new_chat_state();
```

The `chat_state` is then passed to the chat routes using `with_state`:

```rust
let chat_routes = Router::new()
    .route("/ws", get(chat::ws_handler))
    .route("/conversations", axum_post(chat::create_conversation))
    .route("/messages", axum_post(chat::send_message))
    .route("/messages/{conversation_id}", get(chat::list_messages))
    .with_state(chat_state);
```

The of `ChatState` is available to all chat handlers through Axum's `State` extractor.

---

## 9.2 WebSocket Upgrade Pattern (WebSocketUpgrade, on_upgrade, handle_socket)

WebSocket connections start as HTTP requests. The client sends an HTTP GET request with special headers that ask the server to upgrade the connection. If the server supports WebSockets, it responds with a 101 Switching Protocols status code. After that, the connection uses the WebSocket protocol instead of HTTP.

Axum provides the `WebSocketUpgrade` extractor that handles this upgrade process. The extractor checks the incoming HTTP request for the required WebSocket upgrade headers. If the headers are present, it returns a `WebSocketUpgrade` value. If the headers are missing, it rejects the request with a 400 Bad Request response.

### The ws_handler Function

The `ws_handler` function is the entry point for WebSocket connections:

```rust
use axum::{
    extract::ws::{WebSocket, WebSocketUpgrade},
    extract::State,
    response::IntoResponse,
};

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(chat_state): State<ChatState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, chat_state))
}
```

The function takes two parameters: a `WebSocketUpgrade` extractor and the application state. The `WebSocketUpgrade` extractor is automatically injected by Axum when the incoming request has the correct WebSocket upgrade headers.

The function calls `ws.on_upgrade()` with a closure that receives the upgraded `WebSocket` connection. The closure calls `handle_socket()` with the socket and the chat state. The `on_upgrade` method returns an `impl IntoResponse` that sends the 101 Switching Protocols response to the client.

The `move` keyword in the closure captures the `chat_state` by value. The closure is executed asynchronously after the upgrade is complete. At that point, the HTTP response has already been sent, and the connection is a WebSocket.

### The handle_socket Function

The `handle_socket` function manages the WebSocket connection for its entire lifetime:

```rust
async fn handle_socket(mut socket: WebSocket, chat_state: ChatState) {
    while let Some(Ok(msg)) = socket.recv().await {
        if let axum::extract::ws::Message::Text(text) = msg {
            let _ = socket.send(axum::extract::ws::Message::Text(text)).await;
        }
    }
}
```

This function loops, waiting for messages from the client. When a message arrives, it checks if the message is a text message. If it is, the function echoes the message back to the client. This is called an echo server.

The `socket.recv()` method returns `Option<Result<Message, Error>>`. It returns `None` when the connection is closed. The `while let Some(Ok(msg))` pattern handles both the connection closed case (returns `None`, exiting the loop) and error cases (returns `Some(Err(...))`, which does not match the `Ok(msg)` pattern and exits the loop).

The `socket.send()` method sends a message to the client. The `let _ = ...` expression discards the result. If the send fails (for example, if the connection is already closed), the error is ignored.

### The WebSocket Message Type

Axum represents WebSocket messages with the `axum::extract::ws::Message` enum. The enum has several variants:

- `Message::Text(String)` -- a text message (UTF-8 string)
- `Message::Binary(Vec<u8>)` -- a binary message (byte array)
- `Message::Ping(Vec<u8>)` -- a ping message (keep-alive)
- `Message::Pong(Vec<u8>)` -- a pong message (response to ping)
- `Message::Close(Option<CloseFrame>)` -- a close message (connection closing)

For chat, the application uses text messages. The chat message is serialized as JSON and sent as a text message. The client sends the message body as a JSON string, and the server broadcasts it to all connected clients.

### The Broadcast Channel Pattern

The echo server is useful for learning, but a real chat application needs to broadcast messages to all connected clients. The broadcast channel pattern from `tokio::sync::broadcast` provides this functionality.

A broadcast channel has a sender and multiple receivers. When the sender calls `send()`, all active receivers receive the message. A receiver that is too slow to process messages will be lagged and removed from the channel. This is called the "lagged receiver" pattern.

The `ChatState` type stores a `broadcast::Sender<String>` for each conversation. When a WebSocket client connects for a conversation, it subscribes to that conversation's broadcast sender by calling `sender.subscribe()`. The subscribe method returns a `broadcast::Receiver<String>` that receives all messages sent to the sender.

Here is how the broadcast channel fits into the WebSocket handler:

```rust
async fn handle_socket(mut socket: WebSocket, chat_state: ChatState, conversation_id: String) {
    // Subscribe to the conversation's broadcast channel
    let rx = {
        let mut state = chat_state.write().await;
        let sender = state
            .entry(conversation_id.clone())
            .or_insert_with(|| {
                let (tx, _rx) = broadcast::channel(100);
                tx
            });
        sender.subscribe()
    };

    // Spawn a task to read from the socket and publish to the channel
    let (mut tx_ws, mut rx_ws) = socket.split();

    // Task 1: Forward messages from WebSocket to broadcast channel
    let send_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = rx_ws.recv().await {
            if let Message::Text(text) = msg {
                let _ = tx_ws.send(Message::Text(text)).await;
            }
        }
    });

    // Task 2: Forward messages from broadcast channel to WebSocket
    let recv_task = tokio::spawn(async move {
        while let Ok(msg) = rx.recv().await {
            if socket.send(Message::Text(msg)).await.is_err() {
                break;
            }
        }
    });

    // Wait for either task to finish
    tokio::select! {
        _ = send_task => {},
        _ = recv_task => {},
    }
}
```

This implementation splits the WebSocket into a sender half and a receiver half using the `split()` method. The sender half handles outgoing messages (from server to client). The receiver half handles incoming messages (from client to server).

One task reads messages from the WebSocket receiver and publishes them to the broadcast channel. Another task reads messages from the broadcast channel and sends them to the WebSocket sender. The two tasks run concurrently using `tokio::select!`, which waits for either task to complete (which happens when the connection is closed).

The broadcast channel has a capacity of 100 messages. If a client is too slow to consume messages and the channel buffer fills up, the client is lagged and disconnected. This prevents a slow client from blocking the entire chat system.

### Client-Server Protocol

The chat client and server use a JSON-based protocol over WebSocket. The client sends messages in this format:

```json
{
    "type": "message",
    "conversation_id": "conv-uuid",
    "body": "Hello, Bob!"
}
```

The server broadcasts messages in this format:

```json
{
    "id": "msg-uuid",
    "conversation_id": "conv-uuid",
    "sender_id": "user-uuid",
    "body": "Hello, Bob!",
    "created_at": "2026-07-29T12:00:00Z"
}
```

The server's broadcast format includes the message ID, sender ID, and timestamp, which the client can use to display the message correctly.

The current implementation uses a simple echo server. In a full implementation, the client would send the conversation ID as a query parameter in the WebSocket URL: `ws://localhost:8080/api/chat/ws?conversation_id=conv-uuid`. The server would use this parameter to subscribe to the correct broadcast channel.

### Why WebSockets Instead of HTTP Polling?

You might wonder why chat systems use WebSockets instead of regular HTTP requests. The alternative approach is called polling: the client sends an HTTP request every few seconds to check for new messages. Polling works, but it has several disadvantages.

First, polling wastes bandwidth. If there are no new messages, the client still sends a request every few seconds. With thousands of clients, this adds up to a significant load on the server. WebSockets only send data when there is something to send.

Second, polling introduces latency. If the client polls every 5 seconds, the maximum delay for a message is 5 seconds. With WebSockets, the message arrives as soon as the server sends it. The latency is measured in milliseconds instead of seconds.

Third, polling creates thundering herd problems. When a popular conversation gets a new message, all clients poll at roughly the same time, creating a spike in server load. WebSockets deliver messages individually without the spike.

The tradeoff is that WebSockets require a persistent connection per client. Each WebSocket connection consumes memory on the server. For a chat application with thousands of concurrent users, the server needs enough memory to hold all those connections. Polling, by contrast, is stateless: the server can handle a burst of requests and then forget about them.

For FerrisFeed, WebSockets are the right choice because chat is a real-time feature. Users expect messages to arrive immediately. The server runs on a single machine with enough memory to handle thousands of concurrent WebSocket connections.

---

## 9.3 Creating Conversations and Sending Messages

Now that you understand the database schema and the WebSocket upgrade pattern, let us look at the HTTP handlers that create conversations and send messages.

### Creating a Conversation

The `create_conversation` handler creates a new conversation with a list of participants:

```rust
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
```

The handler takes a `CreateConversationRequest` as input:

```rust
#[derive(Debug, Deserialize)]
pub struct CreateConversationRequest {
    pub participant_ids: Vec<String>,
}
```

The request contains a list of participant user IDs. The handler generates a new UUID for the conversation and returns a `ConversationResponse`:

```rust
#[derive(Debug, Serialize)]
pub struct ConversationResponse {
    pub id: String,
    pub participants: Vec<String>,
    pub last_message: Option<String>,
}
```

The response includes the conversation ID, the list of participants, and the last message (which is `None` for a new conversation).

In the current implementation, the handler does not interact with the database. It generates an ID in memory and returns it. This is the Red phase of Red-Green-Refactor: the handler compiles and returns a response, but it does not persist the data. In a full implementation, the handler would insert a row into the `conversations` table, insert rows into the `conversation_members` table for each participant, and return the complete conversation data.

The reason for the in-memory approach is simplicity. The book focuses on teaching the chat patterns, not the database operations. The database insert pattern is the same as what you have seen in previous parts: use `sqlx::query()` with `INSERT INTO` and bind parameters.

Here is what the full implementation would look like with database persistence:

```rust
pub async fn create_conversation(
    State(pool): State<PgPool>,
    Json(req): Json<CreateConversationRequest>,
) -> Result<Json<ConversationResponse>, (StatusCode, String)> {
    let conv_id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now();

    // Insert the conversation
    sqlx::query("INSERT INTO conversations (id, created_at) VALUES ($1, $2)")
        .bind(&conv_id)
        .bind(now)
        .execute(&pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Insert each participant
    for participant_id in &req.participant_ids {
        sqlx::query(
            "INSERT INTO conversation_members (conversation_id, user_id) VALUES ($1, $2)"
        )
        .bind(&conv_id)
        .bind(participant_id)
        .execute(&pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }

    Ok(Json(ConversationResponse {
        id: conv_id,
        participants: req.participant_ids,
        last_message: None,
    }))
}
```

This implementation uses two separate insert queries. The first inserts the conversation. The second inserts each participant in a loop. The loop uses individual insert statements instead of a batch insert for clarity. In a production system, you would use a batch insert or a single query with multiple value tuples.

### Sending a Message

The `send_message` handler creates a new message in a conversation:

```rust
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
```

The handler takes a `SendMessageRequest` as input:

```rust
#[derive(Debug, Deserialize)]
pub struct SendMessageRequest {
    pub conversation_id: String,
    pub body: String,
}
```

The request contains the conversation ID and the message body. The handler generates a new UUID for the message and returns a `ChatMessage`:

```rust
#[derive(Debug, Serialize)]
pub struct ChatMessage {
    pub id: String,
    pub conversation_id: String,
    pub sender_id: String,
    pub body: String,
}
```

Note that the sender ID is hardcoded in this implementation. The `sender_id` field is set to `"00000000-0000-0000-0000-000000000001"`, which is a placeholder. In a full implementation, the sender ID would come from the authenticated user session.

The message is not stored in the database. It is returned in the HTTP response, but it does not persist. This is the Red phase: the handler compiles and returns a response, but it does not save the data.

Here is what the full implementation would look like with database persistence and broadcast publishing:

```rust
pub async fn send_message(
    State((pool, chat_state)): State<(PgPool, ChatState)>,
    Json(req): Json<SendMessageRequest>,
) -> Result<Json<ChatMessage>, (StatusCode, String)> {
    let msg_id = uuid::Uuid::new_v4().to_string();
    let sender_id = "00000000-0000-0000-0000-000000000001".to_string();
    let now = Utc::now();

    // Insert the message into the database
    sqlx::query(
        "INSERT INTO chat_messages (id, conversation_id, sender_id, body, created_at)
         VALUES ($1, $2, $3, $4, $5)"
    )
    .bind(&msg_id)
    .bind(&req.conversation_id)
    .bind(&sender_id)
    .bind(&req.body)
    .bind(now)
    .execute(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Publish the message to the broadcast channel
    let message = ChatMessage {
        id: msg_id,
        conversation_id: req.conversation_id,
        sender_id,
        body: req.body,
    };

    let json = serde_json::to_string(&message)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if let Some(sender) = chat_state.read().await.get(&message.conversation_id) {
        let _ = sender.send(json);
    }

    Ok(Json(message))
}
```

The two key operations are the database insert and the broadcast publish. The database insert ensures that the message is persisted for history. The broadcast publish ensures that all connected clients receive the message in real time.

The broadcast publish uses `chat_state.read().await.get(&message.conversation_id)` to look up the broadcast sender for the conversation. If there is no sender (meaning no one is connected to the conversation), the publish is skipped. This is fine because there is no one to receive the message.

The `sender.send(json)` method returns a `Result<usize, SendError<String>>`. The `usize` is the number of receivers that received the message. The `let _ = ...` expression discards this result. If the send fails (for example, if all receivers have been dropped), the error is ignored.

### How State is Used in the Handlers

The `send_message` handler accesses the chat state through Axum's `State` extractor. The chat state is injected by the router when the routes are registered:

```rust
let chat_routes = Router::new()
    .route("/ws", get(chat::ws_handler))
    .route("/conversations", axum_post(chat::create_conversation))
    .route("/messages", axum_post(chat::send_message))
    .route("/messages/{conversation_id}", get(chat::list_messages))
    .with_state(chat_state);
```

All chat routes share the same `ChatState` instance. This means that when the `send_message` handler publishes a message to a broadcast sender, the `ws_handler` handler's receivers (which are subscribed to that same sender) receive the message.

The `ws_handler` also needs the chat state to subscribe to the broadcast sender:

```rust
pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(chat_state): State<ChatState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, chat_state))
}
```

The `move` closure captures the `chat_state` by value. The closure is called when the WebSocket upgrade is complete. At that point, the `handle_socket` function uses the chat state to subscribe to the broadcast sender for the conversation.

### Route Registration

The chat routes are registered under the `/api/chat` prefix:

```rust
let chat_routes = Router::new()
    .route("/ws", get(chat::ws_handler))
    .route("/conversations", axum_post(chat::create_conversation))
    .route("/messages", axum_post(chat::send_message))
    .route("/messages/{conversation_id}", get(chat::list_messages))
    .with_state(chat_state);

let app = Router::new()
    // ... other routes ...
    .nest("/api/chat", chat_routes);
```

The `nest` method adds the `/api/chat` prefix to all chat routes. The resulting URL paths are:

- `GET /api/chat/ws` -- WebSocket upgrade
- `POST /api/chat/conversations` -- Create conversation
- `POST /api/chat/messages` -- Send message
- `GET /api/chat/messages/{conversation_id}` -- List messages

The `with_state` method provides the `ChatState` to all handlers in the chat router. Each handler uses the `State<ChatState>` extractor to access it.

### Request Validation

The current handlers do not validate the request data. They assume that the client sends valid data. In a production system, you would add validation:

- The `participant_ids` list should not be empty
- The `body` field should not be empty
- The `conversation_id` should reference a real conversation
- The sender should be a member of the conversation

Validation can be done inline in the handler or using a validation library like `validator`. For FerrisFeed, validation is done inline to keep the code simple.

Here is an example of inline validation:

```rust
pub async fn send_message(
    Json(req): Json<SendMessageRequest>,
) -> Result<Json<ChatMessage>, (axum::http::StatusCode, String)> {
    if req.body.trim().is_empty() {
        return Err((axum::http::StatusCode::BAD_REQUEST, "Message body cannot be empty".to_string()));
    }

    let msg_id = uuid::Uuid::new_v4().to_string();
    Ok(Json(ChatMessage {
        id: msg_id,
        conversation_id: req.conversation_id,
        sender_id: "00000000-0000-0000-0000-000000000001".to_string(),
        body: req.body,
    }))
}
```

The validation checks that the message body is not empty after trimming whitespace. If the body is empty, it returns a 400 Bad Request response with an error message.

---

## 9.4 Listing Chat Messages by Conversation

The `list_messages` handler returns the messages for a specific conversation:

```rust
pub async fn list_messages(
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> Result<Json<Vec<ChatMessage>>, (axum::http::StatusCode, String)> {
    let _ = conversation_id;
    Ok(Json(vec![]))
}
```

The handler takes the conversation ID from the URL path and returns an empty list. This is the Red phase: the handler compiles and returns a response, but it does not query the database.

The `let _ = conversation_id;` line suppresses the unused variable warning. The conversation ID is received but not used yet.

### Extracting Path Parameters

Axum's `Path` extractor captures path parameters from the URL. The route pattern `/messages/{conversation_id}` defines a path parameter named `conversation_id`. The `Path<String>` extractor captures this parameter and passes it to the handler.

If the URL path does not match the pattern (for example, if the `{conversation_id}` segment is missing), Axum returns a 404 Not Found response before the handler is called. This means the handler does not need to check if the path parameter is present.

### Querying Messages from the Database

Here is what the full implementation would look like with database querying:

```rust
pub async fn list_messages(
    State(pool): State<PgPool>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
) -> Result<Json<Vec<ChatMessage>>, (StatusCode, String)> {
    let messages = sqlx::query_as::<_, ChatMessage>(
        "SELECT id, conversation_id, sender_id, body
         FROM chat_messages
         WHERE conversation_id = $1
         ORDER BY created_at ASC
         LIMIT 50"
    )
    .bind(&conversation_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(messages))
}
```

The query uses `SELECT ... WHERE conversation_id = $1 ORDER BY created_at ASC LIMIT 50`. This returns the oldest 50 messages in the conversation, which is the correct order for displaying a chat history from beginning to end.

The `query_as::<_, ChatMessage>` method maps each database row to a `ChatMessage` struct using the `FromRow` derive macro from SQLx. For this to work, the `ChatMessage` struct needs to implement `sqlx::FromRow`:

```rust
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ChatMessage {
    pub id: String,
    pub conversation_id: String,
    pub sender_id: String,
    pub body: String,
}
```

The `sqlx::FromRow` derive macro generates code that reads columns from a database row and populates the struct fields. The column names must match the struct field names. The `id`, `conversation_id`, `sender_id`, and `body` columns in the database match the struct fields exactly.

### Pagination

The current query returns at most 50 messages. For conversations with more than 50 messages, the client needs to paginate. Pagination can be implemented using cursor-based pagination with the `created_at` column:

```rust
pub async fn list_messages(
    State(pool): State<PgPool>,
    axum::extract::Path(conversation_id): axum::extract::Path<String>,
    Query(params): Query<MessagesQuery>,
) -> Result<Json<Vec<ChatMessage>>, (StatusCode, String)> {
    let messages = match params.before {
        Some(cursor) => {
            sqlx::query_as::<_, ChatMessage>(
                "SELECT id, conversation_id, sender_id, body
                 FROM chat_messages
                 WHERE conversation_id = $1 AND created_at < $2
                 ORDER BY created_at DESC
                 LIMIT 50"
            )
            .bind(&conversation_id)
            .bind(cursor)
            .fetch_all(&pool)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        }
        None => {
            sqlx::query_as::<_, ChatMessage>(
                "SELECT id, conversation_id, sender_id, body
                 FROM chat_messages
                 WHERE conversation_id = $1
                 ORDER BY created_at DESC
                 LIMIT 50"
            )
            .bind(&conversation_id)
            .fetch_all(&pool)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        }
    };

    Ok(Json(messages))
}
```

The `MessagesQuery` struct captures the optional `before` query parameter:

```rust
#[derive(Debug, Deserialize)]
pub struct MessagesQuery {
    pub before: Option<chrono::DateTime<Utc>>,
}
```

When the client provides a `before` parameter, the handler returns messages that were created before that timestamp. When the client does not provide a `before` parameter, the handler returns the most recent 50 messages.

The order is `DESC` for pagination queries because the client wants the most recent messages first. The frontend reverses the list before displaying it so that messages appear in chronological order.

### The FromRow Pattern

The `sqlx::FromRow` derive macro is the standard way to map database rows to Rust structs in SQLx. The macro generates an implementation of the `FromRow` trait that reads each column by name and calls the appropriate field setter.

For the `ChatMessage` struct, the `FromRow` implementation looks something like this:

```rust
impl sqlx::FromRow<'_, SqliteRow> for ChatMessage {
    fn from_row(row: &SqliteRow) -> Result<Self, sqlx::Error> {
        Ok(ChatMessage {
            id: row.try_get("id")?,
            conversation_id: row.try_get("conversation_id")?,
            sender_id: row.try_get("sender_id")?,
            body: row.try_get("body")?,
        })
    }
}
```

The actual generated code is more complex, but this shows the pattern. Each field is read using `row.try_get("column_name")`. If a column is missing or has the wrong type, `try_get` returns an error.

You do not need to write this implementation yourself. The `#[derive(sqlx::FromRow)]` attribute generates it automatically. You just need to make sure that the struct field names match the database column names.

---

## 9.5 Unit Tests for Chat Types

Unit tests for the chat module verify that the request and response types serialize and deserialize correctly. These tests do not require a database or a running server. They test the data types in isolation.

### The Red-Green-Refactor Cycle

In the Red-Green-Refactor cycle, you start with a test that fails (Red), write the minimum code to make it pass (Green), and then improve the code structure (Refactor). For the chat module, the tests come after the implementation, but the Red-Green-Refactor cycle still applies: the initial implementations are deliberately simple (the Red phase), and the tests verify that the simple implementations work correctly.

The current implementation has two unit tests:

```rust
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
```

These tests deserialize JSON strings into the request structs and verify that the fields are correct. They test that the `Deserialize` derive macro generates the correct deserialization code.

### Test 1: Conversation Request Deserialization

The `test_conversation_request` test creates a JSON string with a `participant_ids` array containing two user IDs. It deserializes the JSON into a `CreateConversationRequest` struct using `serde_json::from_str`. The `.unwrap()` call panics if deserialization fails, which fails the test.

The test then asserts that the `participant_ids` field has exactly two elements. This verifies that the `Vec<String>` field is deserialized correctly from the JSON array.

Let us trace through the deserialization to understand what happens. The `serde_json::from_str` function reads the JSON string and calls the `Deserialize` implementation for `CreateConversationRequest`. The `#[derive(Debug, Deserialize)]` attribute on the struct tells Serde to generate a deserializer that reads each JSON field by name and assigns it to the corresponding struct field.

The JSON object `{"participant_ids": ["user-1", "user-2"]}` has one field named `participant_ids`. The generated deserializer looks for a struct field with the same name. It finds `participant_ids: Vec<String>`. It deserializes the JSON array `["user-1", "user-2"]` into a `Vec<String>`, producing the vector `["user-1", "user-2"]`.

The `assert_eq!(req.participant_ids.len(), 2)` assertion confirms that the vector has two elements. If the JSON had an empty array, the test would fail because the length would be 0.

### Test 2: Message Request Deserialization

The `test_send_message_request` test creates a JSON string with `conversation_id` and `body` fields. It deserializes the JSON into a `SendMessageRequest` struct and asserts that the `body` field equals `"Hello!"`.

This test verifies that the struct deserializes correctly. The `conversation_id` field is `"conv-1"` and the `body` field is `"Hello!"`.

### Running the Tests

Run the unit tests with this command:

```bash
cargo test --package ferrisfeed-backend -- chat::tests
```

The `-- package ferrisfeed-backend` flag restricts the test to the backend package. The `-- chat::tests` argument filters the test names to match only the `chat::tests` module.

The output should look like this:

```
running 2 tests
test chat::tests::test_conversation_request ... ok
test chat::tests::test_send_message_request ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 149 filtered out; finished in 0.01s
```

The two tests pass in 0.01 seconds. There are no database calls, no network requests, and no server startup. The tests run instantly.

### Adding More Unit Tests

You can add more unit tests to cover additional scenarios:

```rust
#[test]
fn test_conversation_request_empty_participants() {
    let json = r#"{"participant_ids": []}"#;
    let req: CreateConversationRequest = serde_json::from_str(json).unwrap();
    assert!(req.participant_ids.is_empty());
}

#[test]
fn test_conversation_request_single_participant() {
    let json = r#"{"participant_ids": ["user-1"]}"#;
    let req: CreateConversationRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.participant_ids.len(), 1);
    assert_eq!(req.participant_ids[0], "user-1");
}

#[test]
fn test_send_message_request_empty_body() {
    let json = r#"{"conversation_id": "conv-1", "body": ""}"#;
    let req: SendMessageRequest = serde_json::from_str(json).unwrap();
    assert!(req.body.is_empty());
}

#[test]
fn test_chat_message_serialization() {
    let msg = ChatMessage {
        id: "msg-1".to_string(),
        conversation_id: "conv-1".to_string(),
        sender_id: "user-1".to_string(),
        body: "Hello, world!".to_string(),
    };

    let json = serde_json::to_string(&msg).unwrap();
    assert!(json.contains("msg-1"));
    assert!(json.contains("conv-1"));
    assert!(json.contains("user-1"));
    assert!(json.contains("Hello, world!"));
}

#[test]
fn test_conversation_response_serialization() {
    let resp = ConversationResponse {
        id: "conv-1".to_string(),
        participants: vec!["user-1".to_string(), "user-2".to_string()],
        last_message: Some("Hello!".to_string()),
    };

    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("conv-1"));
    assert!(json.contains("user-1"));
    assert!(json.contains("user-2"));
    assert!(json.contains("Hello!"));

    let deserialized: ConversationResponse = serde_json::from_str(&json).unwrap();
    assert_eq!(deserialized.id, resp.id);
    assert_eq!(deserialized.participants.len(), 2);
    assert_eq!(deserialized.last_message, Some("Hello!".to_string()));
}

#[test]
fn test_conversation_response_no_last_message() {
    let resp = ConversationResponse {
        id: "conv-2".to_string(),
        participants: vec!["user-1".to_string()],
        last_message: None,
    };

    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("conv-2"));

    let deserialized: ConversationResponse = serde_json::from_str(&json).unwrap();
    assert!(deserialized.last_message.is_none());
}
```

The `test_chat_message_serialization` test creates a `ChatMessage` struct, serializes it to JSON, and checks that all fields appear in the JSON string. This verifies that the `Serialize` derive macro works correctly.

The `test_conversation_response_serialization` test does a round-trip: it creates a response, serializes it, deserializes it back, and checks that the deserialized values match the original. This is a stronger test than just checking for substrings in the JSON.

The `test_conversation_response_no_last_message` test verifies that the `last_message` field is properly serialized as `null` when it is `None`. The Serde library serializes `Option::None` as JSON `null` by default.

### Why Unit Tests for Types Matter

Unit tests for types might seem trivial, but they serve an important purpose. They catch regressions in the serialization behavior. If someone adds a field to a struct without considering the serialization format, the tests might break.

For example, suppose someone adds a `created_at` field to `ChatMessage`:

```rust
#[derive(Debug, Serialize)]
pub struct ChatMessage {
    pub id: String,
    pub conversation_id: String,
    pub sender_id: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
}
```

The existing tests would fail because the JSON string no longer contains just the four fields. The test for `json.contains("Hello, world!")` would still pass, but the round-trip test would fail because the deserialized struct would have a different `created_at` value.

The tests also serve as documentation. They show what the serialization format looks like. A new developer can read the tests to understand what fields a request or response struct contains.

### The `#[cfg(test)]` Module Attribute

The tests are defined in a module with the `#[cfg(test)]` attribute:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    // ...
}
```

The `#[cfg(test)]` attribute tells the compiler to compile this module only when running tests. When building the production binary, the entire module is excluded. This means the test code does not increase the binary size.

The `use super::*;` import brings all items from the parent module (the chat module) into scope. This allows the tests to use `CreateConversationRequest`, `SendMessageRequest`, `ChatMessage`, and other types without prefixing them with `super::`.

---

## 9.6 Integration Tests for Chat Endpoints

Integration tests for the chat endpoints start a real Axum server, send real HTTP requests, and verify the responses. These tests exercise the full request-to-response pipeline, including the WebSocket upgrade.

### The Integration Test File

Integration tests are placed in the `tests/` directory at the crate root. For the chat module, create a file called `tests/chat_integration.rs`:

```rust
use std::net::TcpListener;
use ferrisfeed_backend::chat;

#[tokio::test]
async fn test_create_conversation() {
    let chat_state = chat::new_chat_state();

    let app = axum::Router::new()
        .route("/conversations", axum::routing::post(chat::create_conversation))
        .route("/messages", axum::routing::post(chat::send_message))
        .route("/messages/{conversation_id}", axum::routing::get(chat::list_messages))
        .with_state(chat_state);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_url = format!("http://{}", addr);

    tokio::spawn(async move {
        axum::serve(
            tokio::net::TcpListener::from_std(listener).unwrap(),
            app,
        ).await.unwrap();
    });

    // Give the server a moment to start
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{}/conversations", server_url))
        .json(&serde_json::json!({
            "participant_ids": ["user-1", "user-2"]
        }))
        .send()
        .await
        .unwrap();

    assert!(resp.status().is_success());

    let conversation: serde_json::Value = resp.json().await.unwrap();
    assert!(conversation["id"].as_str().unwrap().len() > 0);
    assert_eq!(conversation["participants"].as_array().unwrap().len(), 2);
}
```

This integration test follows the same pattern as the integration tests in Part 8:

1. Create the application state (`chat_state`)
2. Build an Axum router with the chat routes
3. Bind to a random port using `TcpListener::bind("127.0.0.1:0")`
4. Spawn the server in a background task
5. Wait 100 milliseconds for the server to start
6. Send an HTTP request using `reqwest`
7. Assert the response status and body

### Test 1: Create Conversation Endpoint

The `test_create_conversation` test sends a POST request to `/conversations` with a JSON body containing two participant IDs. It asserts that the response status is success (200 OK) and that the response JSON contains an `id` field (a non-empty string) and a `participants` array with two elements.

This test verifies that:
- The HTTP endpoint is registered and responds
- The request body is deserialized correctly
- The handler returns a success status
- The response JSON has the correct structure
- The conversation ID is generated (not empty)

### Test 2: Send Message Endpoint

```rust
#[tokio::test]
async fn test_send_message() {
    let chat_state = chat::new_chat_state();

    let app = axum::Router::new()
        .route("/messages", axum::routing::post(chat::send_message))
        .with_state(chat_state);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_url = format!("http://{}", addr);

    tokio::spawn(async move {
        axum::serve(
            tokio::net::TcpListener::from_std(listener).unwrap(),
            app,
        ).await.unwrap();
    });

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{}/messages", server_url))
        .json(&serde_json::json!({
            "conversation_id": "conv-1",
            "body": "Hello, world!"
        }))
        .send()
        .await
        .unwrap();

    assert!(resp.status().is_success());

    let message: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(message["conversation_id"], "conv-1");
    assert_eq!(message["body"], "Hello, world!");
    assert!(message["id"].as_str().unwrap().len() > 0);
    assert_eq!(message["sender_id"], "00000000-0000-0000-0000-000000000001");
}
```

This test sends a POST request to `/messages` with a conversation ID and a message body. It asserts that:
- The response status is success
- The `conversation_id` field matches the request
- The `body` field matches the request
- The `id` field is a non-empty string (the generated UUID)
- The `sender_id` field is the hardcoded placeholder UUID

### Test 3: List Messages Endpoint

```rust
#[tokio::test]
async fn test_list_messages() {
    let chat_state = chat::new_chat_state();

    let app = axum::Router::new()
        .route("/messages/{conversation_id}", axum::routing::get(chat::list_messages))
        .with_state(chat_state);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_url = format!("http://{}", addr);

    tokio::spawn(async move {
        axum::serve(
            tokio::net::TcpListener::from_std(listener).unwrap(),
            app,
        ).await.unwrap();
    });

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let client = reqwest::Client::new();
    let resp = client
        .get(format!("{}/messages/test-conv", server_url))
        .send()
        .await
        .unwrap();

    assert!(resp.status().is_success());

    let messages: Vec<serde_json::Value> = resp.json().await.unwrap();
    assert!(messages.is_empty());
}
```

This test sends a GET request to `/messages/test-conv` and asserts that the response is an empty array. This is the expected behavior for the current implementation, which returns an empty list for any conversation.

### Test 4: Full Create + Send + List Flow

```rust
#[tokio::test]
async fn test_chat_flow() {
    let chat_state = chat::new_chat_state();

    let app = axum::Router::new()
        .route("/conversations", axum::routing::post(chat::create_conversation))
        .route("/messages", axum::routing::post(chat::send_message))
        .route("/messages/{conversation_id}", axum::routing::get(chat::list_messages))
        .with_state(chat_state);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server_url = format!("http://{}", addr);

    tokio::spawn(async move {
        axum::serve(
            tokio::net::TcpListener::from_std(listener).unwrap(),
            app,
        ).await.unwrap();
    });

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let client = reqwest::Client::new();

    // Step 1: Create a conversation
    let resp = client
        .post(format!("{}/conversations", server_url))
        .json(&serde_json::json!({
            "participant_ids": ["alice", "bob"]
        }))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success());
    let conversation: serde_json::Value = resp.json().await.unwrap();
    let conv_id = conversation["id"].as_str().unwrap().to_string();

    // Step 2: Send a message
    let resp = client
        .post(format!("{}/messages", server_url))
        .json(&serde_json::json!({
            "conversation_id": conv_id,
            "body": "Hello from Alice!"
        }))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success());
    let _message: serde_json::Value = resp.json().await.unwrap();

    // Step 3: List messages
    let resp = client
        .get(format!("{}/messages/{}", server_url, conv_id))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success());
    let _messages: Vec<serde_json::Value> = resp.json().await.unwrap();
}
```

This test exercises the full create-send-list flow. It creates a conversation, sends a message, and lists the messages. Each step depends on the previous step, which makes this a true end-to-end test.

### Test 5: WebSocket Echo Test

Testing WebSocket connections requires a WebSocket client. The `reqwest` library does not support WebSocket connections. You need a WebSocket client library like `tokio-tungstenite`.

Add `tokio-tungstenite` to `Cargo.toml`:

```toml
[dev-dependencies]
reqwest = { version = "0.12", features = ["json"] }
tokio-tungstenite = "0.21"
```

Here is the WebSocket integration test:

```rust
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::connect_async;

#[tokio::test]
async fn test_websocket_echo() {
    let chat_state = chat::new_chat_state();

    let app = axum::Router::new()
        .route("/ws", axum::routing::get(chat::ws_handler))
        .with_state(chat_state);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        axum::serve(
            tokio::net::TcpListener::from_std(listener).unwrap(),
            app,
        ).await.unwrap();
    });

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let url = format!("ws://{}/ws", addr);
    let (mut ws_stream, _response) = connect_async(url).await.unwrap();

    // Send a text message
    ws_stream.send(tokio_tungstenite::tungstenite::Message::Text(
        "Hello, WebSocket!".to_string()
    )).await.unwrap();

    // Receive the echoed message
    let msg = ws_stream.next().await.unwrap().unwrap();
    if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
        assert_eq!(text, "Hello, WebSocket!");
    } else {
        panic!("Expected text message");
    }
}
```

This test connects to the WebSocket endpoint, sends a text message, and expects the server to echo it back. The test uses `futures_util::StreamExt` for the `next()` method on the WebSocket stream.

The `connect_async` function from `tokio_tungstenite` establishes a WebSocket connection. It returns a tuple of `(WebSocketStream, HttpResponse)`. The `WebSocketStream` implements both `Sink` (for sending messages) and `Stream` (for receiving messages).

The test sends a `Message::Text` and then awaits the next message from the stream. If the received message is also `Message::Text` with the same content, the test passes. If the received message is a different type (like `Message::Binary` or `Message::Close`), the test panics.

### How Integration Tests Verify the Red Phase

The current chat implementation returns hardcoded or empty responses. The integration tests verify that these responses are correct for the Red phase. When you later implement the full database-backed version, the integration tests will need to be updated to match the new behavior.

For example, the `test_list_messages` test currently asserts that the response is an empty array. After implementing database persistence, the test would need to send a message first and then assert that the message appears in the list.

The test structure is designed to support this evolution. Each test is independent and tests a specific endpoint. When you add database persistence, you update the test assertions, not the test structure.

### Test Isolation

Each integration test creates its own router and binds to its own port. This ensures that tests are isolated from each other. Two tests running in parallel do not interfere because they are listening on different ports.

The random port binding (`TcpListener::bind("127.0.0.1:0")`) is essential for parallel test execution. If tests used a hardcoded port like 8080, they would conflict with each other and with the development server.

The `tokio::spawn` function runs the server in a background task. When the test function returns, the `JoinHandle` is dropped, which cancels the background task. This means the server is automatically shut down when the test completes.

### Running Integration Tests

Run the integration tests with this command:

```bash
cargo test --test chat_integration
```

The `--test chat_integration` flag tells Cargo to run only the tests in the `tests/chat_integration.rs` file. This is faster than running all tests because it skips the unit tests and the other integration test files.

Cargo compiles integration test files as separate crates. Each file in the `tests/` directory is compiled as a separate binary. This means the integration tests have their own compilation unit and do not share state with the unit tests.

### The Watch Out Section

Here are the common pitfalls when writing chat integration tests.

The WebSocket test requires the `futures-util` crate for the `StreamExt` trait. If you get a compilation error about the `next()` method not being found, add `futures-util` to your `Cargo.toml`:

```toml
[dependencies]
futures-util = "0.3"
```

The `tokio-tungstenite` crate depends on the `tungstenite` crate internally. The `Message` type is re-exported as `tokio_tungstenite::tungstenite::Message`. Make sure you use the correct path.

The 100-millisecond sleep before sending requests is a race condition mitigation. If the server takes longer than 100ms to start, the request will fail with a connection refused error. In practice, 100ms is enough for a local server. If your tests are flaky, increase the sleep to 200ms or use a retry loop:

```rust
async fn wait_for_server(url: &str, max_retries: u32) {
    for i in 0..max_retries {
        if reqwest::get(url).await.is_ok() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("Server did not start within {} retries", max_retries);
}
```

This retry loop sends health check requests until the server responds. If the server does not respond within the retry limit, the function panics and the test fails with a clear message.

The WebSocket URL uses the `ws://` scheme, not `http://`. Make sure you construct the URL correctly:

```rust
let url = format!("ws://{}/ws", addr);
```

If you use `http://` instead of `ws://`, the `connect_async` function will try to establish an HTTP connection and fail.

Integration tests that use the database need a running PostgreSQL instance. The chat integration tests in the Red phase do not use the database, so they can run without PostgreSQL. This is intentional: the Red phase tests verify the HTTP handlers and WebSocket upgrade without database dependencies.

---

## Summary

Part 9 covered real-time chat using WebSockets in FerrisFeed. You learned the WebSocket upgrade pattern, the broadcast channel pattern, and how to implement chat endpoints with HTTP and WebSocket handlers.

**Chapter 9.1: The chat schema (conversations, members, messages tables).** You learned the three-table schema: `conversations` (id, created_at), `conversation_members` (conversation_id, user_id, joined_at), and `chat_messages` (id, conversation_id, sender_id, body, created_at). The composite index on `chat_messages(conversation_id, created_at)` speeds up the "list recent messages" query. The index on `conversation_members(user_id)` speeds up the "find my conversations" query. The junction table pattern for many-to-many relationships separates the conversation identity from its membership.

**Chapter 9.2: WebSocket upgrade pattern (WebSocketUpgrade, on_upgrade, handle_socket).** You learned the WebSocket upgrade process: the client sends an HTTP GET request with upgrade headers, the server responds with a 101 Switching Protocols status, and the connection switches to the WebSocket protocol. The `WebSocketUpgrade` extractor in Axum handles this process. The `on_upgrade` method accepts a closure that receives the upgraded socket. The `handle_socket` function manages the connection lifetime with a receive loop. The broadcast channel pattern from `tokio::sync::broadcast` enables real-time message fan-out to all connected clients. The `ChatState` type (`Arc<RwLock<HashMap<String, broadcast::Sender<String>>>>`) stores one broadcast sender per conversation.

**Chapter 9.3: Creating conversations and sending messages.** You learned the HTTP handlers that create conversations and send messages. The `create_conversation` handler takes a list of participant IDs and returns a conversation with a generated UUID. The `send_message` handler takes a conversation ID and a message body and returns a `ChatMessage` with a generated UUID. Both handlers use the Red phase pattern: they compile and return responses but do not persist data. In the full Green phase, the handlers would insert rows into the database and publish messages to the broadcast channel.

**Chapter 9.4: Listing chat messages by conversation.** You learned the `list_messages` handler that takes a conversation ID from the URL path and returns a list of messages. The current implementation returns an empty list (Red phase). The full implementation would query the `chat_messages` table with `WHERE conversation_id = $1 ORDER BY created_at ASC LIMIT 50`. You learned the `sqlx::FromRow` derive macro for mapping database rows to Rust structs, cursor-based pagination with the `before` query parameter, and the `Path` extractor for capturing URL path parameters.

**Chapter 9.5: Unit tests for chat types.** You wrote unit tests that verify serialization and deserialization of the chat request and response types. The tests use `serde_json::from_str` for deserialization and `serde_json::to_string` for serialization. The round-trip test pattern (serialize then deserialize and compare) catches regressions in field names and types. The `#[cfg(test)]` attribute keeps test code out of the production binary. The two existing tests verify `CreateConversationRequest` and `SendMessageRequest` deserialization. You added tests for edge cases: empty participant lists, empty message bodies, and `Option::None` serialization.

**Chapter 9.6: Integration tests for chat endpoints.** You wrote integration tests that start a real Axum server with random port binding, send HTTP requests, and verify responses. The tests cover the create conversation endpoint, the send message endpoint, the list messages endpoint, and the full create-send-list flow. The WebSocket echo test uses `tokio-tungstenite` to connect to the WebSocket endpoint, send a text message, and verify the echo response. The tests use random port binding (`TcpListener::bind("127.0.0.1:0")`) for parallel test isolation. The 100-millisecond startup delay prevents connection-refused errors.

**Key concepts covered:** `WebSocketUpgrade` extractor for HTTP-to-WebSocket upgrades, `broadcast::Sender` and `broadcast::Receiver` for real-time message fan-out, `tokio::sync::RwLock` for concurrent state access, `Arc` for shared ownership across tasks, `Sqlx::FromRow` derive macro for database row mapping, composite indexes on `(conversation_id, created_at)` for message listing, cursor-based pagination with `before` timestamp, `Path` extractor for URL parameters, `#[cfg(test)]` for conditional compilation of test modules, round-trip serialization testing, integration test setup with `TcpListener::bind("127.0.0.1:0")`, WebSocket client testing with `tokio-tungstenite`, the Red-Green-Refactor pattern applied to HTTP handlers.

The chat schema in the migration file defines three tables and two indexes that support all chat operations. The `ChatState` type provides in-memory broadcast channels for real-time message delivery. The HTTP handlers provide the create, send, and list operations. The WebSocket handler provides the real-time push channel.

The Red-phase implementations return hardcoded responses that let you test the HTTP pipeline and the WebSocket upgrade without a database. The Green-phase implementations add database persistence and broadcast publishing. The integration tests are designed to work with both phases.

In Part 10, you will build on these features by adding user profiles and federation.

---

## Last 500 Words

The `tokio-tungstenite` crate depends on the `tungstenite` crate internally. The `Message` type is re-exported as `tokio_tungstenite::tungstenite::Message`. Make sure you use the correct path.

The 100-millisecond sleep before sending requests is a race condition mitigation. If the server takes longer than 100ms to start, the request will fail with a connection refused error. In practice, 100ms is enough for a local server. If your tests are flaky, increase the sleep to 200ms or use a retry loop.

The WebSocket URL uses the `ws://` scheme, not `http://`. If you use `http://` instead of `ws://`, the `connect_async` function will try to establish an HTTP connection and fail.

Integration tests that use the database need a running PostgreSQL instance. The chat integration tests in the Red phase do not use the database, so they can run without PostgreSQL. This is intentional: the Red phase tests verify the HTTP handlers and WebSocket upgrade without database dependencies.

Part 9 covered real-time chat using WebSockets in FerrisFeed. You learned the WebSocket upgrade pattern, the broadcast channel pattern, and how to implement chat endpoints with HTTP and WebSocket handlers.

Chapter 9.1: You learned the three-table schema: `conversations`, `conversation_members`, and `chat_messages`. The composite index on `chat_messages(conversation_id, created_at)` speeds up the message listing query. The junction table pattern separates conversation identity from membership.

Chapter 9.2: You learned the WebSocket upgrade process with `WebSocketUpgrade`, `on_upgrade`, and `handle_socket`. The broadcast channel pattern from `tokio::sync::broadcast` enables real-time message fan-out. The `ChatState` type stores one broadcast sender per conversation.

Chapter 9.3: You learned the HTTP handlers that create conversations and send messages. Both handlers use the Red phase pattern: they compile and return responses but do not persist data.

Chapter 9.4: You learned the `list_messages` handler that takes a conversation ID from the URL path. The full implementation would query the `chat_messages` table with `WHERE conversation_id = $1 ORDER BY created_at ASC LIMIT 50`.

Chapter 9.5: You wrote unit tests that verify serialization and deserialization of the chat request and response types. The round-trip test pattern catches regressions. The `#[cfg(test)]` attribute keeps test code out of the production binary.

Chapter 9.6: You wrote integration tests that start a real Axum server, send HTTP requests, and verify responses. The WebSocket echo test uses `tokio-tungstenite` to connect, send, and receive messages. Random port binding enables parallel test execution.

The chat schema in the migration file defines three tables and two indexes that support all chat operations. The `ChatState` type provides in-memory broadcast channels for real-time message delivery. The HTTP handlers provide create, send, and list operations. The WebSocket handler provides the real-time push channel.

The Red-phase implementations return hardcoded responses that let you test the HTTP pipeline and the WebSocket upgrade without a database. The Green-phase implementations add database persistence and broadcast publishing. The integration tests are designed to work with both phases.

In Part 10, you will build on these features by adding user profiles and federation.
