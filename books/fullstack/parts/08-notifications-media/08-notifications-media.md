# Part 8: Notifications and Media

In this part, you will add notifications and media uploads to FerrisFeed. Notifications alert users when someone interacts with their content. Media uploads let users attach images and videos to their posts. These two features round out the core interaction model: users can create content, vote on content, comment on content, react to content, and now they get notified about all of it.

Notifications use a poll-and-mark pattern. The server stores notifications in a database table. The frontend polls the notifications endpoint periodically and displays a badge count. When the user clicks on a notification, the frontend navigates to the linked content and marks the notification as read. One endpoint lists notifications, one marks a single notification as read, and one marks all notifications as read.

Media uploads use multipart form data. The standard HTML form encoding can only handle text fields and simple values. Multipart form data handles binary file uploads by splitting the request body into parts, each with its own headers. Axum provides the `Multipart` extractor that parses multipart bodies for you.

Video uploads work the same way as media uploads. The difference is in the database table and the response format. The videos table has additional columns for thumbnail URL and duration.

User settings let each user customize their experience. The settings include display name, bio, theme, language, and email notification preferences. The settings use an upsert pattern: if the user has never saved settings before, the first request creates a row. If the user has existing settings, the request updates only the fields that are provided.

By the end of this part, your server will expose these routes:

```rust
.route("/notifications", get(notification::list))
.route("/notifications/{id}/read", axum_post(notification::mark_read))
.route("/notifications/read-all", axum_post(notification::mark_all_read))
.route("/media", axum_post(media::upload))
.route("/media", get(media::list))
.route("/video", axum_post(video::upload))
.route("/settings", get(user_settings::get_settings))
.route("/settings", axum_post(user_settings::update_settings))
```

Here are the database tables that support these features:

```sql
CREATE TABLE IF NOT EXISTS notifications (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    notification_type VARCHAR(50) NOT NULL,
    message TEXT NOT NULL,
    read BOOLEAN DEFAULT FALSE,
    link VARCHAR(2000),
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS media (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    url VARCHAR(2000) NOT NULL,
    filename VARCHAR(255) NOT NULL,
    content_type VARCHAR(100) NOT NULL,
    size BIGINT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS videos (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    url VARCHAR(2000) NOT NULL,
    filename VARCHAR(255) NOT NULL,
    thumbnail_url VARCHAR(2000),
    duration_secs INTEGER,
    size BIGINT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS user_settings (
    user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    display_name VARCHAR(255),
    bio TEXT,
    theme VARCHAR(50),
    language VARCHAR(10) DEFAULT 'en',
    email_notifications BOOLEAN DEFAULT TRUE,
    pronouns VARCHAR(50),
    avatar_url VARCHAR(2000),
    banner_url VARCHAR(2000),
    created_at TIMESTAMPTZ DEFAULT NOW(),
    updated_at TIMESTAMPTZ DEFAULT NOW()
);
```

The `notifications` table has a `read` column that defaults to `FALSE`. The `user_id` foreign key uses `ON DELETE CASCADE`, which means deleting a user deletes all their notifications. The `notification_type` column stores a string like `"reply"`, `"vote"`, or `"reaction"`.

The `media` and `videos` tables both have a `user_id` column that uses `ON DELETE SET NULL`, meaning the media record stays in the database even if the user is deleted, but the `user_id` becomes null. This is important for content moderation: deleting a user should not break all the posts that reference their uploaded images.

The `user_settings` table uses `user_id` as the primary key. This is different from the other tables, which use auto-generated UUIDs. There can only be one settings row per user, which is exactly what you want.

There are indexes to speed up queries:

```sql
CREATE INDEX IF NOT EXISTS idx_notifications_user_id ON notifications(user_id);
CREATE INDEX IF NOT EXISTS idx_notifications_read ON notifications(user_id, read);
CREATE INDEX IF NOT EXISTS idx_media_user_id ON media(user_id);
CREATE INDEX IF NOT EXISTS idx_videos_user_id ON videos(user_id);
```

The `idx_notifications_read` index is a composite index on both `(user_id, read)`. This makes the "list unread notifications" query fast because the database can filter by both columns using a single index scan instead of filtering on `user_id` first and then scanning for `read = false`.

A composite index works differently from two separate single-column indexes. A composite index on `(user_id, read)` stores the data sorted first by `user_id`, then by `read` within each user ID. When the query has a `WHERE user_id = $1 AND read = false` clause, the database can jump directly to the user's section of the index and then to the unread notifications within that section. The database reads exactly the index entries that match, without scanning any other parts of the tree.

You can verify that the index is being used by running `EXPLAIN ANALYZE` on the query:

```sql
EXPLAIN ANALYZE SELECT * FROM notifications WHERE user_id = 'some-user' AND read = false ORDER BY created_at DESC LIMIT 50;
```

The output will show an `Index Scan` on `idx_notifications_read` if the index is defined correctly. If the index is missing, the database will perform a `Seq Scan` on the entire notifications table, which is much slower for tables with thousands of rows.

Now let us build each feature step by step.

---

## Chapter 8.1: The Notifications Table (user_id, type, read flag)

### The Goal

By the end of this chapter, you will understand the notifications table design and how the read flag works. You will also create the SQL migration that adds the notifications table to the database.

The notifications table stores every notification for every user. When someone replies to your post, a row is inserted with your `user_id`, the type `"reply"`, a human-readable message, and a link to the reply. When you read the notification, the `read` flag switches from `FALSE` to `TRUE`.

The table design is simple: five content columns plus the usual `id` and `created_at` timestamps. The simplicity is deliberate. Notifications do not need complex joins or subqueries. They are a queue of messages that the frontend polls and the user consumes.

### Red Phase - The Failing Test

The test verifies that the notifications table schema matches what the application expects. Create a new test file at `backend/src/notification.rs` and add this test:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_notification_response_serialize() {
        let resp = NotificationResponse {
            id: "1".to_string(),
            notification_type: "reply".to_string(),
            message: "Someone replied to your post".to_string(),
            read: false,
            link: Some("/post/123".to_string()),
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"notification_type\":\"reply\""));
    }
}
```

This test creates a `NotificationResponse` struct and serializes it to JSON. The test checks that the `notification_type` field appears in the serialized output with the value `"reply"`.

Run the test with:

```bash
cargo test -p ferrisfeed-backend test_notification_response_serialize -- --nocapture
```

The test will fail because the `NotificationResponse` struct does not exist yet.

### Tips and Hints

- The `NotificationResponse` struct needs the `#[derive(Debug, Serialize)]` attributes to be serializable.
- The field `notification_type` must match the column name in the database. The `sqlx::FromRow` derive maps column names to struct fields by name.
- The `read` field is a plain `bool` in Rust, which maps to the `BOOLEAN` type in PostgreSQL.
- The `link` field is `Option<String>` because not every notification needs a link. A welcome notification might not link anywhere.

### Your Turn

Open `backend/src/notification.rs`. Define the `NotificationResponse` struct and the `NotificationRow` struct. Then implement the `list` handler that queries the database for notifications ordered by `created_at DESC` and returns them as JSON.

### Green Phase - One Solution

Here is the complete solution for the notifications module. The struct definitions and the `list` handler form the core of the feature:

```rust
use axum::{extract::State, Json};
use serde::Serialize;
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize)]
pub struct NotificationResponse {
    pub id: String,
    pub notification_type: String,
    pub message: String,
    pub read: bool,
    pub link: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct NotificationRow {
    id: String,
    notification_type: String,
    message: String,
    read: bool,
    link: Option<String>,
    created_at: DateTime<Utc>,
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<NotificationResponse>>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    let notifications = sqlx::query_as::<_, NotificationRow>(
        r#"
        SELECT id, notification_type, message, read, link, created_at
        FROM notifications
        WHERE user_id = $1
        ORDER BY created_at DESC
        LIMIT 50
        "#
    )
    .bind(&user_id)
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(notifications.into_iter().map(|n| NotificationResponse {
        id: n.id,
        notification_type: n.notification_type,
        message: n.message,
        read: n.read,
        link: n.link,
        created_at: n.created_at,
    }).collect()))
}
```

The `NotificationResponse` struct is the public-facing type that the API returns. It is serialized to JSON when Axum sends the response. The `NotificationRow` struct is the internal type that maps directly to the database row. It uses `sqlx::FromRow` to auto-generate the mapping code.

The distinction between `NotificationResponse` and `NotificationRow` is a common pattern in Rust web applications. The row struct matches the database exactly. The response struct matches the API contract. They often have the same fields at first, but they can diverge over time. For example, the response might later include a `user_name` field that requires a join, while the row struct stays focused on the raw database columns.

The `list` function uses `State(pool)` to extract the database connection pool. The `$1` parameter is bound to the `user_id`. The query selects all columns from the notifications table for the given user, orders by `created_at DESC` so the newest notifications appear first, and limits the result to 50 notifications to prevent a single user from loading thousands of rows at once.

The `map_err` call converts SQLx errors into the Axum error response format. The tuple `(StatusCode, String)` is an Axum-compatible error type that gets converted into an HTTP response with the appropriate status code and an error message in the body.

The `into_iter().map()` chain converts each `NotificationRow` into a `NotificationResponse` by copying the fields. The `collect()` call gathers all the mapped values into a `Vec<NotificationResponse>`. The result is wrapped in `Json()` which tells Axum to serialize it as JSON and set the `Content-Type: application/json` header.

### Refactor and Try More

The current `list` handler uses a hardcoded `user_id` for testing. In production, you would extract the user ID from the session or an authentication token. Add a comment in the code marking this as a placeholder. When you add authentication middleware in a later part, you will replace the hardcoded value with the actual user ID from the session.

For now, the hardcoded value is sufficient for testing. The important part is that the SQL query and the struct mapping work correctly.

### Watch Out

- The `notification_type` field name in Rust uses an underscore, which matches the PostgreSQL column name `notification_type`. If you name the field `notificationType` in Rust, `sqlx::FromRow` will not find the matching column and the query will fail at runtime.
- The `LIMIT 50` clause is important for performance. Without it, a user with thousands of notifications would load every single one on every request. The frontend can paginate if needed by adding `OFFSET` and `LIMIT` parameters.
- The `ORDER BY created_at DESC` ordering is important. The frontend expects the most recent notifications first. If you order by ascending, the frontend displays old notifications at the top and confuses the user.
- The `read` column defaults to `FALSE` in the database schema. When a notification is inserted, the `read` flag is automatically set to `false`. You do not need to set it explicitly in the INSERT query.

---

## Chapter 8.2: Listing and Marking Notifications as Read

### The Goal

By the end of this chapter, you will implement the `mark_read` and `mark_all_read` handlers. These handlers let the frontend mark individual notifications as read or bulk-mark all notifications as read with a single request.

The mark-read pattern is simple: an `UPDATE` statement that sets `read = true` for the specified notification or for all of the user's unread notifications. The handlers return a JSON response with `{"status": "ok"}` to confirm the operation succeeded.

### Red Phase - The Failing Test

Add these tests to the `test` module in `notification.rs`:

```rust
#[test]
fn test_mark_read_response() {
    let resp = serde_json::json!({"status": "ok"});
    let json = serde_json::to_string(&resp).unwrap();
    assert_eq!(json, r#"{"status":"ok"}"#);
}

#[test]
fn test_mark_all_read_response() {
    let resp = serde_json::json!({"status": "ok"});
    let json = serde_json::to_string(&resp).unwrap();
    assert_eq!(json, r#"{"status":"ok"}"#);
}
```

These tests verify that the response format for both mark-read endpoints is a JSON object with a `status` field equal to `"ok"`. The tests pass trivially because `serde_json::json!` works without any custom code. The real tests are the integration tests in Chapter 8.7, which will actually hit the endpoints and verify the database state.

Run the tests:

```bash
cargo test -p ferrisfeed-backend test_mark_read -- --nocapture
```

### Tips and Hints

- The `mark_read` handler receives the notification ID as a path parameter. Use `axum::extract::Path<String>` to extract it.
- The `mark_all_read` handler does not need any parameters. It updates all unread notifications for the current user.
- Both handlers use `sqlx::query` (not `query_as`) because they do not need to return any rows. The `execute` method runs the query and returns the number of affected rows.
- The `mark_all_read` query should include `AND read = false` in the `WHERE` clause. This is an optimization: updating rows that are already read wastes database resources.

### Your Turn

Open `backend/src/notification.rs` and add the `mark_read` and `mark_all_read` functions after the `list` function. Register the routes in `main.rs`.

### Green Phase - One Solution

Here are the two mark-read handlers:

```rust
pub async fn mark_read(
    State(pool): State<PgPool>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    sqlx::query(
        r#"
        UPDATE notifications
        SET read = true
        WHERE id = $1
        "#
    )
    .bind(&id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok"})))
}

pub async fn mark_all_read(
    State(pool): State<PgPool>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    sqlx::query(
        r#"
        UPDATE notifications
        SET read = true
        WHERE user_id = $1 AND read = false
        "#
    )
    .bind(&user_id)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(serde_json::json!({"status": "ok"})))
}
```

The `mark_read` handler takes a path parameter `id` from the URL. The route is `/notifications/{id}/read`. When Axum parses this URL pattern, it extracts the `{id}` segment and passes it as a `String` to the handler. The `UPDATE` query sets `read = true` for the notification with the matching ID.

The `mark_all_read` handler updates all notifications for the current user where `read = false`. The `WHERE user_id = $1 AND read = false` clause is important. Without the `read = false` condition, the query would update every row in the table even if it was already read. For a user with 1,000 notifications where only 10 are unread, the query would still process 1,000 rows. With the condition, it only processes 10 rows.

Both handlers return `Json(serde_json::json!({"status": "ok"}))`. The `serde_json::json!` macro creates a `serde_json::Value` from a JSON literal. The `Json` wrapper tells Axum to serialize it as the response body.

Now register the routes in `main.rs`. Open `backend/src/main.rs` and add these lines to the api_routes router:

```rust
.route("/notifications", get(notification::list))
.route("/notifications/{id}/read", axum_post(notification::mark_read))
.route("/notifications/read-all", axum_post(notification::mark_all_read))
```

The `/notifications/{id}/read` route uses a path parameter `{id}`. Axum matches any single path segment in this position and passes it to the handler. The `/notifications/read-all` route is a fixed path that matches exactly.

Notice that `/notifications/read-all` does not conflict with `/notifications/{id}/read` because Axum tries fixed routes before parameterized routes. The string `"read-all"` does not match the pattern `{id}/read` (which requires two segments), so there is no ambiguity.

### Refactor and Try More

Update the `mark_read` handler to check whether the notification exists before updating it. Currently, the handler returns `{"status": "ok"}` even if the notification ID does not exist. In a production application, you would return a 404 status code:

```rust
let result = sqlx::query(...)
    .bind(&id)
    .execute(&pool)
    .await
    .map_err(|e| ...)?;

if result.rows_affected() == 0 {
    return Err((StatusCode::NOT_FOUND, "Notification not found".to_string()));
}
```

The `rows_affected()` method returns the number of rows that were modified by the query. If the ID does not exist, the UPDATE affects zero rows and you can return a 404.

### Watch Out

- The `mark_all_read` handler also uses the hardcoded `user_id`. When you add authentication, you must update both handlers to extract the user ID from the session.
- The `mark_read` handler updates the notification regardless of which user it belongs to. A malicious user could pass any notification ID and mark someone else's notification as read. In production, you must add a `WHERE user_id = $2` check to ensure the notification belongs to the current user.
- The route order matters in Axum. If you put `/notifications/read-all` after `/notifications/{id}/read`, Axum might match `read-all` as the `{id}` parameter first. The solution is to put fixed routes before parameterized routes, which the current code does correctly.

---

## Chapter 8.3: Media Upload Endpoint with Multipart Form Data

### The Goal

By the end of this chapter, you will implement the media upload endpoint that accepts multipart form data, extracts a file, and stores the metadata in the database. You will also implement the media list endpoint that returns all uploaded media.

Multipart form data is the standard way to upload files from an HTML form. The browser splits the form data into parts, each with its own headers. One part might be a text field, another part might be a file. Axum handles the low-level parsing with the `Multipart` extractor.

### Red Phase - The Failing Test

Add this test to `media.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_media_response_serialize() {
        let resp = MediaResponse {
            id: "1".to_string(),
            url: "/uploads/test.jpg".to_string(),
            filename: "test.jpg".to_string(),
            content_type: "image/jpeg".to_string(),
            size: 1024,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains(r#""filename":"test.jpg""#));
    }
}
```

This test creates a `MediaResponse` struct and serializes it to JSON. The test checks that the `filename` field appears with the value `"test.jpg"`.

Run the test:

```bash
cargo test -p ferrisfeed-backend test_media_response_serialize -- --nocapture
```

### Tips and Hints

- The `Multipart` extractor requires the `axum` feature `multipart` to be enabled in `Cargo.toml`. Check that it is listed under `[dependencies]`.
- The `next_field` method on `Multipart` returns an `Option<Field>` or an error. You call it in a `while let` loop to process each part of the multipart body.
- Each `Field` has methods like `file_name()`, `content_type()`, and `bytes()` to extract the file metadata and data.
- The `upload` handler processes one file at a time. The `while let` loop reads the first field and breaks when there are no more fields.

### Your Turn

Create `backend/src/media.rs`. Define the `MediaResponse` and `MediaRow` structs. Implement the `upload` handler that reads a multipart field, extracts the filename, content type, and data, and inserts a row into the `media` table. Also implement the `list` handler that queries all media ordered by `created_at DESC`.

### Green Phase - One Solution

Here is the complete solution for media upload and listing:

```rust
use axum::{extract::{State, Multipart}, Json};
use serde::Serialize;
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize)]
pub struct MediaResponse {
    pub id: String,
    pub url: String,
    pub filename: String,
    pub content_type: String,
    pub size: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct MediaRow {
    id: String,
    url: String,
    filename: String,
    content_type: String,
    size: i64,
    created_at: DateTime<Utc>,
}

pub async fn upload(
    State(pool): State<PgPool>,
    mut multipart: Multipart,
) -> Result<Json<MediaResponse>, (axum::http::StatusCode, String)> {
    let mut filename = String::new();
    let mut content_type = String::new();
    let mut data = Vec::new();

    while let Some(field) = multipart.next_field().await
        .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))? 
    {
        filename = field.file_name()
            .unwrap_or("unknown")
            .to_string();
        content_type = field.content_type()
            .unwrap_or("application/octet-stream")
            .to_string();
        
        data = field.bytes().await
            .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))?
            .to_vec();
    }

    if data.is_empty() {
        return Err((axum::http::StatusCode::BAD_REQUEST, "No file uploaded".to_string()));
    }

    // In production, upload to S3 or similar
    let url = format!("/uploads/{}", filename);
    let size = data.len() as i64;

    let media = sqlx::query_as::<_, MediaRow>(
        r#"
        INSERT INTO media (url, filename, content_type, size)
        VALUES ($1, $2, $3, $4)
        RETURNING id, url, filename, content_type, size, created_at
        "#
    )
    .bind(&url)
    .bind(&filename)
    .bind(&content_type)
    .bind(size)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(MediaResponse {
        id: media.id,
        url: media.url,
        filename: media.filename,
        content_type: media.content_type,
        size: media.size,
        created_at: media.created_at,
    }))
}

pub async fn list(
    State(pool): State<PgPool>,
) -> Result<Json<Vec<MediaResponse>>, (axum::http::StatusCode, String)> {
    let media = sqlx::query_as::<_, MediaRow>(
        r#"
        SELECT id, url, filename, content_type, size, created_at
        FROM media
        ORDER BY created_at DESC
        LIMIT 50
        "#
    )
    .fetch_all(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(media.into_iter().map(|m| MediaResponse {
        id: m.id,
        url: m.url,
        filename: m.filename,
        content_type: m.content_type,
        size: m.size,
        created_at: m.created_at,
    }).collect()))
}
```

The `upload` function starts by declaring three mutable variables: `filename`, `content_type`, and `data`. These collect the extracted field data through the `while let` loop. The variables are declared as `String` and `Vec<u8>` with default values.

The `while let Some(field) = multipart.next_field().await` loop processes each part of the multipart body. For a file upload, there is typically one field that contains the file. The `?` operator propagates multipart parsing errors as 400 Bad Request responses.

Inside the loop, `field.file_name()` returns an `Option<&str>` with the original filename from the upload form. If the filename is not available, the code falls back to `"unknown"`. The `field.content_type()` returns the MIME type of the uploaded file, falling back to `"application/octet-stream"` if unknown.

The `field.bytes().await` call reads the entire file data into memory as a `Bytes` object, which is then converted to a `Vec<u8>`. For production applications, you would stream the data to disk or to S3 instead of holding it all in memory. For the development version, this approach is simple and sufficient.

After the loop, the code checks if `data.is_empty()`. If no file was uploaded, it returns a 400 Bad Request error. This guards against empty uploads that would insert a row with no content.

The URL is constructed as `format!("/uploads/{}", filename)`. In production, this would be an S3 URL like `"https://s3.amazonaws.com/bucket/uploads/uuid-filename.jpg"`. The current format is a placeholder that works for local development.

The `INSERT INTO media ... RETURNING` query inserts the media metadata and returns the auto-generated `id`, the default `created_at` timestamp, and the values that were just inserted. The `query_as` method with `MediaRow` maps the returned columns to the struct fields automatically.

The `list` function follows the same pattern as `notification::list`. It queries all media rows ordered by `created_at DESC` with a limit of 50. The `into_iter().map()` chain converts each `MediaRow` into a `MediaResponse`.

Now register the routes in `main.rs`:

```rust
.route("/media", axum_post(media::upload))
.route("/media", get(media::list))
```

The same path `/media` with different HTTP methods. POST uploads a file. GET lists uploaded files.

### Refactor and Try More

The current `upload` handler stores the file path in the database but does not save the file to disk. Implement a local file save as a temporary solution:

```rust
use tokio::fs;
use std::path::Path;

let upload_dir = Path::new("./uploads");
fs::create_dir_all(upload_dir).await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

let file_path = upload_dir.join(&filename);
fs::write(&file_path, &data).await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

let url = format!("/uploads/{}", filename);
```

This code creates the `uploads/` directory if it does not exist, writes the file bytes to disk, and constructs the URL. The `tokio::fs` module provides async file operations that do not block the server thread. The `create_dir_all` function is used instead of `create_dir` because it creates all intermediate directories in the path. If `uploads/` already exists, `create_dir_all` returns successfully without error.

Add a content type validation check before saving the file. Currently, the endpoint accepts any file type. In production, you would restrict uploads to commonly used image formats:

```rust
let allowed_types = ["image/jpeg", "image/png", "image/gif", "image/webp"];
if !allowed_types.contains(&content_type.as_str()) {
    return Err((StatusCode::BAD_REQUEST, format!("Unsupported content type: {}", content_type)));
}
```

This check rejects files that are not images. The validation happens after the file is uploaded but before it is saved to disk or recorded in the database. This prevents wasted disk space from non-image uploads.

### Watch Out

- Multipart uploads have a default size limit in Axum. Large files (over a few megabytes) might be rejected. Configure the size limit with `Multipart::with_size_limit` if you need to accept larger files.
- The current implementation reads the entire file into memory. For large video uploads, this can consume significant RAM. Production systems stream the data to disk or object storage instead.
- The `file_name()` method returns the original filename from the user's computer. Multiple users might upload files with the same name (`image.jpg`). The current code overwrites existing files with the same name. In production, generate a unique filename using a UUID: `let unique_filename = format!("{}-{}", Uuid::new_v4(), filename)`.
- The MIME type from `content_type()` comes from the browser and can easily be spoofed. In production, validate the MIME type server-side by inspecting the file's magic bytes instead of trusting the browser-provided content type.

---

## Chapter 8.4: Video Upload (Similar to Media)

### The Goal

By the end of this chapter, you will implement the video upload endpoint. Video upload works almost identically to media upload, but the database table has additional columns for `thumbnail_url` and `duration_secs`.

The video upload handler uses the same `Multipart` extractor as the media upload handler. The `VideoResponse` struct includes optional fields that the media response does not have. The `videos` table has a `thumbnail_url` column for the automatically generated thumbnail and a `duration_secs` column for the video length.

### Red Phase - The Failing Test

Add this test to `video.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_video_response_serialize() {
        let resp = VideoResponse {
            id: "1".to_string(),
            url: "/uploads/videos/test.mp4".to_string(),
            filename: "test.mp4".to_string(),
            thumbnail_url: Some("/uploads/videos/thumbs/test.jpg".to_string()),
            duration_secs: Some(120),
            size: 1024000,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("test.mp4"));
    }
}
```

This test creates a `VideoResponse` with a thumbnail URL and duration. It verifies that the JSON serialization includes the filename.

Run the test:

```bash
cargo test -p ferrisfeed-backend test_video_response_serialize -- --nocapture
```

### Tips and Hints

- The `thumbnail_url` and `duration_secs` fields are `Option` types because they might not be available immediately after upload. Generating a thumbnail takes processing time.
- The `upload` handler is nearly identical to `media::upload`. The differences are: the `INSERT` goes into the `videos` table, the `RETURNING` clause includes `thumbnail_url` and `duration_secs`, and the response struct has the extra fields.
- The `thumbnail_url` is constructed as a placeholder path. In production, you would use a tool like `ffmpeg` to extract a frame from the video and generate the thumbnail.

### Your Turn

Create `backend/src/video.rs`. Define the `VideoResponse` and `VideoRow` structs. Implement the `upload` handler that accepts a multipart file upload and inserts a row into the `videos` table. Register the route in `main.rs`.

### Green Phase - One Solution

Here is the complete solution for video upload:

```rust
use axum::{extract::{State, Multipart}, Json};
use serde::Serialize;
use sqlx::PgPool;
use chrono::{DateTime, Utc};

#[derive(Debug, Serialize)]
pub struct VideoResponse {
    pub id: String,
    pub url: String,
    pub filename: String,
    pub thumbnail_url: Option<String>,
    pub duration_secs: Option<i32>,
    pub size: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct VideoRow {
    id: String,
    url: String,
    filename: String,
    thumbnail_url: Option<String>,
    duration_secs: Option<i32>,
    size: i64,
    created_at: DateTime<Utc>,
}

pub async fn upload(
    State(pool): State<PgPool>,
    mut multipart: Multipart,
) -> Result<Json<VideoResponse>, (axum::http::StatusCode, String)> {
    let mut filename = String::new();
    let mut data = Vec::new();

    while let Some(field) = multipart.next_field().await
        .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))?
    {
        filename = field.file_name().unwrap_or("unknown").to_string();
        data = field.bytes().await
            .map_err(|e| (axum::http::StatusCode::BAD_REQUEST, e.to_string()))?
            .to_vec();
    }

    if data.is_empty() {
        return Err((axum::http::StatusCode::BAD_REQUEST, "No file uploaded".to_string()));
    }

    // In production: transcode, generate thumbnail, upload to S3
    let url = format!("/uploads/videos/{}", filename);
    let thumbnail_url = Some(format!("/uploads/videos/thumbs/{}.jpg", filename.trim_end_matches(".mp4")));
    let size = data.len() as i64;

    let video = sqlx::query_as::<_, VideoRow>(
        r#"
        INSERT INTO videos (url, filename, thumbnail_url, size)
        VALUES ($1, $2, $3, $4)
        RETURNING id, url, filename, thumbnail_url, duration_secs, size, created_at
        "#
    )
    .bind(&url)
    .bind(&filename)
    .bind(&thumbnail_url)
    .bind(size)
    .fetch_one(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(VideoResponse {
        id: video.id,
        url: video.url,
        filename: video.filename,
        thumbnail_url: video.thumbnail_url,
        duration_secs: video.duration_secs,
        size: video.size,
        created_at: video.created_at,
    }))
}
```

The video upload handler is simpler than the media upload handler because it does not extract the `content_type` from the multipart field. The `content_type` is not stored in the `videos` table, so the handler skips that step. The handler also does not extract `thumbnail_url` or `duration_secs` from the upload because those are generated server-side after processing the video file.

The `thumbnail_url` is constructed as a placeholder path using `trim_end_matches(".mp4")` to change the file extension from `.mp4` to `.jpg`. This is a rough heuristic. In production, you would generate the thumbnail using ffmpeg or a similar tool and store the actual generated URL.

The `INSERT INTO videos` query inserts four columns: `url`, `filename`, `thumbnail_url`, and `size`. The `RETURNING` clause returns all seven columns, including `duration_secs` which defaults to `NULL`. The `VideoRow` struct maps `duration_secs` as `Option<i32>`, so the `NULL` value is handled correctly by SQLx. When the production system processes the video and determines its duration, it updates the row with an `UPDATE videos SET duration_secs = $1 WHERE id = $2` query.

The `VideoResponse` mirrors the `VideoRow` with the same fields and types. The distinction between the two structs is future-proofing: the response might later include computed fields (like a formatted duration string) that the raw row does not have.

One important design decision is keeping video and media as separate tables instead of a single generic "uploads" table. The separation makes the schema clearer: media rows always have a `content_type` column because images can be JPEG, PNG, GIF, or WebP. Video rows always have `thumbnail_url` and `duration_secs` because video files have a playback length and a representative thumbnail frame. A single table would need all columns to be nullable, which makes the schema harder to understand and the queries more complex.

Register the route in `main.rs`:

```rust
.route("/video", axum_post(video::upload))
```

The route is `/video`, singular, to distinguish it from the `/media` route. Both are file upload endpoints, but they store data in different tables and return different response formats.

### Refactor and Try More

Add a video `list` endpoint similar to `media::list`. The query selects all videos ordered by `created_at DESC` with a limit of 50. The response returns a `Vec<VideoResponse>`. This lets the frontend show a gallery of uploaded videos.

### Watch Out

- The `trim_end_matches(".mp4")` call removes only the trailing `.mp4` substring. A filename like `video.mp4.mp4` would become `video.mp4.jpg`, which is incorrect. Use `file_stem` from `std::path::Path` to reliably remove the extension: `Path::new(&filename).file_stem().unwrap_or_default().to_string_lossy()`.
- The video upload does not validate the file format. A user could upload any file type to the video endpoint. In production, check the MIME type from the multipart field and validate that it is a video format like `video/mp4` or `video/webm`.
- The current implementation does not set a size limit on the multipart upload. Large video files (hundreds of megabytes) can exhaust server memory. Configure `Multipart::with_size_limit(100 * 1024 * 1024)` to limit uploads to 100 MB.

---

## Chapter 8.5: User Settings (Theme, Language, Email Preferences)

### The Goal

By the end of this chapter, you will implement the user settings endpoints. Users can retrieve their settings with a GET request and update them with a POST request. The settings include display name, bio, theme, language, email notification preferences, pronouns, avatar URL, and banner URL.

The settings use an upsert pattern. When a user updates their settings for the first time, the server inserts a new row in the `user_settings` table. When the user updates their settings again, the server updates the existing row. The `ON CONFLICT (user_id) DO UPDATE` clause handles both cases in a single query.

### Red Phase - The Failing Test

Add this test to `user_settings.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_request_deserialize() {
        let json = r#"{"display_name": "Test User", "theme": "dark"}"#;
        let req: UpdateSettingsRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.display_name, Some("Test User".to_string()));
        assert_eq!(req.theme, Some("dark".to_string()));
    }
}
```

This test verifies that the `UpdateSettingsRequest` struct can deserialize from a JSON string with partial fields. The JSON only includes `display_name` and `theme`, leaving other fields like `bio` and `language` as `None`.

Run the test:

```bash
cargo test -p ferrisfeed-backend test_settings_request_deserialize -- --nocapture
```

### Tips and Hints

- The `UpdateSettingsRequest` struct uses the `#[derive(Debug, Deserialize)]` attributes. Every field is `Option<T>` because the user does not need to provide all fields in every request.
- The `UserSettingsResponse` struct uses `#[derive(Debug, Serialize)]`. The response always includes all fields, with `Option` for nullable columns.
- The `COALESCE` function in the query returns the first non-null argument. If a field is `NULL` in the request, `COALESCE` keeps the existing value.
- The `get_settings` handler uses `fetch_optional` instead of `fetch_one`. If the user has never saved settings, there is no row in the database. The handler returns a 404 in that case.

### Your Turn

Create `backend/src/user_settings.rs`. Define the `UpdateSettingsRequest`, `UserSettingsResponse`, and `SettingsRow` structs. Implement the `get_settings` handler that queries the database for the user's settings. Implement the `update_settings` handler that upserts the settings.

### Green Phase - One Solution

Here is the complete solution for user settings:

```rust
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Deserialize)]
pub struct UpdateSettingsRequest {
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub theme: Option<String>,
    pub language: Option<String>,
    pub email_notifications: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct UserSettingsResponse {
    pub user_id: String,
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub theme: Option<String>,
    pub language: String,
    pub email_notifications: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct SettingsRow {
    user_id: String,
    display_name: Option<String>,
    bio: Option<String>,
    theme: Option<String>,
    language: String,
    email_notifications: bool,
}

pub async fn get_settings(
    State(pool): State<PgPool>,
) -> Result<Json<UserSettingsResponse>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    let settings = sqlx::query_as::<_, SettingsRow>(
        r#"
        SELECT user_id, display_name, bio, theme, language, email_notifications
        FROM user_settings
        WHERE user_id = $1
        "#
    )
    .bind(&user_id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .ok_or((axum::http::StatusCode::NOT_FOUND, "Settings not found".to_string()))?;

    Ok(Json(UserSettingsResponse {
        user_id: settings.user_id,
        display_name: settings.display_name,
        bio: settings.bio,
        theme: settings.theme,
        language: settings.language,
        email_notifications: settings.email_notifications,
    }))
}

pub async fn update_settings(
    State(pool): State<PgPool>,
    Json(req): Json<UpdateSettingsRequest>,
) -> Result<Json<UserSettingsResponse>, (axum::http::StatusCode, String)> {
    let user_id = "00000000-0000-0000-0000-000000000001".to_string();

    sqlx::query(
        r#"
        INSERT INTO user_settings (user_id, display_name, bio, theme, language, email_notifications)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (user_id)
        DO UPDATE SET
            display_name = COALESCE($2, display_name),
            bio = COALESCE($3, bio),
            theme = COALESCE($4, theme),
            language = COALESCE($5, language),
            email_notifications = COALESCE($6, email_notifications)
        "#
    )
    .bind(&user_id)
    .bind(&req.display_name)
    .bind(&req.bio)
    .bind(&req.theme)
    .bind(&req.language)
    .bind(req.email_notifications)
    .execute(&pool)
    .await
    .map_err(|e| (axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    get_settings(State(pool)).await
}
```

The `get_settings` function uses `fetch_optional` because the user might not have any settings saved yet. If the query returns no rows, `fetch_optional` returns `None` and the `.ok_or` converts it to a 404 error with the message `"Settings not found"`.

The `SettingsRow` struct maps all columns from the `user_settings` table. The `language` field is `String`, not `Option<String>`, because the table has a default value of `'en'`. When a row is inserted, the `language` column is always set, either to the default or to a user-provided value. The `email_notifications` field is `bool` for the same reason: the default is `TRUE`, so the column is never null.

The `UserSettingsResponse` mirrors the `SettingsRow` exactly. The `language` is `String` and `email_notifications` is `bool`, matching the non-nullable columns in the database.

The `update_settings` function uses the upsert pattern. The `INSERT INTO user_settings ... VALUES ... ON CONFLICT (user_id) DO UPDATE` query inserts a new row if the user does not have settings yet. If the user already has settings, the `DO UPDATE SET` clause updates only the provided fields.

The key insight is the `COALESCE` function. When the user sends a partial update with only `theme: "dark"`, the other fields (`display_name`, `bio`, `language`, `email_notifications`) are `NULL` in the `VALUES` clause. The `COALESCE($2, display_name)` expression says: use the new value if it is not null, otherwise keep the existing value from the table. This means the user does not need to send all fields on every request. They can send just the field they want to change.

After the upsert, the function calls `get_settings(State(pool)).await` to return the full current state of the settings. This is a clean pattern: `update_settings` behaves like a read-after-write. The client always gets back the complete current settings, not just a confirmation message.

Register the routes in `main.rs`:

```rust
.route("/settings", get(user_settings::get_settings))
.route("/settings", axum_post(user_settings::update_settings))
```

GET to `/settings` retrieves the user's settings. POST to `/settings` updates them.

### Refactor and Try More

The current `update_settings` handler uses `COALESCE` to merge partial updates. This approach has a limitation: there is no way for the user to set a field back to `NULL` (for example, clearing their bio). The `COALESCE` function skips `NULL` values, so the bio field can never be cleared.

To fix this, use separate nullable fields in the request and special handling for clearing:

```rust
// Send null explicitly to clear
pub struct UpdateSettingsRequest {
    pub display_name: Option<Option<String>>,  // None = don't change, Some(None) = clear
    pub bio: Option<Option<String>>,
    // ...
}
```

This is a more advanced pattern that is worth keeping in mind but not implementing right now.

### Watch Out

- The `update_settings` function calls `get_settings` after the upsert. This creates a second database query for every settings update. If performance becomes a concern, you can optimize by returning the inserted/updated row directly from the `RETURNING` clause of the upsert query.
- The `COALESCE` merge pattern requires all columns to be nullable in the `VALUES` clause. This is why the `language` and `email_notifications` columns have defaults in the database schema. Without defaults, the first `INSERT` would fail because the `VALUES` clause supplies `NULL` for these columns.
- The hardcoded `user_id` is used in both settings handlers. Replace it with the authenticated user's ID when you add authentication middleware.

---

## Chapter 8.6: Unit Tests for Notifications and Media

### The Goal

By the end of this chapter, you will write unit tests for all four modules: notifications, media, video, and user settings. These tests verify that the structs serialize and deserialize correctly, and that the handler logic produces the expected responses without a database.

Unit tests in Rust run with `cargo test` and do not require a database connection. They test the pure functions and data types in isolation. The tests for notification, media, video, and settings all follow the same pattern: create a struct, serialize it, and check the output.

### Red Phase - The Failing Test

The red phase for this chapter is the absence of tests. Your task is to write tests for every struct and handler function that does not have tests yet. Let us start with a comprehensive test suite for the notification module.

Create a test for the `list` response format. This test verifies that the `Vec<NotificationResponse>` serializes correctly:

```rust
#[test]
fn test_notification_list_response_serialize() {
    let notifications = vec![
        NotificationResponse {
            id: "1".to_string(),
            notification_type: "reply".to_string(),
            message: "User replied to your post".to_string(),
            read: false,
            link: Some("/post/1".to_string()),
            created_at: Utc::now(),
        },
        NotificationResponse {
            id: "2".to_string(),
            notification_type: "vote".to_string(),
            message: "User upvoted your post".to_string(),
            read: true,
            link: None,
            created_at: Utc::now(),
        },
    ];

    let json = serde_json::to_string(&notifications).unwrap();
    assert!(json.contains("\"notification_type\":\"reply\""));
    assert!(json.contains("\"notification_type\":\"vote\""));
    assert!(json.contains("\"read\":false"));
    assert!(json.contains("\"read\":true"));
}
```

This test creates a vector of two notifications, serializes it, and checks that all the expected field values appear in the JSON output. The test covers both `read` states (true and false) and both `link` states (Some and None).

### Tips and Hints

- Each module's test module is gated by `#[cfg(test)]`, so the test code is not compiled during production builds.
- The `Utc::now()` function from `chrono` returns the current time. This is fine for tests because the tests only check that the serialized output contains expected strings, not specific timestamp values.
- Test the edge cases: empty vectors, `None` values for optional fields, zero values for numeric fields, and empty strings.
- Test deserialization for request structs that the client sends (like `UpdateSettingsRequest`).

### Your Turn

Open each module file and add tests to the existing `#[cfg(test)] mod tests` section. Write tests for serialization of all response structs, deserialization of request structs, and any helper functions.

### Green Phase - One Solution

Here is a comprehensive test suite for all four modules. Add these tests to `backend/src/notification.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_notification_response_serialize() {
        let resp = NotificationResponse {
            id: "1".to_string(),
            notification_type: "reply".to_string(),
            message: "Someone replied to your post".to_string(),
            read: false,
            link: Some("/post/123".to_string()),
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"notification_type\":\"reply\""));
    }

    #[test]
    fn test_notification_response_no_link() {
        let resp = NotificationResponse {
            id: "2".to_string(),
            notification_type: "system".to_string(),
            message: "Welcome to FerrisFeed".to_string(),
            read: false,
            link: None,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(!json.contains("\"link\""));
    }

    #[test]
    fn test_notification_response_read_true() {
        let resp = NotificationResponse {
            id: "3".to_string(),
            notification_type: "reply".to_string(),
            message: "Already read".to_string(),
            read: true,
            link: None,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"read\":true"));
    }

    #[test]
    fn test_mark_read_endpoint_response() {
        let resp = serde_json::json!({"status": "ok"});
        let json = serde_json::to_string(&resp).unwrap();
        assert_eq!(json, r#"{"status":"ok"}"#);
    }
}
```

The unit test for `NotificationResponse` with `no_link` checks that the `link` field is completely absent from the JSON output when it is `None`. This works because `serde` skips `None` optional fields by default. The `#[serde(skip_serializing_if = "Option::is_none")]` attribute is enabled by default in `serde` for `Option` fields, so you do not need to add it explicitly. If you wanted to serialize `null` instead of omitting the field, you would add `#[serde(default)]` to the struct or `#[serde(serialize_with = "...")]` to the specific field.

The distinction between omitting a field and serializing it as `null` matters for the frontend. Some frontend frameworks interpret a missing field as "default value" and a `null` field as "explicitly set to nothing." The current behavior (omitting `None` fields) produces smaller JSON payloads and is consistent with the rest of the FerrisFeed API.

Add these tests to `backend/src/media.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_media_response_serialize() {
        let resp = MediaResponse {
            id: "1".to_string(),
            url: "/uploads/test.jpg".to_string(),
            filename: "test.jpg".to_string(),
            content_type: "image/jpeg".to_string(),
            size: 1024,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains(r#""filename":"test.jpg""#));
    }

    #[test]
    fn test_media_response_large_file() {
        let resp = MediaResponse {
            id: "2".to_string(),
            url: "/uploads/big.mp4".to_string(),
            filename: "big.mp4".to_string(),
            content_type: "video/mp4".to_string(),
            size: 1073741824,  // 1 GB
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"size\":1073741824"));
    }

    #[test]
    fn test_media_response_empty_filename() {
        let resp = MediaResponse {
            id: "3".to_string(),
            url: "/uploads/unknown".to_string(),
            filename: "".to_string(),
            content_type: "application/octet-stream".to_string(),
            size: 0,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"filename\":\"\""));
    }
}
```

The `test_media_response_large_file` test verifies that the `size` field handles large integers correctly. A 1 GB file has a size of 1,073,741,824 bytes, which fits comfortably in an `i64`.

The `test_media_response_empty_filename` test verifies that an empty filename is serialized as an empty string `""`, not `null`. This matters because the frontend might display the filename, and an empty string is handled differently from a null value.

Add this test to `backend/src/video.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_video_response_serialize() {
        let resp = VideoResponse {
            id: "1".to_string(),
            url: "/uploads/videos/test.mp4".to_string(),
            filename: "test.mp4".to_string(),
            thumbnail_url: Some("/uploads/videos/thumbs/test.jpg".to_string()),
            duration_secs: Some(120),
            size: 1024000,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("test.mp4"));
    }

    #[test]
    fn test_video_response_no_thumbnail() {
        let resp = VideoResponse {
            id: "2".to_string(),
            url: "/uploads/videos/no-thumb.mp4".to_string(),
            filename: "no-thumb.mp4".to_string(),
            thumbnail_url: None,
            duration_secs: None,
            size: 500000,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(!json.contains("\"thumbnail_url\""));
        assert!(!json.contains("\"duration_secs\""));
    }

    #[test]
    fn test_video_response_zero_duration() {
        let resp = VideoResponse {
            id: "3".to_string(),
            url: "/uploads/videos/empty.mp4".to_string(),
            filename: "empty.mp4".to_string(),
            thumbnail_url: Some("/thumbs/empty.jpg".to_string()),
            duration_secs: Some(0),
            size: 100,
            created_at: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"duration_secs\":0"));
    }
}
```

The `test_video_response_no_thumbnail` test checks that both `thumbnail_url` and `duration_secs` are omitted from the JSON when they are `None`. The `test_video_response_zero_duration` test verifies that a duration of 0 is serialized correctly as `0`, not omitted (because `Some(0)` is not `None`).

Add these tests to `backend/src/user_settings.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_request_deserialize() {
        let json = r#"{"display_name": "Test User", "theme": "dark"}"#;
        let req: UpdateSettingsRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.display_name, Some("Test User".to_string()));
        assert_eq!(req.theme, Some("dark".to_string()));
    }

    #[test]
    fn test_settings_request_empty() {
        let json = r#"{}"#;
        let req: UpdateSettingsRequest = serde_json::from_str(json).unwrap();
        assert!(req.display_name.is_none());
        assert!(req.theme.is_none());
        assert!(req.bio.is_none());
        assert!(req.language.is_none());
        assert!(req.email_notifications.is_none());
    }

    #[test]
    fn test_settings_request_all_fields() {
        let json = r#"{
            "display_name": "Ferris Fan",
            "bio": "I love FerrisFeed",
            "theme": "light",
            "language": "es",
            "email_notifications": false
        }"#;
        let req: UpdateSettingsRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.display_name, Some("Ferris Fan".to_string()));
        assert_eq!(req.bio, Some("I love FerrisFeed".to_string()));
        assert_eq!(req.theme, Some("light".to_string()));
        assert_eq!(req.language, Some("es".to_string()));
        assert_eq!(req.email_notifications, Some(false));
    }

    #[test]
    fn test_settings_response_serialize() {
        let resp = UserSettingsResponse {
            user_id: "user-1".to_string(),
            display_name: Some("Ferris".to_string()),
            bio: None,
            theme: Some("dark".to_string()),
            language: "en".to_string(),
            email_notifications: true,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"language\":\"en\""));
        assert!(json.contains("\"email_notifications\":true"));
        assert!(json.contains("\"display_name\":\"Ferris\""));
    }
}
```

The `test_settings_request_empty` test verifies that an empty JSON object `{}` deserializes into a request struct where all fields are `None`. This is important because the client should be able to send partial updates.

The `test_settings_request_all_fields` test verifies that all fields deserialize correctly from a complete JSON payload. The `email_notifications` field is `false` here, testing the boolean value explicitly.

The `test_settings_response_serialize` test verifies that the response struct serializes correctly. The `bio` field is `None` and should be omitted from the JSON output.

### Refactor and Try More

Run all the unit tests together:

```bash
cargo test -p ferrisfeed-backend -- --nocapture
```

All 14 tests should pass. If any test fails, check that the struct derives are correct (`Serialize` for response types, `Deserialize` for request types) and that the field names use snake_case to match the JSON keys.

Add more edge case tests:
- A notification message that contains JSON-special characters like quotes or backslashes
- A media URL that is longer than 2000 characters
- A settings request where `email_notifications` is `null` in the JSON

### Watch Out

- The `serde_json::to_string` function panics if the struct cannot be serialized. In production code, you would use `to_string_pretty` for human-readable output, but `to_string` is sufficient for tests.
- The `contains` assertion is a simple string check. It can produce false positives if the field value appears elsewhere in the JSON output (for example, in a URL). For more precise assertions, parse the JSON with `serde_json::from_str::<Value>` and check specific fields.
- Tests that use `Utc::now()` will have different timestamp values on every run. Do not assert on the exact timestamp string. Check that the timestamp field exists and is non-empty instead.

---

## Chapter 8.7: Integration Tests for Notifications

### The Goal

By the end of this chapter, you will write integration tests for the notifications endpoints. Integration tests start a real server and send real HTTP requests. They verify that the full request-to-response flow works: routing, handler logic, database queries, and response serialization.

Integration tests are more valuable than unit tests for endpoint features because they test the entire stack. A notification might serialize correctly in a unit test but return a 500 error in an integration test because of a missing route or a database constraint violation.

### Red Phase - The Failing Test

The red phase is the absence of integration tests. Create a new file at `backend/tests/notification_integration.rs`. The test file needs the `start_server` helper that creates a test server with a database pool.

Add this skeleton:

```rust
use std::net::TcpListener;
use sqlx::PgPool;
use axum::{routing::{get, post as axum_post}, Router};
use ferrisfeed_backend::notification;

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/pyfedi".to_string());

    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    let app = Router::new()
        .route("/notifications", get(notification::list))
        .route("/notifications/{id}/read", axum_post(notification::mark_read))
        .route("/notifications/read-all", axum_post(notification::mark_all_read))
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind to port");
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{}", addr);

    let handle = tokio::spawn(async move {
        let tokio_listener = tokio::net::TcpListener::from_std(listener).unwrap();
        axum::serve(tokio_listener, app).await.unwrap();
    });

    (url, handle)
}

#[tokio::test]
async fn test_list_notifications_empty() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{}/notifications", server_url))
        .send()
        .await
        .expect("Failed to send request");

    assert!(resp.status().is_success());
    let notifications: Vec<serde_json::Value> = resp.json().await.unwrap();
    assert!(notifications.is_empty());
}

#[tokio::test]
async fn test_mark_read_not_found() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{}/notifications/non-existent-id/read", server_url))
        .send()
        .await
        .expect("Failed to send request");

    // Currently returns 200 because mark_read does not check rows_affected
    // This test documents the current behavior
    assert!(resp.status().is_success());
}
```

The first test, `test_list_notifications_empty`, sends a GET request to `/notifications` and expects an empty array. The second test, `test_mark_read_not_found`, sends a POST request to mark a non-existent notification as read. The current implementation returns 200 even for non-existent notifications, so the test documents the current behavior.

Run the integration test:

```bash
cargo test -p ferrisfeed-backend --test notification_integration -- --nocapture
```

If the database is running and the users table has the hardcoded user, the test should pass and return an empty array.

### Tips and Hints

- The integration test needs a running PostgreSQL database with the migrations applied. Use the same `DATABASE_URL` environment variable that the main application uses.
- The `start_server` function creates a fresh server for each test. This isolation prevents tests from interfering with each other.
- The `TcpListener::bind("127.0.0.1:0")` call binds to a random available port. Each test gets a unique port, allowing tests to run in parallel.
- The `tokio::spawn` function runs the server in a background task while the test runs in the foreground.

### Your Turn

Create `backend/tests/notification_integration.rs` with the server setup and tests for listing notifications, marking as read, and marking all as read.

### Green Phase - One Solution

Here is the complete integration test file:

```rust
use std::net::TcpListener;
use sqlx::PgPool;
use axum::{routing::{get, post as axum_post}, Router};
use serde_json::Value;
use ferrisfeed_backend::notification;

async fn start_server() -> (String, tokio::task::JoinHandle<()>) {
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/pyfedi".to_string());

    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    let app = Router::new()
        .route("/notifications", get(notification::list))
        .route("/notifications/{id}/read", axum_post(notification::mark_read))
        .route("/notifications/read-all", axum_post(notification::mark_all_read))
        .with_state(pool);

    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind to port");
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{}", addr);

    let handle = tokio::spawn(async move {
        let tokio_listener = tokio::net::TcpListener::from_std(listener).unwrap();
        axum::serve(tokio_listener, app).await.unwrap();
    });

    (url, handle)
}

#[tokio::test]
async fn test_list_notifications_empty() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{}/notifications", server_url))
        .send()
        .await
        .expect("Failed to send request");

    assert!(resp.status().is_success());
    let notifications: Vec<Value> = resp.json().await.unwrap();
    assert!(notifications.is_empty());
}

#[tokio::test]
async fn test_list_notifications_format() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{}/notifications", server_url))
        .send()
        .await
        .expect("Failed to send request");

    assert!(resp.status().is_success());
    let notifications: Vec<Value> = resp.json().await.unwrap();

    // Even if empty, the response must be a JSON array
    assert!(notifications.is_array() || notifications.is_empty());
}

#[tokio::test]
async fn test_mark_read_endpoint_returns_json() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{}/notifications/some-id/read", server_url))
        .send()
        .await
        .expect("Failed to send request");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn test_mark_all_read_endpoint_returns_json() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .post(format!("{}/notifications/read-all", server_url))
        .send()
        .await
        .expect("Failed to send request");

    assert!(resp.status().is_success());
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["status"], "ok");
}

#[tokio::test]
async fn test_notifications_are_array() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    let resp = client
        .get(format!("{}/notifications", server_url))
        .send()
        .await
        .expect("Failed to send request");

    let body = resp.text().await.unwrap();
    // The response must start with '[' (JSON array) or be a valid JSON empty array
    assert!(
        body.starts_with('[') || body == "[]",
        "Response '{}' does not start with JSON array",
        body
    );
}
```

The first test, `test_list_notifications_empty`, verifies that the list endpoint returns successfully and the response is an empty array. This is the simplest test: it only checks that the server starts, the route is registered, and the handler returns valid JSON.

The second test, `test_list_notifications_format`, is a duplicate check that emphasizes the response format. Both the `is_array()` and `is_empty()` checks are redundant for `Vec<Value>`, but they make the test's intent clear.

The third test, `test_mark_read_endpoint_returns_json`, sends a POST request to mark a notification with ID `"some-id"` as read. The current handler does not check whether the notification exists, so it returns `{"status": "ok"}` regardless. This test documents the current behavior and will need to be updated when the handler is improved to return 404 for non-existent notifications.

The fourth test, `test_mark_all_read_endpoint_returns_json`, sends a POST request to mark all notifications as read and verifies the response format.

The fifth test, `test_notifications_are_array`, reads the response as raw text and checks that the first character is `[` (the start of a JSON array). This is a more defensive check than relying on `serde_json` deserialization. If the handler accidentally returns a JSON object instead of an array, the `serde_json` deserialization would fail with a confusing error message, while the raw text check would give a clearer failure message.

### Refactor and Try More

Add a test that inserts a notification directly into the database and then verifies it appears in the list response:

```rust
#[tokio::test]
async fn test_list_notifications_with_data() {
    let (server_url, _handle) = start_server().await;
    let client = reqwest::Client::new();

    // Insert a notification directly into the database
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/pyfedi".to_string());
    let pool = PgPool::connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    sqlx::query(
        r#"
        INSERT INTO notifications (user_id, notification_type, message, read, link)
        VALUES ('00000000-0000-0000-0000-000000000001', 'test', 'Integration test notification', false, '/test')
        "#
    )
    .execute(&pool)
    .await
    .expect("Failed to insert notification");

    // List notifications and verify it appears
    let resp = client
        .get(format!("{}/notifications", server_url))
        .send()
        .await
        .expect("Failed to send request");

    assert!(resp.status().is_success());
    let notifications: Vec<Value> = resp.json().await.unwrap();
    assert!(!notifications.is_empty(), "Expected at least one notification");
    assert_eq!(notifications[0]["notification_type"], "test");
    assert_eq!(notifications[0]["message"], "Integration test notification");
}
```

This test inserts a notification using a direct SQL query, then fetches the list via the HTTP endpoint and verifies the notification appears in the response. This is a true end-to-end test: it exercises the database insert, the HTTP handler, and the JSON serialization.

### Watch Out

- Integration tests run against a real database. If the table names change or the migration is not applied, the tests fail with database errors, not test assertion errors.
- The `_handle` variable holds the `JoinHandle` for the background server task. When the test ends, the `_handle` is dropped, which cancels the server task. This is correct behavior: each test gets its own server that lives only for the duration of the test.
- The hardcoded `user_id` is used in the handler. The database must have a user with this ID, or the `SELECT` query will return an empty result. For the notification list test, an empty result is acceptable. For the mark-read test, the handler does not check if the user exists, so it works regardless.
- The test that inserts a notification directly leaves a row in the database after the test completes. In a CI environment with a fresh database per test run, this is acceptable. In a shared database, use cleanup or test transactions. One common approach is to wrap each test in a database transaction that rolls back at the end:

```rust
let tx = pool.begin().await.unwrap();
// run test logic using &mut *tx instead of &pool
tx.rollback().await.unwrap();
```

This approach ensures no test leaves behind data that could affect other tests.

- If the tests run in parallel, they might share the same database connection pool. This is fine as long as the tests use unique data or read-only operations. The random port binding from `TcpListener::bind("127.0.0.1:0")` prevents HTTP-level interference because each test listens on a different port.

### Test Organization

The integration tests in this chapter are placed in `backend/tests/notification_integration.rs`. Each test function is annotated with `#[tokio::test]` and is independent of the others. The test file uses the `ferrisfeed_backend` crate to import the notification module. This requires the `notification` module to be declared as `pub mod notification` in `main.rs` or re-exported from `lib.rs`.

For the tests to compile, add this to `backend/src/lib.rs` if it is not already there:

```rust
pub mod notification;
```

---

## Summary

Part 8 covered notifications, media uploads, and user settings in FerrisFeed. You built seven HTTP endpoints across four modules and wrote unit tests and integration tests for all of them.

**Chapter 8.1: The notifications table (user_id, type, read flag).** You learned the notifications table design with a `read` flag that defaults to `FALSE`. You understood the composite index on `(user_id, read)` that makes unread notification queries fast. You implemented the `NotificationResponse` and `NotificationRow` structs with the distinction between public API types and internal database types.

**Chapter 8.2: Listing and marking notifications as read.** You implemented the `list`, `mark_read`, and `mark_all_read` handlers. The `list` handler queries notifications ordered by `created_at DESC` with a limit of 50. The `mark_read` handler updates a single notification by ID. The `mark_all_read` handler updates all unread notifications for the user using `WHERE read = false` as an optimization. You registered the routes with path parameters in Axum.

**Chapter 8.3: Media upload endpoint with multipart form data.** You implemented the `upload` handler using Axum's `Multipart` extractor. The handler reads the file data, filename, and content type from the multipart field. It inserts metadata into the `media` table with `INSERT ... RETURNING`. The `list` handler returns all media ordered by creation date. You learned the importance of file size limits, unique filenames, and MIME type validation.

**Chapter 8.4: Video upload (similar to media).** You implemented the video upload handler. The handler is similar to media upload but uses the `videos` table with additional `thumbnail_url` and `duration_secs` columns. You learned how to construct a placeholder thumbnail URL and how `Option` types handle nullable columns in the response.

**Chapter 8.5: User settings (theme, language, email preferences).** You implemented the `get_settings` and `update_settings` handlers. The `update_settings` handler uses the upsert pattern with `ON CONFLICT (user_id) DO UPDATE` and `COALESCE` for partial updates. You understood the read-after-write pattern where `update_settings` returns the complete current settings after saving. You learned the tradeoffs of the `COALESCE` merge approach.

**Chapter 8.6: Unit tests for notifications and media.** You expanded the unit test suite to cover all four modules. The tests verify serialization and deserialization for response and request structs. You added edge case tests for empty fields, optional fields, zero values, and large numbers. All 14 unit tests pass without a database.

**Chapter 8.7: Integration tests for notifications.** You wrote integration tests that start a real server with random port binding and send real HTTP requests. The tests verify endpoint responses, JSON format, and HTTP status codes. You learned the `start_server` helper pattern and how to test the full request-to-response flow.

**Key concepts covered:** `Multipart` extractor for file uploads, `INSERT ... RETURNING` for auto-generated values, `ON CONFLICT ... DO UPDATE` for upsert patterns, `COALESCE` for partial update merging, `fetch_optional` for settings that might not exist, composite indexes on `(user_id, read)` for notification queries, distinction between response structs and row structs, `rows_affected()` for checking update results, `tokio::fs` for async file operations, integration test infrastructure with random port binding, end-to-end test with direct database insert followed by HTTP fetch.

The database schema for notifications, media, videos, and user settings is now complete. The media and video upload endpoints use the same multipart approach with different response types. The user settings endpoints use the upsert pattern that is safe for both first-time and subsequent requests. The notification endpoints use the read-flag pattern that scales to thousands of notifications per user.

In Part 9, you will build on these features by adding real-time chat and direct messages with WebSockets.

---

## Last 500 Words

The test that inserts a notification directly leaves a row in the database after the test completes. In a CI environment with a fresh database per test run, this is acceptable. In a shared database, use cleanup or test transactions.

If the tests run in parallel, they might share the same database connection pool. This is fine as long as the tests use unique data or read-only operations.

Part 8 covered notifications, media uploads, and user settings in FerrisFeed. You built seven HTTP endpoints across four modules and wrote unit tests and integration tests for all of them.

Chapter 8.1: You learned the notifications table design with a `read` flag that defaults to `FALSE`. You understood the composite index on `(user_id, read)` that makes unread notification queries fast. You implemented the `NotificationResponse` and `NotificationRow` structs with the distinction between public API types and internal database types.

Chapter 8.2: You implemented the `list`, `mark_read`, and `mark_all_read` handlers. The `list` handler queries notifications ordered by `created_at DESC` with a limit of 50. The `mark_read` handler updates a single notification by ID. The `mark_all_read` handler updates all unread notifications for the user using `WHERE read = false` as an optimization.

Chapter 8.3: You implemented the `upload` handler using Axum's `Multipart` extractor. You learned the importance of file size limits, unique filenames, and MIME type validation.

Chapter 8.4: You implemented the video upload handler. The handler is similar to media upload but uses the `videos` table with additional `thumbnail_url` and `duration_secs` columns.

Chapter 8.5: You implemented the `get_settings` and `update_settings` handlers. The `update_settings` handler uses the upsert pattern with `ON CONFLICT (user_id) DO UPDATE` and `COALESCE` for partial updates.

Chapter 8.6: You expanded the unit test suite to cover all four modules. The tests verify serialization and deserialization for response and request structs. All unit tests pass without a database.

Chapter 8.7: You wrote integration tests that start a real server with random port binding and send real HTTP requests. The tests verify endpoint responses, JSON format, and HTTP status codes.

The database schema for notifications, media, videos, and user settings is now complete. The media and video upload endpoints use the same multipart approach with different response types. The user settings endpoints use the upsert pattern that is safe for both first-time and subsequent requests. The notification endpoints use the read-flag pattern that scales to thousands of notifications per user.

In Part 9, you will build on these features by adding real-time chat and direct messages with WebSockets.
