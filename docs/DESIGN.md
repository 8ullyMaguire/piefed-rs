# DESIGN.md — Design Decisions and Patterns in FerrisFeed

## Core Design Decisions

### 1. TEXT IDs Over UUID

**Decision**: Use `TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text` instead of native UUID columns.

**Rationale**:
- Rust structs use `String` for IDs throughout
- SQLx's `query_as` with `FromRow` expects SQL types to match Rust types
- UUID type in PostgreSQL requires `uuid::Uuid` in Rust or explicit `::text` casts
- TEXT is simpler, more flexible, and avoids type conversion overhead
- JSON serialization works naturally with String

**Trade-off**: Slightly larger storage (36 chars vs 16 bytes), but negligible for this use case.

### 2. Non-Macro SQLx Queries

**Decision**: Use `sqlx::query_as::<_, Struct>(SQL)` with `.bind()` instead of `sqlx::query_as!()` macro.

**Rationale**:
- Macro requires `DATABASE_URL` at compile time for type checking
- Non-macro works without database connection during build
- Simpler to understand and debug
- Can use SQLx offline mode with `cargo sqlx prepare`

**Trade-off**: No compile-time SQL validation, but runtime errors are caught early.

### 3. Placeholder Authentication

**Decision**: Hardcode `"00000000-0000-0000-0000-000000000001"` as user_id in all handlers.

**Rationale**:
- Allows rapid prototyping of features
- Focus on business logic first
- Auth can be added later by extracting from session/JWT

**Trade-off**: No real authorization, but enables development speed.

### 4. Separate State Types

**Decision**: Different routers have different state types (PgPool vs ChatState).

**Rationale**:
- Chat module needs WebSocket broadcast channels
- Most handlers just need database pool
- Axum enforces single state type per router
- Separate routers with `.nest()` or `.merge()` solve this

**Implementation**:
```rust
let api_routes = Router::new()...with_state(pool.clone());
let chat_routes = Router::new()...with_state(chat_state);
let app = Router::new()
    .nest("/api", api_routes)
    .nest("/api/chat", chat_routes);
```

### 5. Root-Level Merging

**Decision**: Use `.merge()` for ActivityPub and RSS routes instead of `.nest("/")`.

**Rationale**:
- Axum 0.8 panics with `nest("/")` at root level
- `.merge()` combines routers without path prefix
- AP routes need to be at `/user/{username}` not `/api/user/{username}`

**Implementation**:
```rust
let app = Router::new()
    .route("/", get(hello))
    .nest("/api", api_routes)
    .merge(ap_routes)      // /user/{username}
    .merge(rss_routes);    // /community/{name}/rss
```

## API Design Patterns

### Consistent Response Structure

All endpoints return JSON with consistent structure:
```json
{
  "id": "uuid-string",
  "field": "value",
  "created_at": "2024-01-01T00:00:00Z"
}
```

### Error Responses

Errors return HTTP status code + plain text message:
```rust
Err((StatusCode::NOT_FOUND, "User not found".to_string()))
```

Future: Return structured JSON errors with error codes.

### Query Parameters

List endpoints use query parameters:
```
GET /api/comments?post_id=abc&limit=20
GET /api/search?q=rust
GET /api/favorites?type=post
```

### Request Bodies

All POST/PUT endpoints use JSON request bodies:
```json
{
  "title": "Post Title",
  "body": "Content",
  "community_id": "uuid"
}
```

## Database Patterns

### UUID Generation

All tables use `gen_random_uuid()::text` for default IDs:
```sql
CREATE TABLE users (
    id TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text,
    ...
);
```

### Upsert Pattern

Votes and reactions use PostgreSQL upsert:
```sql
INSERT INTO votes (post_id, user_id, value)
VALUES ($1, $2, $3)
ON CONFLICT (post_id, user_id)
DO UPDATE SET value = $3
```

### Soft Deletes

Not implemented. Current pattern is hard deletes with `ON DELETE CASCADE`.

### Timestamp Handling

All tables have `created_at TIMESTAMPTZ DEFAULT NOW()`. Updated tables also have `updated_at`.

## Code Organization

### Module Pattern

Each feature module follows this structure:
```
module.rs
├── Request types (Deserialize)
├── Response types (Serialize)
├── Internal row types (FromRow)
├── Handler functions (pub async fn)
└── Unit tests (#[cfg(test)])
```

### Handler Signature

All handlers follow this pattern:
```rust
pub async fn handler(
    State(pool): State<PgPool>,
    // Optional: Path params, Query params, Json body
) -> Result<Json<ResponseType>, (StatusCode, String)> {
    // Implementation
}
```

### Query Pattern

All database queries follow this pattern:
```rust
let result = sqlx::query_as::<_, RowType>(
    r#"SQL with $1, $2 placeholders"#
)
    .bind(&param1)
    .bind(&param2)
    .fetch_one(&pool)  // or fetch_all, fetch_optional
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
```

## Frontend Integration

### Photon Compatibility

The backend is designed to work with the Photon SvelteKit frontend via the ThreadlightClient adapter. Key compatibility points:

1. **Auth endpoints** accept `{email, password}` (mapped from `{username, password}`)
2. **Post responses** include fields expected by `mapPost()` function
3. **Community responses** include fields expected by `mapCommunity()` function
4. **Comment responses** support nested structure expected by adapter

### API Versioning

All API endpoints are under `/api/` prefix. Future versions could use `/api/v2/` etc.

## Testing Philosophy

### Integration Tests Over Unit Tests

Focus on integration tests that verify:
1. HTTP status codes
2. Response JSON structure
3. Database state changes
4. Cross-endpoint workflows

### Test Isolation

Each test should be independent:
- Create own test data
- Use unique identifiers
- Clean up after itself (future)

### Test Helpers

Common patterns extracted to helpers (future):
```rust
async fn create_user(client: &Client, username: &str) -> Value { ... }
async fn create_community(client: &Client, name: &str) -> Value { ... }
async fn create_post(client: &Client, community_id: &str) -> Value { ... }
```

## Performance Patterns

### Connection Pooling

SQLx handles connection pooling:
```rust
let pool = PgPoolOptions::new()
    .max_connections(5)
    .connect(&database_url)
    .await?;
```

### Query Optimization

- Use `RETURNING` to avoid separate SELECT after INSERT
- Use `fetch_optional` when expecting 0-1 results
- Use `fetch_all` for list queries
- Add indexes on foreign keys and common query columns

### Future Optimizations

- Redis caching for hot queries
- Materialized views for complex aggregations
- Connection pool tuning
- Query result pagination

## Security Considerations

### Current State (Development)

- No authentication validation
- No rate limiting
- No input validation
- CORS wide open
- No HTTPS

### Production Requirements

1. **JWT Validation** — Extract user_id from Authorization header
2. **Rate Limiting** — Per-user and per-IP limits
3. **Input Validation** — Length limits, format checks, sanitization
4. **HTTPS** — TLS termination at reverse proxy
5. **SQL Injection** — Parameterized queries (already done)
6. **XSS** — Content sanitization for HTML output
7. **CSRF** — Token-based protection for web forms

## Migration Strategy

### Schema Evolution

Use SQLx migrations with versioned files:
```
migrations/
├── 000_clean_schema.sql
├── 001_add_feature_x.sql
├── 002_modify_feature_y.sql
```

### Breaking Changes

For breaking API changes:
1. Add new endpoint alongside old
2. Deprecate old endpoint
3. Remove old endpoint in next major version

## Future Architecture

### Planned Additions

1. **Redis Layer** — Caching, rate limiting, sessions
2. **Background Jobs** — Scheduled posts, federation, notifications
3. **WebSocket Hub** — Real-time updates for all users
4. **ActivityPub Full** — Send/receive activities, federation
5. **Admin Dashboard** — Moderation tools, analytics
6. **Image Processing** — Thumbnails, optimization, EXIF handling

### Microservice Potential

Current monolith could be split into:
- Auth service
- Post service
- Community service
- Federation service
- Media service
- Notification service

But premature optimization — keep monolith until scale demands it.

## Comparison with Python pyfedi

| Aspect | pyfedi (Python) | FerrisFeed (Rust) |
|--------|-----------------|------------------|
| Framework | Flask | Axum |
| ORM | SQLAlchemy | SQLx |
| Templates | Jinja2 | Leptos |
| Auth | Flask-Bcrypt | argon2 |
| Tasks | Celery | tokio::spawn (planned) |
| Cache | Redis | None (planned) |
| Federation | ActivityPub | ActivityPub (stubs) |
| DB | PostgreSQL | PostgreSQL |
| Frontend | Bootstrap | Leptos |

### Performance Expectations

Rust backend should be 10-100x faster than Python for:
- Request handling
- Database queries
- JSON serialization
- Memory usage

But currently limited by:
- No connection pooling tuning
- No caching layer
- No async task processing
