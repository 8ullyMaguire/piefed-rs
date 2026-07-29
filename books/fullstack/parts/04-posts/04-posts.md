# Part 4: Posts

In this part, you will add post endpoints to FerrisFeed. Posts are the primary content type on any social platform. Each post belongs to a community, has a title, an optional body, and an optional URL. Users create posts, browse the latest posts across all communities, and move posts between communities. You will also add scheduled posts, which are posts that get published at a future date.

By the end of this part, your server will expose routes for creating, listing, moving, and scheduling posts. You will write both unit tests for the request and response types, and integration tests that start a real server, send HTTP requests, and verify responses against a real database.

The posts feature builds on everything you have learned so far. From Part 3, you know how to define structs with `Deserialize` and `Serialize`, how to use `sqlx::query_as` with `FromRow`, and how to organize handlers into modules. From Part 2, you know how routes are registered in `main.rs`. The difference this time is that posts have a foreign key relationship with communities. Every post must reference an existing community. You will see how that relationship affects both the SQL queries and the error handling.

The post system is more complex than communities because it introduces multi-step operations. Creating a post is a single INSERT. But moving a post requires a read, a check, an update, and a log entry. Scheduling a post introduces time-shifted publishing with a status lifecycle. Each operation has its own set of failure modes: foreign key violations when the community does not exist, idempotency checks when moving to the same community, and validation when the scheduled time is in the past. These patterns appear in every feature you build from this point forward.

Here is the complete list of routes you will build:

```rust
.route("/posts", get(post::list))
.route("/posts", axum_post(post::create))
.route("/posts/move", axum_post(post_move::move_post))
.route("/posts/schedule", axum_post(scheduled_post::schedule))
.route("/posts/scheduled", get(scheduled_post::list_scheduled))
.route("/posts/scheduled/{id}/cancel", axum_post(scheduled_post::cancel_scheduled))
```

Six routes across three modules. The `post` module handles basic CRUD. The `post_move` module handles moving posts between communities. The `scheduled_post` module handles time-shifted publishing.

Here is the database schema for the posts table from the migration:

```sql
CREATE TABLE IF NOT EXISTS posts (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    title VARCHAR(500) NOT NULL,
    body TEXT,
    url VARCHAR(2000),
    community_id TEXT REFERENCES communities(id) ON DELETE CASCADE,
    author_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS scheduled_posts (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    title VARCHAR(500) NOT NULL,
    body TEXT,
    url VARCHAR(2000),
    community_id TEXT REFERENCES communities(id) ON DELETE CASCADE,
    author_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    scheduled_at TIMESTAMPTZ NOT NULL,
    status VARCHAR(20) DEFAULT 'pending',
    created_at TIMESTAMPTZ DEFAULT NOW()
);
```

The `posts` table has a `community_id` foreign key that references `communities(id)`. The `ON DELETE CASCADE` means if a community is deleted, all its posts are deleted too. The `author_id` foreign key references `users(id)`, with the same cascade behavior.

The `scheduled_posts` table mirrors the `posts` table but adds two extra columns: `scheduled_at` (the future date when the post should publish) and `status` (tracks whether the post is `pending`, `published`, or `cancelled`). Scheduled posts are stored separately from live posts so they do not appear in the listing endpoint until their scheduled time arrives.

There are three indexes on the posts table:

```sql
CREATE INDEX IF NOT EXISTS idx_posts_community_id ON posts(community_id);
CREATE INDEX IF NOT EXISTS idx_posts_author_id ON posts(author_id);
CREATE INDEX IF NOT EXISTS idx_posts_created_at ON posts(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_scheduled_posts_pending ON scheduled_posts(status, scheduled_at) WHERE status = 'pending';
```

The first three indexes speed up queries that filter by community, filter by author, or sort by creation date. The fourth is a partial index on `scheduled_posts` that only indexes rows where `status = 'pending'`. This is the set of rows that a background worker would query to find posts ready to publish.

Now let me walk you through each chapter.

---

## Chapter 4.1: Creating Posts (POST /api/posts)

### The Goal

By the end of this chapter, you will write the `create` function in `backend/src/post.rs`. This function handles a POST request to `/api/posts`. It accepts a JSON body with `title`, optional `body`, optional `url`, and `community_id`. It inserts a new row into the `posts` table and returns the created post as JSON.

### Red Phase - The Failing Test

Open `backend/src/post.rs`. If the file is empty or does not exist, create it. Add this minimal skeleton:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct CreatePostRequest {
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub community_id: String,
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreatePostRequest>,
) -> Result<Json<()>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Now add a unit test at the bottom of the file:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_post_request_deserialize() {
        let json = r#"{"title": "Test Post", "body": "Hello", "community_id": "550e8400-e29b-41d4-a716-446655440000"}"#;
        let req: CreatePostRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title, "Test Post");
        assert_eq!(req.body, Some("Hello".to_string()));
    }
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend post::tests -- --nocapture
```

Two things will happen. First, the `todo!()` in the `create` function will cause a panic if anything calls it, but the unit test does not call `create` directly. Second, the test will fail to compile if `CreatePostRequest` does not derive `Deserialize` or if the struct fields do not match the JSON keys.

Your job is to fix both issues: make the unit test pass, then implement the real `create` function.

### Tips and Hints

What fields does the `posts` table have? How do you map a database row to a Rust struct? What SQLx method returns a single row after an INSERT? How do you generate a UUID for the `author_id` if you do not have real authentication yet?

Look at how `community::create` works. The pattern is identical: define a request struct, define a response struct, define a row struct, then write a handler that extracts state, deserializes JSON, runs a query, and returns the result.

### Your Turn

Open `backend/src/post.rs`. Replace the `todo!()` with real code. You will need:

1. A `PostResponse` struct with fields: `id`, `title`, `body`, `url`, `community_id`, `author_id`, `created_at`.
2. A `PostRow` struct (private, not `pub`) with the same fields, deriving `sqlx::FromRow`.
3. A `create` handler that:
   - Accepts `State(pool)` and `Json(req)`.
   - Generates a placeholder `author_id` using `uuid::Uuid::new_v4().to_string()`.
   - Runs `INSERT INTO posts ... RETURNING` with all fields bound.
   - Maps the `PostRow` to a `PostResponse`.
   - Returns `Ok(Json(post_response))`.

Run the tests after each change. The unit test only checks `CreatePostRequest` deserialization, so it should pass quickly. Then confirm the full code compiles with `cargo check -p ferrisfeed-backend`.

### Green Phase - One Solution

Here is the complete `create` function and supporting types:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct CreatePostRequest {
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub community_id: String,
}

#[derive(Debug, Serialize)]
pub struct PostResponse {
    pub id: String,
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub community_id: String,
    pub author_id: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct PostRow {
    id: String,
    title: String,
    body: Option<String>,
    url: Option<String>,
    community_id: String,
    author_id: String,
    created_at: DateTime<Utc>,
}

pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreatePostRequest>,
) -> Result<Json<PostResponse>, (axum::http::StatusCode, String)> {
    // In production, get author_id from session
    let author_id = uuid::Uuid::new_v4().to_string();

    let post = sqlx::query_as::<_, PostRow>(
        r#"
        INSERT INTO posts (title, body, url, community_id, author_id)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, title, body, url, community_id, author_id, created_at
        "#
    )
    .bind(&req.title)
    .bind(&req.body)
    .bind(&req.url)
    .bind(&req.community_id)
    .bind(&author_id)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(PostResponse {
        id: post.id,
        title: post.title,
        body: post.body,
        url: post.url,
        community_id: post.community_id,
        author_id: post.author_id,
        created_at: post.created_at,
    }))
}
```

Let me explain each piece.

**The request struct:**
`CreatePostRequest` has four fields. `title` is required and maps to the `title` column in the database. `body` and `url` are `Option<String>` because a post can have text, a link, or both. At least one of them should be non-empty in a real application, but the database does not enforce that at the schema level. `community_id` is required because every post must belong to a community. The `Serialize` derive macro generates code that converts a `CreatePostRequest` into JSON when the client sends the request body. The `Deserialize` derive macro generates code that converts incoming JSON into a Rust struct. The `Debug` derive macro adds formatted printing, which is useful for logging and error messages. You already saw this same pattern in the `CreateCommunityRequest` struct in Part 3.

**The response struct:**
`PostResponse` has seven fields. It includes everything the client needs to display a post: the auto-generated `id`, the `title`, optional `body`, optional `url`, the `community_id` the post belongs to, the `author_id` of the person who created it, and the `created_at` timestamp. The `Serialize` derive macro is needed because we return this struct as JSON in the HTTP response body.

**The row struct:**
`PostRow` looks identical to `PostResponse`. It exists because SQLx needs a struct that implements `FromRow` to map database rows to Rust values. The `FromRow` derive macro generates code that matches column names from the SQL query to struct fields by name. If a column name in the query does not match a field name in the struct, the compiler gives a clear error.

You might wonder why we have both `PostResponse` and `PostRow` when they have the same fields. The reason is separation of concerns. `PostRow` is private (no `pub` keyword) because it is an implementation detail of the module. `PostResponse` is public because it is part of the module's API. If later we want to add a field to the response that is computed (like a vote count) rather than stored in a column, we can add it to `PostResponse` without affecting `PostRow`. For now they are identical, but maintaining both from the start is cleaner than refactoring later.

**The handler function:**
The first line after the function signature is a comment and a placeholder:

```rust
let author_id = uuid::Uuid::new_v4().to_string();
```

In a real application, the `author_id` would come from the authenticated user's session. Since we have not wired up session-based authentication for post creation, we generate a random UUID. This is a placeholder. Every post created through this endpoint will get a different random author ID. Later, when you add authentication checks, you will replace this line with something like `let author_id = session.user_id`.

The `sqlx::query_as` call builds a typed query. The generic parameter `PostRow` tells SQLx what type to map each row to. The SQL string is a raw SQL INSERT with RETURNING. The `$1`, `$2`, etc. are positional bind parameters. SQLx uses `$N` syntax regardless of the database backend, even though PostgreSQL natively uses `$N`. The `bind` method replaces each parameter in order.

After binding all five parameters, `fetch_one` executes the query and expects exactly one row back. The INSERT ... RETURNING clause guarantees that exactly one row is inserted (barring constraint violations), so `fetch_one` is correct here.

The `map_err` converts the SQLx error into a tuple of HTTP status code and error message. The status code is `500 INTERNAL_SERVER_ERROR` for now. A more sophisticated implementation would return `400 BAD REQUEST` for foreign key violations (if the `community_id` does not exist) and `409 CONFLICT` for unique constraint violations.

The final expression maps the `PostRow` to a `PostResponse` using an explicit struct literal. Every field from the row is assigned to the corresponding field in the response. The result is wrapped in `Ok(Json(...))` to produce a successful HTTP response with JSON content type.

### Refactor and Try More

Replace the placeholder `author_id` with an error if the user is not authenticated. You will need to integrate with the session system from Part 2. The session stores the user's ID after login. In the `create` handler, extract the session and read the `user_id` field:

```rust
use axum::extract::FromRef;
use tower_sessions::Session;

// In the handler:
let user_id: Option<String> = session.get("user_id").await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

let author_id = user_id.ok_or((StatusCode::UNAUTHORIZED, "Not logged in".to_string()))?;
```

This is a preview of how authentication will work in production. The session is set during login and cleared during logout. The handler checks for its existence and rejects unauthenticated requests.

### Watch Out

The `dbg!` macro can help debug deserialization issues. If a POST request fails with a deserialization error, add `dbg!(&req)` after the `Json(req)` extractor to see what the server received. This prints the deserialized struct to stderr.

The `uuid` crate must be in your `Cargo.toml` dependencies for `Uuid::new_v4()` to work. If the crate is not listed, add it:

```toml
uuid = { version = "1", features = ["v4"] }
```

The `chrono` crate must be in your dependencies with the `serde` feature enabled:

```toml
chrono = { version = "0.4", features = ["serde"] }
```

Without `chrono/serde`, the `DateTime<Utc>` fields in `PostResponse` will not serialize correctly. The serde feature enables the `Serialize` and `Deserialize` implementations for `DateTime`.

The `RETURNING` clause is PostgreSQL-specific. If you ever switch to a different database, you will need to change the query. SQLite uses `RETURNING` only in version 3.35 and later. MySQL does not support `RETURNING` at all. Stick with PostgreSQL for this project.

One more thing about the `CreatePostRequest` struct. The `body` and `url` fields are both `Option<String>`. This means a client could send a request where both are `None`. The post would have no content and no link. That might not make sense for your application. If you want to enforce that at least one of `body` or `url` is present, add validation in the handler before running the INSERT:

```rust
if req.body.is_none() && req.url.is_none() {
    return Err((
        axum::http::StatusCode::BAD_REQUEST,
        "Post must have a body, a URL, or both".to_string(),
    ));
}
```

This validation happens at the application layer, not the database layer. The database schema allows both columns to be NULL, so the constraint must be enforced in Rust code. Placing the check right after the `Json(req)` extractor means the error is returned before any database query runs, which is faster than waiting for a round-trip to PostgreSQL and avoids wasting a database connection on an invalid request.

Another validation to consider is the `title` length. The database column `title VARCHAR(500)` enforces a maximum of 500 characters. If the client sends a longer title, PostgreSQL rejects the INSERT with a string data right truncation error. You can validate the title length in Rust before the query to give a clearer error message:

```rust
if req.title.len() > 500 {
    return Err((
        axum::http::StatusCode::BAD_REQUEST,
        "Title must be 500 characters or fewer".to_string(),
    ));
}
```

This kind of early validation improves the developer experience for API consumers. Instead of receiving a generic 500 Internal Server Error from the database, they get a specific 400 Bad Request with a message that tells them exactly what went wrong.

---

## Chapter 4.2: Listing Posts (GET /api/posts)

### The Goal

By the end of this chapter, you will write the `list` function in `backend/src/post.rs`. This function handles a GET request to `/api/posts`. It queries the `posts` table ordered by creation date descending, limited to 50 results, and returns them as a JSON array.

### Red Phase - The Failing Test

Add a unit test to the `#[cfg(test)]` block in `backend/src/post.rs`:

```rust
#[test]
fn test_post_response_serialize() {
    let response = PostResponse {
        id: "abc-123".to_string(),
        title: "Test Post".to_string(),
        body: Some("Body text".to_string()),
        url: Some("https://example.com".to_string()),
        community_id: "comm-1".to_string(),
        author_id: "user-1".to_string(),
        created_at: Utc::now(),
    };
    let json = serde_json::to_string(&response).unwrap();
    assert!(json.contains("\"title\":\"Test Post\""));
    assert!(json.contains("\"community_id\":\"comm-1\""));
}
```

This test verifies that `PostResponse` serializes correctly as JSON. If `Serialize` is not derived on `PostResponse`, the test will not compile.

Run the test:

```bash
cargo test -p ferrisfeed-backend post::tests -- --nocapture
```

Now add a functional `list` handler with a `todo!()`:

```rust
pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<PostResponse>>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Build the project:

```bash
cargo check -p ferrisfeed-backend
```

The compiler will accept the `todo!()` because the return type is already valid. The real work is replacing `todo!()` with a working query.

### Tips and Hints

What SELECT query returns all posts ordered by newest first? How do you limit the number of results in PostgreSQL? What SQLx method returns multiple rows? How do you convert a `Vec<PostRow>` to a `Vec<PostResponse>`?

Look at `community::list` from Part 3. The pattern is identical: `query_as` with `fetch_all`, then `map` and `collect` to convert rows to response types.

### Your Turn

Open `backend/src/post.rs`. Replace the `todo!()` in the `list` function with a real implementation. The function should:

1. Run a SELECT query that returns `id, title, body, url, community_id, author_id, created_at` from the `posts` table.
2. Order by `created_at DESC`.
3. Limit to 50 rows.
4. Map each `PostRow` to a `PostResponse`.
5. Return the `Vec<PostResponse>` as JSON.

Run the tests after implementing. The serialize test should pass, and `cargo check -p ferrisfeed-backend` should succeed.

### Green Phase - One Solution

Here is the complete `list` function:

```rust
pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<PostResponse>>, (axum::http::StatusCode, String)> {
    let posts = sqlx::query_as::<_, PostRow>(
        r#"
        SELECT id, title, body, url, community_id, author_id, created_at
        FROM posts
        ORDER BY created_at DESC
        LIMIT 50
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(posts.into_iter().map(|p| PostResponse {
        id: p.id,
        title: p.title,
        body: p.body,
        url: p.url,
        community_id: p.community_id,
        author_id: p.author_id,
        created_at: p.created_at,
    }).collect()))
}
```

Let me explain the query and the iteration pattern.

**The SELECT query:**

```sql
SELECT id, title, body, url, community_id, author_id, created_at
FROM posts
ORDER BY created_at DESC
LIMIT 50
```

This query lists all posts in reverse chronological order. The `ORDER BY created_at DESC` clause puts the newest posts first. The `LIMIT 50` clause limits the result to at most 50 rows.

Why 50? For a social news aggregator like FerrisFeed, showing the 50 most recent posts is a reasonable default. A production application would add pagination with `OFFSET` and `LIMIT` parameters, but for the MVP version, a fixed limit is fine.

**The fetch method:**

`fetch_all` returns a `Vec<PostRow>`. If there are no posts in the database, it returns an empty vector. This is different from `fetch_one`, which would return an error if there are no rows. Using `fetch_all` for a list endpoint is always correct because an empty list is a valid response.

**The iteration pattern:**

```rust
posts.into_iter().map(|p| PostResponse { ... }).collect()
```

The `into_iter()` method consumes the `Vec<PostRow>` and gives ownership of each `PostRow` to the closure. The `map` closure takes each row and creates a new `PostResponse` by copying the fields. The `collect()` method gathers all the mapped values into a new `Vec<PostResponse>`.

The `Json(...)` wrapper serializes the `Vec<PostResponse>` as a JSON array. The response looks like:

```json
[
    {
        "id": "abc-123",
        "title": "My Post",
        "body": "Post content",
        "url": null,
        "community_id": "comm-1",
        "author_id": "user-1",
        "created_at": "2024-12-01T10:00:00Z"
    },
    {
        "id": "def-456",
        "title": "Another Post",
        "body": null,
        "url": "https://example.com",
        "community_id": "comm-2",
        "author_id": "user-2",
        "created_at": "2024-12-01T09:30:00Z"
    }
]
```

Each object in the array has the same seven fields. Nullable fields like `body` and `url` appear as `null` in JSON when they have no value.

### Refactor and Try More

Add pagination parameters to the list endpoint. Accept optional `offset` and `limit` query parameters. Use Axum's `Query` extractor:

```rust
use axum::extract::Query;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct ListPostParams {
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

pub async fn list(
    State(pool): State<PgPool>,
    Query(params): Query<ListPostParams>,
) -> Result<Json<Vec<PostResponse>>, (axum::http::StatusCode, String)> {
    let limit = params.limit.unwrap_or(50).min(100);
    let offset = params.offset.unwrap_or(0);

    let posts = sqlx::query_as::<_, PostRow>(
        r#"
        SELECT id, title, body, url, community_id, author_id, created_at
        FROM posts
        ORDER BY created_at DESC
        LIMIT $1
        OFFSET $2
        "#
    )
    .bind(limit)
    .bind(offset)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(posts.into_iter().map(|p| PostResponse { ... }).collect()))
}
```

This gives the client control over which page of results they see.

### Watch Out

The `map_err` closure converts any database error to a 500 status code. In production, you would want to distinguish between different error types. A connection error is different from a query syntax error. For now, treating all errors as 500 is acceptable, but as your application grows, add more specific error handling.

The `LIMIT 50` without pagination means the list endpoint only ever returns the 50 most recent posts. If a user wants to see older posts, they cannot. Pagination fixes this, but it is not implemented yet. For a code-along book, the fixed limit keeps the initial version simple.

The `PostRow` struct is private. If you try to use it in another module (like the test file), the compiler will refuse because private types cannot be used outside their module. This is by design. Only the `post` module should know about `PostRow`. External code uses `PostResponse` instead.

---

## Chapter 4.3: Moving Posts Between Communities

### The Goal

By the end of this chapter, you will write the `move_post` function in `backend/src/post_move.rs`. This is a separate module from the main post CRUD because moving a post between communities involves more than a simple UPDATE. The handler must verify the post exists, check that the target community is different from the current one, update the post's `community_id`, and log the move in the `mod_log` table.

### Red Phase - The Failing Test

Open `backend/src/post_move.rs`. If the file does not exist, create it with this skeleton:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct MovePostRequest {
    pub post_id: String,
    pub to_community_id: String,
}

pub async fn move_post(
    State(pool): State<PgPool>,
    Json(req): Json<MovePostRequest>,
) -> Result<Json<()>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Add a unit test:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_move_request_deserialize() {
        let json = r#"{"post_id": "abc", "to_community_id": "def"}"#;
        let req: MovePostRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, "abc");
        assert_eq!(req.to_community_id, "def");
    }
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend post_move::tests -- --nocapture
```

The test will pass as soon as `MovePostRequest` is correctly defined. The `todo!()` in `move_post` does not affect this unit test because the test only checks deserialization.

Now add a module declaration to `main.rs` if it is not already there:

```rust
mod post_move;
```

Build to confirm:

```bash
cargo check -p ferrisfeed-backend
```

The real challenge is implementing the `move_post` function. Let me show you the expected behavior.

### Tips and Hints

How do you check that a post exists before updating it? What SQLx method returns an optional value? How do you return a 404 error if the post is not found? What HTTP status code should you use when the post is already in the target community?

The function does three things in sequence:
1. Fetch the current `community_id` of the post.
2. Check if the target is different from the current community.
3. UPDATE the post's `community_id` and `updated_at` timestamp.

Optional: write a row to the `mod_log` table to record the move. This gives moderators an audit trail.

### Your Turn

Open `backend/src/post_move.rs`. Replace the `todo!()` in the `move_post` function. The implementation should:

1. Query the `posts` table to get the current `community_id` for the given `post_id`.
2. Use `fetch_optional` because the post might not exist.
3. If the post is not found, return `(StatusCode::NOT_FOUND, "Post not found")`.
4. If the current `community_id` equals the requested `to_community_id`, return `(StatusCode::BAD_REQUEST, "Already in that community")`.
5. Run an UPDATE query that sets `community_id` to the new value and `updated_at` to `NOW()`.
6. Optionally, log the move in the `mod_log` table.
7. Return a `MovePostResponse` with the post ID, the original community, the target community, and a `moved: true` field.

Run `cargo check -p ferrisfeed-backend` to verify the code compiles.

### Green Phase - One Solution

Here is the complete `move_post` function and supporting types:

```rust
#[derive(Debug, Deserialize)]
pub struct MovePostRequest {
    pub post_id: String,
    pub to_community_id: String,
}

#[derive(Debug, Serialize)]
pub struct MovePostResponse {
    pub post_id: String,
    pub from_community_id: String,
    pub to_community_id: String,
    pub moved: bool,
}

pub async fn move_post(
    State(pool): State<PgPool>,
    Json(req): Json<MovePostRequest>,
) -> Result<Json<MovePostResponse>, (axum::http::StatusCode, String)> {
    // Get current community
    let from_community_id = sqlx::query_scalar::<_, String>(
        r#"SELECT community_id FROM posts WHERE id = $1"#
    )
    .bind(&req.post_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Post not found".to_string()))?;

    if from_community_id == req.to_community_id {
        return Err((axum::http::StatusCode::BAD_REQUEST, "Already in that community".to_string()));
    }

    // Move the post
    sqlx::query(
        r#"UPDATE posts SET community_id = $1, updated_at = NOW() WHERE id = $2"#
    )
    .bind(&req.to_community_id)
    .bind(&req.post_id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    // Log the move
    sqlx::query(
        r#"
        INSERT INTO mod_log (action, target_type, target_id, reason, moderator_id)
        VALUES ('move_post', 'post', $1, $2, $3)
        "#
    )
    .bind(&req.post_id)
    .bind(format!("Moved to community {}", req.to_community_id))
    .bind("00000000-0000-0000-0000-000000000001")  // placeholder moderator
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(MovePostResponse {
        post_id: req.post_id,
        from_community_id,
        to_community_id: req.to_community_id,
        moved: true,
    }))
}
```

Let me break down each section.

**Fetching the current community:**

```rust
let from_community_id = sqlx::query_scalar::<_, String>(
    r#"SELECT community_id FROM posts WHERE id = $1"#
)
.bind(&req.post_id)
.fetch_optional(&pool)
.await
.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
.ok_or((StatusCode::NOT_FOUND, "Post not found".to_string()))?;
```

This uses `query_scalar` instead of `query_as`. `query_scalar` returns a single column value instead of a full row. The generic parameters `query_scalar::<_, String>` specify that the expected output type is `String`. The `_` is a placeholder for the database driver type, which SQLx infers from the pool.

`fetch_optional` returns `Option<String>`. If the post exists, the result is `Some(community_id)`. If the post does not exist, the result is `None`. The `.ok_or(...)?` converts `None` into a `NOT_FOUND` error response. This is a common pattern in Rust: chain `fetch_optional` with `.ok_or` to handle the not-found case concisely.

**Checking for same community:**

```rust
if from_community_id == req.to_community_id {
    return Err((StatusCode::BAD_REQUEST, "Already in that community".to_string()));
}
```

This guard clause prevents unnecessary updates. If the post is already in the requested community, we return early with a 400 Bad Request. This is an idempotency check: moving a post to the community it is already in should be a no-op, but we treat it as an error to alert the caller they made a mistake.

**The UPDATE query:**

```rust
sqlx::query(
    r#"UPDATE posts SET community_id = $1, updated_at = NOW() WHERE id = $2"#
)
.bind(&req.to_community_id)
.bind(&req.post_id)
.execute(&pool)
.await
.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
```

Notice we use `sqlx::query` here, not `sqlx::query_as`. The `query` function runs a SQL statement but does not return any rows. We use `execute` instead of `fetch_one` or `fetch_all`. The `execute` method returns a `PgQueryResult` that contains the number of rows affected. We do not use that result here because we already know the post exists from the earlier check.

The `updated_at = NOW()` clause updates the timestamp so the client can see when the post was last modified. Without this, `updated_at` would retain its original value, and there would be no record of the move.

**Logging the move:**

```sql
INSERT INTO mod_log (action, target_type, target_id, reason, moderator_id)
VALUES ('move_post', 'post', $1, $2, $3)
```

The `mod_log` table records moderation actions. Every move gets an entry with the action name `move_post`, the target type `post`, the post ID, a human-readable reason, and the moderator who performed the move. The moderator ID is a placeholder for now, just like the `author_id` in the create handler. In production, this would come from the authenticated user's session.

**The response:**

```rust
Ok(Json(MovePostResponse {
    post_id: req.post_id,
    from_community_id,
    to_community_id: req.to_community_id,
    moved: true,
}))
```

The response tells the client which post was moved, where it came from, where it went, and confirms the move succeeded. The `moved: true` field is a convenience for the client to check the result without parsing the other fields.

### Refactor and Try More

Add validation that the target community exists before moving the post. Query the `communities` table with `fetch_optional` and return 404 if the community is not found. This prevents the post from being moved to a non-existent community, which would violate the foreign key constraint.

Add an authorization check. Only moderators or the post author should be able to move a post. Check the `community_members` table for the user's role, or check that the authenticated user's ID matches the post's `author_id`.

### Watch Out

The `query_scalar` function is less flexible than `query_as`. It forces you to specify the single column's type explicitly. If you get the type wrong (e.g., `i32` when the column is `TEXT`), the query fails at runtime. Always match the column type from the schema.

Using `fetch_optional` followed by `.ok_or` is a common pattern, but it only works if the handler function returns a `Result` type with a compatible error. The error tuple `(StatusCode, String)` works because `.ok_or` takes a value and wraps it in `Err`, and the `?` operator converts it to the function's error type.

The `mod_log` INSERT is fire-and-forget. If the log insert fails, the original update has already succeeded. In a production system, you might want to wrap both operations in a database transaction using `sqlx::Transaction`. This ensures that either both operations succeed or neither does. The `pool.begin()` method starts a transaction, and you pass the transaction to queries instead of the pool.

There is a subtle issue with the `query_scalar` pattern. The SQL query `SELECT community_id FROM posts WHERE id = $1` returns the community ID as a single string. If the post exists but the `community_id` column is NULL (which should not happen because the schema defines it as `NOT NULL`), `query_scalar` would return `None` even though the post exists. This is because `query_scalar` returns `Option<T>`, and a NULL result is represented as `None`. Since the schema enforces `NOT NULL`, this edge case cannot occur in practice, but it is worth understanding the difference between "row not found" (no row matches the WHERE clause) and "NULL value" (the row exists but the column is NULL).

The move endpoint uses `axum_post` which maps to the POST HTTP method. This is a design choice. Some APIs use PUT or PATCH for updates. The reason POST is used here is simplicity: POST is the most flexible HTTP method and Axum handles it without extra configuration. If you wanted to be more RESTful, you could use `PUT /posts/{id}/move` instead. For FerrisFeed, POST on `/posts/move` is clear enough.

The route path `/posts/move` is registered before any parameterized post routes. In Axum, route order does not matter because routes are matched by method and path separately. The literal path `/posts/move` will never conflict with a parameterized path like `/posts/{id}` because Axum tries exact matches first. If you later add a route like `/posts/{id}`, both work correctly.

Consider what happens when you call `move_post` with an empty `post_id` or `to_community_id`. The `query_scalar` call returns `None` because `SELECT community_id FROM posts WHERE id = ''` matches no rows. The `.ok_or` converts this to a 404, which is a reasonable response. An empty `to_community_id` would cause the UPDATE to set `community_id = ''`, which violates the foreign key constraint if no community with that ID exists. The database returns a foreign key violation error, which the `map_err` converts to a 500. In a more polished implementation, you would check that `to_community_id` references an existing community before running the UPDATE.

---

## Chapter 4.4: Scheduled Posts

### The Goal

By the end of this chapter, you will write three functions in `backend/src/scheduled_post.rs`:

- `schedule`: creates a scheduled post that will publish at a future time.
- `list_scheduled`: lists all pending scheduled posts for the current user.
- `cancel_scheduled`: cancels a scheduled post before it publishes.

Scheduled posts live in the `scheduled_posts` table, separate from the main `posts` table. A background worker (which you will not write in this chapter) would periodically check for scheduled posts whose `scheduled_at` time has arrived, move them to the `posts` table, and mark them as `published`.

### Red Phase - The Failing Test

Open `backend/src/scheduled_post.rs`. Create the file with this skeleton:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Deserialize)]
pub struct SchedulePostRequest {
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub community_id: String,
    pub scheduled_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct ScheduledPostResponse {
    pub id: String,
    pub title: String,
    pub community_id: String,
    pub scheduled_at: DateTime<Utc>,
    pub status: String,
}

pub async fn schedule(
    State(pool): State<PgPool>,
    Json(req): Json<SchedulePostRequest>,
) -> Result<Json<ScheduledPostResponse>, (axum::http::StatusCode, String)> {
    todo!()
}

pub async fn list_scheduled(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<ScheduledPostResponse>>, (axum::http::StatusCode, String)> {
    todo!()
}

pub async fn cancel_scheduled(
    State(pool): State<PgPool>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    todo!()
}
```

Add a unit test:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_schedule_request() {
        let json = r#"{
            "title": "Scheduled Post",
            "body": "This will be posted later",
            "community_id": "community-1",
            "scheduled_at": "2024-12-25T10:00:00Z"
        }"#;
        let req: SchedulePostRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.title, "Scheduled Post");
    }
}
```

Run the test:

```bash
cargo test -p ferrisfeed-backend scheduled_post::tests -- --nocapture
```

Add the module declaration to `main.rs` if needed:

```rust
mod scheduled_post;
```

Build to confirm:

```bash
cargo check -p ferrisfeed-backend
```

The test and skeleton compile. Now implement the three functions.

### Tips and Hints

The `schedule` function is similar to `post::create`, but it inserts into the `scheduled_posts` table instead of `posts`. The query uses `RETURNING` to get back the auto-generated ID and defaults.

For `list_scheduled`, filter by `author_id` and `status = 'pending'`. Order by `scheduled_at ASC` so the soonest-to-publish posts come first.

For `cancel_scheduled`, use `axum::extract::Path` to get the scheduled post ID from the URL. The route is `/posts/scheduled/{id}/cancel`. Run an UPDATE to set `status = 'cancelled'`.

What column alias syntax does PostgreSQL use for custom expressions? The query in `schedule` uses `'pending' as status` to return a literal string as a column.

### Your Turn

Open `backend/src/scheduled_post.rs`. Implement the three functions:

1. `schedule`: INSERT into `scheduled_posts` with the request fields and a placeholder `author_id`. Use `RETURNING` to get back `id, title, community_id, scheduled_at, status`. The status column should be aliased as `'pending' as status` in the query.

2. `list_scheduled`: SELECT from `scheduled_posts` where `author_id` matches the placeholder and `status = 'pending'`. Order by `scheduled_at ASC`. Return the list as JSON.

3. `cancel_scheduled`: Accept the post ID as a path parameter. Run `UPDATE scheduled_posts SET status = 'cancelled' WHERE id = $1`. Return a JSON object `{"status": "ok", "cancelled": true}`.

Run `cargo check -p ferrisfeed-backend` after each function.

### Green Phase - One Solution

Here are the three complete functions:

```rust
pub async fn schedule(
    State(pool): State<PgPool>,
    Json(req): Json<SchedulePostRequest>,
) -> Result<Json<ScheduledPostResponse>, (axum::http::StatusCode, String)> {
    let author_id = "00000000-0000-0000-0000-000000000001".to_string();

    let post = sqlx::query_as::<_, ScheduledPostRow>(
        r#"
        INSERT INTO scheduled_posts (title, body, url, community_id, author_id, scheduled_at)
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id, title, community_id, scheduled_at, 'pending' as status
        "#
    )
    .bind(&req.title)
    .bind(&req.body)
    .bind(&req.url)
    .bind(&req.community_id)
    .bind(&author_id)
    .bind(req.scheduled_at)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(ScheduledPostResponse {
        id: post.id,
        title: post.title,
        community_id: post.community_id,
        scheduled_at: post.scheduled_at,
        status: post.status,
    }))
}

pub async fn list_scheduled(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<ScheduledPostResponse>>, (axum::http::StatusCode, String)> {
    let author_id = "00000000-0000-0000-0000-000000000001".to_string();

    let posts = sqlx::query_as::<_, ScheduledPostRow>(
        r#"
        SELECT id, title, community_id, scheduled_at, status
        FROM scheduled_posts
        WHERE author_id = $1 AND status = 'pending'
        ORDER BY scheduled_at ASC
        "#
    )
    .bind(&author_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(posts.into_iter().map(|p| ScheduledPostResponse {
        id: p.id,
        title: p.title,
        community_id: p.community_id,
        scheduled_at: p.scheduled_at,
        status: p.status,
    }).collect()))
}

pub async fn cancel_scheduled(
    State(pool): State<PgPool>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    sqlx::query(
        r#"UPDATE scheduled_posts SET status = 'cancelled' WHERE id = $1"#
    )
    .bind(&id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok", "cancelled": true})))
}

#[derive(Debug, sqlx::FromRow)]
struct ScheduledPostRow {
    id: String,
    title: String,
    community_id: String,
    scheduled_at: DateTime<Utc>,
    status: String,
}
```

Let me explain each function.

**The `schedule` function:**

The INSERT query is almost identical to `post::create`, but it inserts into `scheduled_posts` instead of `posts`. There are two differences.

First, the query includes an extra bind parameter: `scheduled_at`. This is the `DateTime<Utc>` from the request body. The `chrono` library's `DateTime<Utc>` serializes and deserializes automatically from RFC 3339 formatted strings like `"2024-12-25T10:00:00Z"`.

Second, the `RETURNING` clause includes a literal string column:

```sql
RETURNING id, title, community_id, scheduled_at, 'pending' as status
```

The `'pending' as status` part tells PostgreSQL to return the literal string `'pending'` as a column named `status`. This matches the `status` field in `ScheduledPostRow`. The database default value for the `status` column is `'pending'`, but the `RETURNING` clause must explicitly name it for SQLx's `FromRow` derive to find it.

The placeholder `author_id` uses a fixed UUID `00000000-0000-0000-0000-000000000001` instead of a random one. This keeps the author predictable across calls so the `list_scheduled` function can filter by it. In production, this would be the authenticated user's ID.

**The `list_scheduled` function:**

The SELECT query filters by `author_id` and `status = 'pending'`. It orders by `scheduled_at ASC`, so the post that is scheduled for the earliest future time comes first. This makes the response predictable and useful for display.

The `fetch_all` method returns all matching rows. If there are no scheduled posts, it returns an empty vector. This is the same pattern as `post::list`.

**The `cancel_scheduled` function:**

This function uses `axum::extract::Path<String>` to capture the post ID from the URL. The route in `main.rs` is:

```rust
.route("/posts/scheduled/{id}/cancel", axum_post(scheduled_post::cancel_scheduled))
```

The `{id}` segment in the route matches any path component and passes it to the handler as the `Path` extractor. Axum 0.8 uses curly braces for path parameters, unlike older versions that used colons.

The UPDATE query sets `status` to `'cancelled'`. This is a soft delete: the row stays in the `scheduled_posts` table, but the status change prevents it from being picked up by the publishing worker. The response is a simple JSON object confirming the cancellation.

The `serde_json::json!` macro creates a `serde_json::Value` directly from JSON-like syntax. This is convenient for simple responses where you do not want to define a full struct. The macro accepts the same syntax as regular JSON but with Rust expression interpolation. Here, the values are static strings, so no interpolation is needed.

### Refactor and Try More

Add validation that `scheduled_at` is in the future. Check the scheduled time against `Utc::now()` before inserting:

```rust
if req.scheduled_at <= Utc::now() {
    return Err((StatusCode::BAD_REQUEST, "Scheduled time must be in the future".to_string()));
}
```

This prevents creating scheduled posts that are already past their publication time.

Write a background worker that runs on a timer and publishes pending scheduled posts. The worker queries `scheduled_posts` for rows where `status = 'pending'` and `scheduled_at <= NOW()`. For each matching row, it inserts into the `posts` table and updates the `scheduled_posts` status to `'published'`. The worker runs in a `tokio::spawn` task with a loop and a `tokio::time::sleep` interval.

### Watch Out

The `RETURNING` clause with a literal string (`'pending' as status`) is PostgreSQL-specific. Other databases may not support aliasing in `RETURNING` or may require different syntax. If you ever switch databases, you will need to change this.

The `json!` macro requires the `serde_json` crate to be in scope. It is imported via `use serde_json::json;` or used as `serde_json::json!`. If you use the macro without importing `serde_json`, the compiler gives an error about `json!` not being found.

The fixed `author_id` is a placeholder. If multiple users use the same server, all scheduled posts would share the same author. This is only acceptable for development. In production, you must wire up authentication to get the real user ID from the session.

The `cancel_scheduled` function does not check if the scheduled post exists before updating. If the ID does not exist, the UPDATE affects zero rows, but the function still returns success. Add a check using `sqlx::query_scalar` with `fetch_optional` if you want to return 404 for non-existent scheduled posts.

The `scheduled_at` field is a `DateTime<Utc>` in Rust and a `TIMESTAMPTZ` in PostgreSQL. Both represent an absolute point in time independent of timezone. When the client sends `"scheduled_at": "2024-12-25T10:00:00Z"`, the `Z` suffix indicates UTC time. If the client sends a timezone-aware string like `"2024-12-25T10:00:00+05:00"`, `chrono` converts it to UTC before storing it. If the client sends a naive timestamp without timezone information, serde rejects it as invalid. This means the server always works with UTC internally, which is the correct approach for a web application.

The scheduled post module stores posts in a separate table from live posts. This design has advantages and disadvantages. The advantage is that the main `posts` table stays lean and the listing query does not need to filter out scheduled posts. The disadvantage is that the publishing worker must copy data from one table to another, which is an extra step. An alternative design would store a `scheduled_at` column in the main `posts` table and filter on it during listing. The separate-table approach is used here because it matches how many real-world scheduling systems work: the `scheduled_posts` table acts as a queue, and the `posts` table is the published data.

Think about what happens if the server restarts between when you cancel a scheduled post and when the cancellation query runs. The `cancel_scheduled` handler is synchronous within a single request, so the server restart would occur before or after the request. If the server restarts before the request, the cancellation never happens and the scheduled post remains pending. If the server restarts after the request, the cancellation is already committed. This is safe because each request is a self-contained transaction.

The scheduled post status transitions are: `pending` (default when created), `published` (set by the background worker when the post is moved to `posts`), or `cancelled` (set by the cancel endpoint). A cancelled post stays in the `scheduled_posts` table with its status set to `cancelled`. It is never deleted. This gives an audit trail of all scheduled posts, including ones that were cancelled. If you wanted to purge cancelled posts after a certain time, you would add a periodic cleanup query that deletes rows where `status = 'cancelled' AND created_at < NOW() - INTERVAL '30 days'`.

---

## Chapter 4.5: Writing Unit Tests for Post Types

### The Goal

By the end of this chapter, you will have a comprehensive set of unit tests for the `post`, `post_move`, and `scheduled_post` modules. Unit tests verify serialization and deserialization of request and response types without needing a database. They are fast, run on every `cargo test` invocation, and catch type-level bugs before integration tests can find them.

### Red Phase - The Failing Test

Run the existing unit tests:

```bash
cargo test -p ferrisfeed-backend -- --nocapture
```

You should see output like:

```
running 3 tests
test scheduled_post::tests::test_schedule_request ... ok
test post_move::tests::test_move_request_deserialize ... ok
test post::tests::test_create_post_request_deserialize ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

Now we need to add more tests. The current tests only cover deserialization of request types. We are missing tests for:
- `CreatePostRequest` with missing optional fields.
- `PostResponse` serialization.
- `MovePostRequest` with all fields.
- `SchedulePostRequest` with all fields including a datetime string.
- Edge cases like empty strings and very long titles.

Write these tests. Run them. They should pass because the types are already correctly defined. If any test fails, it reveals a bug in the type definitions that must be fixed before moving on.

### Tips and Hints

What happens when you deserialize JSON that is missing an optional field? The field should be `None`. What happens when you deserialize a field that does not exist in the struct? serde ignores unknown fields by default. What happens if `body` is absent from the JSON? It should be `None` because the Rust type is `Option<String>`.

Test edge cases:
- A post request with only `title` and `community_id` (no body, no url).
- A post request with all fields including `url`.
- A post request with an empty string title.
- Serialize a `PostResponse` and check that all fields are present in the JSON output.

### Your Turn

Open `backend/src/post.rs`. Add these tests to the existing `#[cfg(test)] mod tests` block:

```rust
#[test]
fn test_create_post_request_minimal() {
    let json = r#"{"title": "Test Post", "community_id": "550e8400-e29b-41d4-a716-446655440000"}"#;
    let req: CreatePostRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.title, "Test Post");
    assert_eq!(req.body, None);
    assert_eq!(req.url, None);
}

#[test]
fn test_create_post_request_with_url() {
    let json = r#"{"title": "Link Post", "url": "https://example.com", "community_id": "comm-1"}"#;
    let req: CreatePostRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.title, "Link Post");
    assert_eq!(req.url, Some("https://example.com".to_string()));
    assert_eq!(req.body, None);
}
```

Open `backend/src/post_move.rs`. Add this test:

```rust
#[test]
fn test_move_response_serialize() {
    let resp = MovePostResponse {
        post_id: "post-1".to_string(),
        from_community_id: "comm-a".to_string(),
        to_community_id: "comm-b".to_string(),
        moved: true,
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("\"moved\":true"));
    assert!(json.contains("\"post_id\":\"post-1\""));
}
```

Open `backend/src/scheduled_post.rs`. Add these tests:

```rust
#[test]
fn test_schedule_request_with_body_and_url() {
    let json = r#"{
        "title": "Full Post",
        "body": "Body text",
        "url": "https://example.com",
        "community_id": "comm-1",
        "scheduled_at": "2024-12-25T10:00:00Z"
    }"#;
    let req: SchedulePostRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.title, "Full Post");
    assert_eq!(req.body, Some("Body text".to_string()));
    assert_eq!(req.url, Some("https://example.com".to_string()));
}

#[test]
fn test_scheduled_response_serialize() {
    let resp = ScheduledPostResponse {
        id: "sched-1".to_string(),
        title: "Scheduled".to_string(),
        community_id: "comm-1".to_string(),
        scheduled_at: Utc::now(),
        status: "pending".to_string(),
    };
    let json = serde_json::to_string(&resp).unwrap();
    assert!(json.contains("\"status\":\"pending\""));
}
```

Run all tests:

```bash
cargo test -p ferrisfeed-backend -- --nocapture
```

All tests should pass. If they do not, the issue is likely a missing derive macro or a field type mismatch.

### Green Phase - One Solution

Let me walk through each test and explain what it verifies.

**`test_create_post_request_minimal`:**

```rust
let json = r#"{"title": "Test Post", "community_id": "550e8400-e29b-41d4-a716-446655440000"}"#;
let req: CreatePostRequest = serde_json::from_str(json).unwrap();
assert_eq!(req.title, "Test Post");
assert_eq!(req.body, None);
assert_eq!(req.url, None);
```

This test verifies that the `CreatePostRequest` struct can be deserialized from JSON that contains only the required fields. The `body` and `url` fields are `Option<String>`, and serde sets them to `None` when they are absent from the JSON. The test asserts that they are indeed `None` after deserialization.

Why is this important? If you accidentally made `body` a `String` instead of `Option<String>`, this test would fail with a deserialization error because serde cannot deserialize a missing field into a non-optional type. The error message would say something like "missing field `body`". This catches the bug immediately at the type level, before you run any integration tests or start the server.

The test also acts as documentation. Anyone reading this test learns that `body` and `url` are optional fields in the API. The test shows the minimal valid JSON for creating a post: just a `title` and `community_id`. This is useful for frontend developers who need to know what to send to the endpoint.

**`test_create_post_request_with_url`:**

```rust
let json = r#"{"title": "Link Post", "url": "https://example.com", "community_id": "comm-1"}"#;
let req: CreatePostRequest = serde_json::from_str(json).unwrap();
assert_eq!(req.title, "Link Post");
assert_eq!(req.url, Some("https://example.com".to_string()));
assert_eq!(req.body, None);
```

This test is the complement of the minimal test. It includes `url` but not `body`. It verifies that `url` is `Some(...)` and `body` is `None`. If the struct fields were swapped or if the deserialization was case-sensitive, this test would catch the problem.

Notice that the `community_id` value changed from a UUID to a simple string `"comm-1"`. This demonstrates that the field accepts any string, not just UUIDs. The database schema uses TEXT for the primary key, so any string is valid as long as it matches a community ID in the database.

**`test_move_response_serialize`:**

```rust
let resp = MovePostResponse {
    post_id: "post-1".to_string(),
    from_community_id: "comm-a".to_string(),
    to_community_id: "comm-b".to_string(),
    moved: true,
};
let json = serde_json::to_string(&resp).unwrap();
assert!(json.contains("\"moved\":true"));
assert!(json.contains("\"post_id\":\"post-1\""));
```

This test creates a `MovePostResponse` struct manually and serializes it to JSON using `serde_json::to_string`. It then checks that the JSON string contains the expected key-value pairs. The `contains` assertion is a simple substring check: it verifies that `"moved":true` appears in the output.

This test catches bugs where a field is missing from the `Serialize` derive, or where the field name in the JSON does not match the Rust field name. By default, serde uses the exact field name from the struct. If you rename a field later, this test fails and reminds you to update any code that depends on the old name.

The `contains` assertion is deliberately loose. It does not check the entire JSON structure, only that certain substrings are present. This means the test is resilient to changes in field order or whitespace formatting. The tradeoff is that the test might pass even if the JSON is malformed in ways that do not affect the checked substrings. For example, if the serialization produced `{"moved":true` without a closing brace, the test would still pass because the substring `"moved":true` is present. In practice, `serde_json::to_string` always produces valid JSON, so this edge case never occurs.

**`test_schedule_request_with_body_and_url`:**

This test deserializes a `SchedulePostRequest` that includes all optional fields. It verifies that `body`, `url`, and `scheduled_at` are correctly parsed. The `scheduled_at` field is a `DateTime<Utc>`, and the test uses an RFC 3339 formatted string, which is the standard JSON representation for timestamps in most APIs.

The RFC 3339 format is `YYYY-MM-DDTHH:MM:SSZ` for UTC times. The `T` separates the date from the time. The `Z` indicates UTC. Without the `Z`, serde would accept the string but interpret it as a naive timestamp, which conflicts with the `DateTime<Utc>` type and causes a deserialization error. All test timestamps use the `Z` suffix to avoid this.

**`test_scheduled_response_serialize`:**

This test serializes a `ScheduledPostResponse` and checks that the `status` field appears in the output. The status is always returned as part of a scheduled post response, and the test verifies that it is not accidentally omitted from serialization.

### Refactor and Try More

Add a test for deserializing invalid JSON:

```rust
#[test]
fn test_create_post_request_invalid_json() {
    let json = r#"{"title": "Test"}"#; // missing community_id
    let result: Result<CreatePostRequest, _> = serde_json::from_str(json);
    assert!(result.is_err());
}
```

This test verifies that deserialization fails when a required field is missing. The `community_id` field is not optional, so omitting it should produce a deserialization error. If someone accidentally adds `#[serde(default)]` to the struct, this test catches it.

Add a test for deserialization with extra unknown fields:

```rust
#[test]
fn test_create_post_request_extra_fields() {
    let json = r#"{
        "title": "Test",
        "community_id": "comm-1",
        "unknown_field": "should be ignored"
    }"#;
    let req: CreatePostRequest = serde_json::from_str(json).unwrap();
    assert_eq!(req.title, "Test");
}
```

By default, serde ignores unknown fields. This test documents that behavior. If you add `#[serde(deny_unknown_fields)]` to the struct later, this test fails because unknown fields become an error.

### Watch Out

Unit tests run without a database. They test only the Rust types and their serde implementations. If a test passes in unit tests but fails in integration tests, the problem is likely in the database interaction, not in the type definitions.

The `#[cfg(test)]` attribute is a conditional compilation flag. It tells the compiler to include the annotated module only when running `cargo test`. This means the test code is completely absent from release builds. There is no runtime overhead from test code in production.

Tests in the same module can share helper functions. You can define a helper function inside the `#[cfg(test)] mod tests` block that creates a sample `CreatePostRequest` or `PostResponse` to avoid repeating code across tests.

The `use super::*;` import at the top of each test module pulls in all public and private items from the parent module. This is why the tests can access `PostRow` even though it is not `pub`. The `use super::*` statement imports it into the test module's scope.

---

## Chapter 4.6: Writing Integration Tests for Post CRUD

### The Goal

By the end of this chapter, you will write integration tests that exercise the full HTTP stack for posts. These tests start a real server, connect to a real database, send HTTP requests, and verify the responses. They cover the happy path (create, list, move, schedule, cancel) and the error paths (non-existent post, duplicate move, invalid input).

### Red Phase - The Failing Test

Set up the integration test infrastructure. Create the file `backend/tests/post_integration.rs`:

```rust
use std::net::TcpListener;
use tokio::net::TcpListener as TokioListener;
use axum::Router;
use sqlx::PgPool;
use serde_json::{json, Value};

// This will fail to compile because we haven't defined helpers yet
async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    todo!()
}
```

Run the test suite:

```bash
cargo test -p ferrisfeed-backend --test post_integration -- --nocapture
```

The test will fail because:
1. The function uses `todo!()`.
2. The test file might not be discovered by Cargo if the `tests/` directory does not have a `common` module.

Let me show you the complete setup you need.

First, create `backend/tests/common/mod.rs` if it does not already exist from Part 3:

```rust
use sqlx::PgPool;
use axum::Router;
use std::net::TcpListener;

pub async fn setup_test_server() -> (String, Router) {
    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL must be set for integration tests");

    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to test database");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    let app = create_test_app(pool);

    let listener = TcpListener::bind("127.0.0.1:0")
        .expect("Failed to bind to random port");
    let addr = listener.local_addr().unwrap();

    (format!("http://{}", addr), app)
}
```

This function connects to the database, runs migrations, creates the app, and binds to a random port. The `create_test_app` function needs to be defined somewhere accessible. If Part 3 defined `ferrisfeed_backend::create_app` in `lib.rs`, use that. If not, define it now in `backend/src/lib.rs`.

Now write the actual integration test file.

### Tips and Hints

What does a create post request look like? What fields are required? How do you verify that a post was created successfully? What does the list endpoint return after creating a post? How do you test the move endpoint? How do you test the schedule endpoint?

The integration tests should follow this sequence:

1. Create a community (posts need a valid `community_id`).
2. Create a post in that community.
3. List posts and verify the new post appears.
4. Move the post to a different community.
5. List posts again and verify the community changed.
6. Schedule a post and verify it appears in the scheduled list.
7. Cancel the scheduled post and verify the status.

Each test should be independent. Use unique names with timestamps to avoid collisions.

### Your Turn

Write the integration tests in `backend/tests/post_integration.rs`. Here is the structure you should aim for:

```rust
#[tokio::test]
async fn test_create_and_list_posts() {
    // 1. Start server.
    // 2. Create a community (needed for the foreign key).
    // 3. Create a post in that community.
    // 4. List posts.
    // 5. Verify the created post is in the list.
    // 6. Assert the response fields match the input.
}

#[tokio::test]
async fn test_move_post_between_communities() {
    // 1. Start server.
    // 2. Create two communities.
    // 3. Create a post in the first community.
    // 4. Move the post to the second community.
    // 5. Verify the move response shows the from/to communities.
    // 6. List posts and verify the post's community_id changed.
}

#[tokio::test]
async fn test_move_nonexistent_post() {
    // 1. Start server.
    // 2. Attempt to move a non-existent post.
    // 3. Verify 404 response.
}

#[tokio::test]
async fn test_schedule_and_list_scheduled() {
    // 1. Start server.
    // 2. Create a community.
    // 3. Schedule a post for a future time.
    // 4. List scheduled posts.
    // 5. Verify the scheduled post appears with status 'pending'.
}

#[tokio::test]
async fn test_cancel_scheduled_post() {
    // 1. Start server.
    // 2. Create a community.
    // 3. Schedule a post.
    // 4. Cancel the scheduled post.
    // 5. Verify the scheduled post no longer appears in the pending list.
}
```

Run the tests:

```bash
DATABASE_URL="postgres://localhost/pyfedi" cargo test -p ferrisfeed-backend --test post_integration -- --nocapture
```

Debug any failures by reading the error output and adjusting the responses.

### Green Phase - One Solution

Here is the complete `backend/tests/post_integration.rs` file:

```rust
use std::net::TcpListener;
use tokio::net::TcpListener as TokioListener;
use axum::Router;
use sqlx::PgPool;
use serde_json::{json, Value};

mod common;

/// Creates a test application with post-related routes.
fn create_test_app(pool: PgPool) -> Router {
    use axum::routing::{get, post as axum_post};
    use ferrisfeed_backend::post;
    use ferrisfeed_backend::post_move;
    use ferrisfeed_backend::scheduled_post;

    Router::new()
        .route("/api/posts", get(post::list))
        .route("/api/posts", axum_post(post::create))
        .route("/api/posts/move", axum_post(post_move::move_post))
        .route("/api/posts/schedule", axum_post(scheduled_post::schedule))
        .route("/api/posts/scheduled", get(scheduled_post::list_scheduled))
        .route("/api/posts/scheduled/{id}/cancel", axum_post(scheduled_post::cancel_scheduled))
        .route("/api/communities", axum_post(ferrisfeed_backend::community::create))
        .with_state(pool)
}

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .expect("DATABASE_URL must be set for integration tests");

    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to test database");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    let app = create_test_app(pool);

    let listener = TokioListener::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind");
    let addr = listener.local_addr().unwrap();
    let server_url = format!("http://{}", addr);

    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    (server_url, handle)
}

async fn create_test_community(client: &reqwest::Client, base_url: &str, name: &str) -> String {
    let resp = client
        .post(format!("{}/api/communities", base_url))
        .json(&json!({
            "name": name,
            "title": name,
            "description": "Test community for integration tests"
        }))
        .send()
        .await
        .expect("Failed to create community");

    assert!(resp.status().is_success(), "Community creation failed: {}", resp.status());
    let body: Value = resp.json().await.unwrap();
    body["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn test_create_and_list_posts() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Create a community first
    let community_id = create_test_community(&client, &server_url, "post-test-community").await;

    // Create a post
    let create_resp = client
        .post(format!("{}/api/posts", server_url))
        .json(&json!({
            "title": "Test Post Title",
            "body": "This is the post body.",
            "url": "https://example.com",
            "community_id": community_id
        }))
        .send()
        .await
        .expect("Failed to create post");

    assert!(create_resp.status().is_success(), "Create post failed: {}", create_resp.status());
    let created: Value = create_resp.json().await.unwrap();
    assert_eq!(created["title"], "Test Post Title");
    assert_eq!(created["body"], "This is the post body.");
    assert_eq!(created["url"], "https://example.com");
    assert!(created["id"].as_str().unwrap().len() > 0);
    assert!(created["created_at"].as_str().unwrap().len() > 0);

    // List posts
    let list_resp = client
        .get(format!("{}/api/posts", server_url))
        .send()
        .await
        .expect("Failed to list posts");

    assert!(list_resp.status().is_success());
    let posts: Vec<Value> = list_resp.json().await.unwrap();
    assert!(posts.len() >= 1);

    let found = posts.iter().find(|p| p["title"] == "Test Post Title");
    assert!(found.is_some(), "Created post should appear in the list");
}

#[tokio::test]
async fn test_move_post_between_communities() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Create two communities
    let comm_a = create_test_community(&client, &server_url, "move-from-community").await;
    let comm_b = create_test_community(&client, &server_url, "move-to-community").await;

    // Create a post in the first community
    let create_resp = client
        .post(format!("{}/api/posts", server_url))
        .json(&json!({
            "title": "Post to Move",
            "body": "This post will be moved",
            "community_id": comm_a
        }))
        .send()
        .await
        .expect("Failed to create post");

    let created: Value = create_resp.json().await.unwrap();
    let post_id = created["id"].as_str().unwrap().to_string();

    // Move the post
    let move_resp = client
        .post(format!("{}/api/posts/move", server_url))
        .json(&json!({
            "post_id": post_id,
            "to_community_id": comm_b
        }))
        .send()
        .await
        .expect("Failed to move post");

    assert!(move_resp.status().is_success());
    let move_body: Value = move_resp.json().await.unwrap();
    assert_eq!(move_body["moved"], true);
    assert_eq!(move_body["from_community_id"], comm_a);
    assert_eq!(move_body["to_community_id"], comm_b);

    // Verify the post's community changed in the list
    let list_resp = client
        .get(format!("{}/api/posts", server_url))
        .send()
        .await
        .unwrap();
    let posts: Vec<Value> = list_resp.json().await.unwrap();
    let moved_post = posts.iter().find(|p| p["id"] == post_id).unwrap();
    assert_eq!(moved_post["community_id"], comm_b);
}

#[tokio::test]
async fn test_move_nonexistent_post() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{}/api/posts/move", server_url))
        .json(&json!({
            "post_id": "nonexistent-id",
            "to_community_id": "some-community-id"
        }))
        .send()
        .await
        .expect("Request failed");

    assert_eq!(resp.status(), 404);
}

#[tokio::test]
async fn test_move_same_community() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "same-comm-test").await;

    let create_resp = client
        .post(format!("{}/api/posts", server_url))
        .json(&json!({
            "title": "Stay Put",
            "body": "This post stays in the same community",
            "community_id": community_id
        }))
        .send()
        .await
        .unwrap();

    let created: Value = create_resp.json().await.unwrap();
    let post_id = created["id"].as_str().unwrap().to_string();

    // Try moving to the same community
    let move_resp = client
        .post(format!("{}/api/posts/move", server_url))
        .json(&json!({
            "post_id": post_id,
            "to_community_id": community_id
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(move_resp.status(), 400);
}

#[tokio::test]
async fn test_schedule_and_cancel_post() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let community_id = create_test_community(&client, &server_url, "schedule-test").await;

    // Schedule a post for the future
    let schedule_resp = client
        .post(format!("{}/api/posts/schedule", server_url))
        .json(&json!({
            "title": "Future Post",
            "body": "This will be published later",
            "community_id": community_id,
            "scheduled_at": "2099-01-01T00:00:00Z"
        }))
        .send()
        .await
        .expect("Failed to schedule post");

    assert!(schedule_resp.status().is_success());
    let scheduled: Value = schedule_resp.json().await.unwrap();
    assert_eq!(scheduled["status"], "pending");
    let scheduled_id = scheduled["id"].as_str().unwrap().to_string();

    // List scheduled posts
    let list_resp = client
        .get(format!("{}/api/posts/scheduled", server_url))
        .send()
        .await
        .unwrap();

    assert!(list_resp.status().is_success());
    let scheduled_list: Vec<Value> = list_resp.json().await.unwrap();
    let found = scheduled_list.iter().find(|p| p["id"] == scheduled_id);
    assert!(found.is_some(), "Scheduled post should appear in the list");

    // Cancel the scheduled post
    let cancel_resp = client
        .post(format!("{}/api/posts/scheduled/{}/cancel", server_url, scheduled_id))
        .send()
        .await
        .unwrap();

    assert!(cancel_resp.status().is_success());
    let cancel_body: Value = cancel_resp.json().await.unwrap();
    assert_eq!(cancel_body["cancelled"], true);

    // Verify it no longer appears in the pending list
    let list_resp2 = client
        .get(format!("{}/api/posts/scheduled", server_url))
        .send()
        .await
        .unwrap();
    let scheduled_list2: Vec<Value> = list_resp2.json().await.unwrap();
    let still_found = scheduled_list2.iter().find(|p| p["id"] == scheduled_id);
    assert!(still_found.is_none(), "Cancelled post should no longer appear in pending list");
}
```

Let me explain each test.

**The `start_server` function:**

This function replaces the one we tried to write in the Red Phase. It does everything `common::setup_test_server` does, but it is self-contained in the test file. This avoids needing a shared library function for the post routes.

The function connects to the database using `DATABASE_URL`, runs migrations, builds the app with `create_test_app`, binds to a random port, spawns the server in a background task, and returns the base URL and a join handle.

**The `create_test_community` helper:**

```rust
async fn create_test_community(client: &reqwest::Client, base_url: &str, name: &str) -> String {
    // ...
    body["id"].as_str().unwrap().to_string()
}
```

This helper creates a community and returns its ID. Many integration tests need a community ID because posts require a valid `community_id` foreign key. Using a helper reduces duplication. The `name` parameter lets each test use a unique community name, avoiding conflicts.

**The `test_create_and_list_posts` test:**

This test covers the fundamental create-then-list flow. It creates a community, creates a post with title, body, URL, and community ID, then lists posts and verifies the created post appears.

The test checks that:
- The create response has a success status code.
- The create response body contains the correct title, body, and URL.
- The create response body has a non-empty `id` and `created_at`.
- The list response contains at least one post.
- The list response includes the post we just created.

**The `test_move_post_between_communities` test:**

This test creates two communities and a post in the first community. It then moves the post to the second community and verifies:
- The move response has `moved: true`.
- The `from_community_id` matches the original community.
- The `to_community_id` matches the target community.
- After the move, listing posts shows the post's `community_id` has changed.

**The `test_move_nonexistent_post` test:**

This test sends a move request for a post ID that does not exist. It asserts that the server returns HTTP 404. This verifies the error-handling path in the `move_post` function.

**The `test_move_same_community` test:**

This test attempts to move a post to the community it is already in. It asserts that the server returns HTTP 400 Bad Request. This verifies the "Already in that community" guard clause.

**The `test_schedule_and_cancel_post` test:**

This test exercises the full scheduled post lifecycle. It creates a community, schedules a post for a far-future date (year 2099), lists scheduled posts, cancels the scheduled post, and verifies it no longer appears in the pending list. This tests three endpoints in sequence: schedule, list, and cancel.

### Refactor and Try More

Add a test that creates a community, a post, and then deletes the community. Since the `posts` table has `ON DELETE CASCADE`, all posts in that community should be automatically deleted. Verify that listing posts no longer shows the deleted community's posts.

Add a test that schedules a post with a past `scheduled_at` time. If you added validation in Chapter 4.4, this test asserts a 400 response. If you did not add validation, it asserts that the post is created and immediately ready for publishing.

Add a test that creates 60 posts and verifies the list endpoint only returns 50 (the default limit). This tests the `LIMIT 50` clause in the list query. You can use a loop in the test:

```rust
for i in 0..60 {
    client
        .post(format!("{}/api/posts", server_url))
        .json(&json!({
            "title": format!("Bulk Post {}", i),
            "community_id": community_id
        }))
        .send()
        .await
        .unwrap();
}

let list_resp = client
    .get(format!("{}/api/posts", server_url))
    .send()
    .await
    .unwrap();

let posts: Vec<Value> = list_resp.json().await.unwrap();
assert_eq!(posts.len(), 50);
```

This test verifies that the list endpoint respects the `LIMIT 50` clause. Without it, a future refactor might accidentally remove the limit, and the endpoint would return all posts instead of only 50.

Add a test that creates a post with empty title and verifies the database accepts it. The `posts` table defines `title VARCHAR(500) NOT NULL`, so an empty string is technically allowed. If you want to reject empty titles, add validation in the handler and test the 400 response.

Add a negative test for the move endpoint: try moving a post with an empty `to_community_id` or an invalid UUID format. The database enforces only that the `community_id` matches an existing community via the foreign key constraint. An invalid UUID is still a valid TEXT string, so the database accepts it. The move fails because no community with that ID exists, and the UPDATE produces a foreign key violation. The handler converts this to a 500 error. A better implementation would check the community exists first and return 404 if it does not.

Add a concurrency test: send multiple move requests for the same post simultaneously and verify that only one succeeds (the first one to run) or that the final state matches one of the requests. This tests how the handler behaves under concurrent access. PostgreSQL handles this correctly because each UPDATE is atomic. The second UPDATE reads the new `community_id` and either succeeds or fails based on the check.

### Watch Out

Integration tests require a running PostgreSQL database. The `DATABASE_URL` environment variable must point to a valid database. If the database is not running or the URL is wrong, every test fails with a connection error.

The post create endpoint uses a placeholder `author_id` that changes on every call. This means the created post's `author_id` is unpredictable. If you want to assert on the `author_id` in integration tests, you need to change the placeholder to a fixed value (like `scheduled_post.rs` does with `00000000-0000-0000-0000-000000000001`). For now, the integration tests do not check `author_id`, so the random placeholder does not cause issues.

The `create_test_community` helper uses unique names by taking a `name` parameter. If two tests accidentally use the same name, the second one fails because the `communities.name` column has a UNIQUE constraint. Always use distinct names per test to avoid this.

The `_handle` variable in each test is the `JoinHandle` for the spawned server task. It is intentionally unused (prefixed with `_`). When the test ends, the `JoinHandle` is dropped, but the server task continues running until the tokio runtime shuts down. This is fine for tests because tokio aborts all tasks when the runtime drops.

Running all integration tests in parallel can cause database conflicts if tests share data. Each test in this suite creates its own data with unique names, so parallel execution is safe. If you add tests that query the same data, add `#[serial_test::serial]` or use a test database that is recreated for each run.

There is an important detail about how the `start_server` function uses `TokioListener` instead of `std::net::TcpListener`. The `axum::serve` function in Axum 0.8 accepts a `tokio::net::TcpListener`, not a `std::net::TcpListener`. This is different from Axum 0.7, which used `std::net::TcpListener`. If you use the standard library listener, the code will not compile because `axum::serve` expects `tokio::net::TcpListener`. The `bind("127.0.0.1:0")` call on `TokioListener` returns a `tokio::io::Result`, which is compatible with `?` in async functions.

The test `test_schedule_and_cancel_post` uses the year 2099 for the scheduled time. This ensures the post is always in the future regardless of when you run the tests. If you used a closer date like next week, the test could fail if the `scheduled_at` time passes between runs. Using a far-future date avoids this problem entirely.

One pattern that appears in every integration test is the sequence: start server, create community, perform action, assert. The community creation step is a dependency of the post tests. If the community creation endpoint is broken, every post test fails. This is a sign of tight coupling between features. In a large test suite, you might mock the community creation or seed the database directly. For FerrisFeed, the coupling is acceptable because communities and posts are inherently linked.

The `serde_json::Value` type is used to parse responses in integration tests. This type is flexible and avoids the need to import response structs from the backend crate. However, it means field access is done through string indexing like `body["title"]`, which returns an `Option<&Value>`. If the field does not exist, the test panics with a message about indexing into `Value::Null`. To avoid this, you can use `.get("title")` which returns `Option<&Value>` and allows more graceful error handling. The integration tests in this chapter use direct indexing with `body["title"]` for brevity, under the assumption that the field always exists when the response is successful.

The `cargo test --test post_integration` command runs only the tests in `backend/tests/post_integration.rs`. If you have other integration test files (like `community_integration.rs` from Part 3), they are not run with this command. To run all integration tests, use `cargo test --tests` (note the plural), which runs all files in the `tests/` directory.

---

## Summary

Part 4 covered the complete post system in FerrisFeed. You built six HTTP endpoints across three modules and wrote both unit tests and integration tests.

**Chapter 4.1: Creating posts.** You wrote the `create` function that accepts a JSON body with `title`, `body`, `url`, and `community_id`, inserts a row into the `posts` table, and returns the created post with a generated ID and timestamp. You used `INSERT ... RETURNING` to get back the auto-generated values and `query_as` with `fetch_one` to map the result to a struct.

**Chapter 4.2: Listing posts.** You wrote the `list` function that runs a SELECT query ordered by `created_at DESC` with a `LIMIT 50`. You used `fetch_all` to get all matching rows and mapped them from `PostRow` to `PostResponse` using `into_iter().map().collect()`.

**Chapter 4.3: Moving posts between communities.** You wrote the `move_post` function that checks the post exists, validates the target community is different, runs an UPDATE, and logs the move in the `mod_log` table. You used `query_scalar` with `fetch_optional` and the `.ok_or` pattern for not-found errors.

**Chapter 4.4: Scheduled posts.** You wrote three functions: `schedule` to insert a future-dated post, `list_scheduled` to show pending scheduled posts, and `cancel_scheduled` to cancel a scheduled post. You used the `'pending' as status` literal in the RETURNING clause and the `serde_json::json!` macro for simple response bodies.

**Chapter 4.5: Unit tests for post types.** You expanded the unit tests to cover request deserialization with optional fields, response serialization, and edge cases. You verified that optional fields default to `None` when absent from JSON and that all fields serialize correctly to JSON.

**Chapter 4.6: Integration tests for post CRUD.** You wrote integration tests that start a real server, create communities, create and list posts, move posts between communities, schedule and cancel posts, and verify error responses. You used `reqwest` to send HTTP requests and `serde_json::Value` to parse JSON responses.

**Key concepts covered:** `INSERT ... RETURNING` for auto-generated values, `query_as` with `FromRow` for typed query results, `query_scalar` for single-column queries, `fetch_one` vs `fetch_optional` vs `fetch_all` for different row-count expectations, `into_iter().map().collect()` for converting between row and response types, placeholder author IDs for pre-authentication development, the mod_log pattern for audit trails, scheduled posts with status tracking, integration test infrastructure with random port binding and background server tasks.

---

## Last 500 Words

The `test_move_same_community` test verifies that attempting to move a post to the community it is already in returns HTTP 400. This edge case prevents silent no-ops. The `move_post` function checks `from_community_id == req.to_community_id` and returns early with an error. Without this check, the UPDATE would run but change nothing, and the client would get a success response with no indication that nothing happened.

The `test_schedule_and_cancel_post` test exercises a three-step lifecycle: create a scheduled post, list pending scheduled posts, cancel the scheduled post, and verify it disappears from the pending list. This test covers both the `schedule` and `cancel_scheduled` handlers, plus the `list_scheduled` handler. It demonstrates how scheduled posts maintain a `status` field that transitions from `pending` to `cancelled`. In a production system, a background worker would transition `pending` posts to `published` when their `scheduled_at` time arrives.

Each integration test creates its own community with a unique name. The communities are created using the live POST `/api/communities` endpoint, which means the tests depend on the community module working correctly. This is intentional: integration tests should test the system as a whole, not individual components in isolation. If the community creation endpoint breaks, the post integration tests will fail, alerting you to a regression in the community module.

The integration tests use `serde_json::Value` for response parsing instead of the typed structs. This avoids coupling the tests to specific Rust struct definitions. If you add or remove fields from `PostResponse`, the integration tests still compile. They only fail if the actual JSON output changes in a way that breaks the assertions. This makes the tests more robust to refactoring.

The tests do not clean up after themselves. After running the integration test suite, your database will have rows in the `communities`, `posts`, `scheduled_posts`, and `mod_log` tables that were created during testing. For a development database, this is acceptable. For production, never run integration tests that mutate a real database.

By this point, you have written unit tests that verify your Rust types are correct and integration tests that verify your endpoints work end-to-end. These two layers of testing catch different kinds of bugs. Unit tests catch type-level bugs (wrong field types, missing derives, incorrect option handling). Integration tests catch logic-level bugs (wrong query, incorrect status codes, missing error handling). Running both layers before deploying gives you confidence that your post system works correctly.

In Part 5, you will build on the post system by adding voting and comments. The patterns you have learned in this part -- foreign key relationships, multi-step operations with validation, scheduling, and comprehensive testing -- apply directly to those features. The post is the central entity in FerrisFeed. Everything else -- votes, comments, reactions, polls, favorites -- references a post. Getting the post module right was the critical step. Now that it is done, the remaining features build on a solid foundation.
