# AGENTS.md — Instructions for AI Agents Working on FerrisFeed

## First Steps (Every Session)

1. **Read CONTEXT.md** — Contains complete project state, architecture, API endpoints, known issues.
2. **Check build** — `cargo build -p ferrisfeed-backend`
3. **Check tests** — `cargo test -p ferrisfeed-tests` (requires running server)

## Project Conventions

### Code Style
- **Rust 2021 edition** — Use modern syntax
- **`String` for all IDs** — Never `Uuid` type in structs, always `String`
- **Non-macro SQLx** — Use `sqlx::query_as::<_, Struct>(SQL).bind().fetch_*()` pattern
- **Error handling** — Return `(StatusCode, String)` tuples, map errors with `.map_err()`
- **No unwrap() in production code** — Use `.ok_or()` or `.map_err()`

### Route Registration
```rust
// Axum 0.8 syntax — use {param} not :param
.route("/users/{id}", get(handler))

// Root-level routes use .merge() not .nest("/")
Router::new()
    .merge(ap_routes)   // ✓
    .nest("/", ap)      // ✗ Panics at runtime
```

### Database Queries
```rust
// Always cast UUID columns to text if needed
SELECT id::text, title FROM posts

// Use parameterized queries
sqlx::query_as::<_, PostRow>("SELECT ... WHERE id = $1")
    .bind(&id)
    .fetch_one(&pool)
    .await?;
```

### Module Structure
Each module follows this pattern:
```rust
// Request/Response types
#[derive(Deserialize)]
pub struct CreateXRequest { ... }

#[derive(Serialize)]
pub struct XResponse { ... }

// Internal row type
#[derive(FromRow)]
struct XRow { ... }

// Handler functions
pub async fn create(
    State(pool): State<PgPool>,
    Json(req): Json<CreateXRequest>,
) -> Result<Json<XResponse>, (StatusCode, String)> { ... }

// Unit tests
#[cfg(test)]
mod tests { ... }
```

## Common Tasks

### Adding a New Endpoint
1. Create `backend/src/feature.rs` with request/response types
2. Add `mod feature;` to `main.rs`
3. Add `.route("/feature", get/post(handler))` to `api_routes`
4. Add table to `migrations/000_clean_schema.sql` if needed
5. Add test to `tests/integration/api_tests.rs`

### Adding a New Table
1. Add CREATE TABLE to `migrations/000_clean_schema.sql`
2. Use `TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text` for IDs
3. Add indexes with `CREATE INDEX IF NOT EXISTS`
4. Add struct to relevant module with `#[derive(FromRow)]`

### Fixing FK Violations
The server uses hardcoded user IDs. To fix:
1. Register a user via `POST /api/auth/register`
2. Use returned `user_id` in subsequent requests
3. Or make the column nullable: `author_id TEXT REFERENCES users(id) ON DELETE SET NULL`

## Test Pattern

```rust
#[tokio::test]
async fn test_feature() {
    let client = reqwest::Client::new();
    
    // Setup: create required resources
    let resp = client.post(&format!("{}/api/resource", BASE_URL))
        .json(&json!({...}))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    
    // Verify response structure
    let body: Value = resp.json().await.unwrap();
    assert!(body["id"].is_string());
}
```

## Debugging

### Server Won't Start
- Check PostgreSQL: `pg_isready`
- Check DATABASE_URL: `echo $DATABASE_URL`
- Check migrations: Look for panics in `sqlx::migrate!()`

### 500 Errors
- Check server logs (stderr)
- Common causes: FK violations, missing columns, type mismatches
- Test with curl first to see raw error message

### Test Failures
- Most failures are FK violations (author_id doesn't exist)
- Fix by registering users first in test setup
- Or make FK columns nullable in schema

## File Locations

| What | Where |
|------|-------|
| Server entry | `backend/src/main.rs` |
| All handlers | `backend/src/*.rs` |
| Database schema | `migrations/000_clean_schema.sql` |
| Integration tests | `tests/integration/api_tests.rs` |
| Frontend skeleton | `frontend/src/app.rs` |
| Dependencies | `backend/Cargo.toml` |
| Project context | `CONTEXT.md` (start here) |
