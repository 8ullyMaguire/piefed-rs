# ARCHITECTURE.md — Technical Design of FerrisFeed

## System Overview

FerrisFeed is a federated social media backend implementing a subset of the ActivityPub protocol, designed to be compatible with the PieFed/Lemmy ecosystem and the Photon SvelteKit frontend.

```
┌─────────────────────────────────────────────────────────────────┐
│                        Client Layer                             │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐  ┌──────────┐       │
│  │ Photon   │  │ Mobile   │  │ Other AP │  │ RSS      │       │
│  │ (Svelte) │  │ Apps     │  │ Clients  │  │ Readers  │       │
│  └────┬─────┘  └────┬─────┘  └────┬─────┘  └────┬─────┘       │
│       │              │              │              │             │
├───────┼──────────────┼──────────────┼──────────────┼─────────────┤
│       │         API Layer (Axum)     │              │             │
│       │              │              │              │             │
│  ┌────▼──────────────▼──────────────▼──────────────▼─────┐      │
│  │                    Router                              │      │
│  │  /api/*        /user/*        /.well-known/*    /community/*│
│  │  (REST)        (AP)           (WebFinger)       (RSS)      │
│  └────────────────────┬───────────────────────────────────┘      │
│                       │                                         │
├───────────────────────┼─────────────────────────────────────────┤
│                  Service Layer                                  │
│  ┌─────────┐  ┌─────────┐  ┌─────────┐  ┌─────────┐           │
│  │ Auth    │  │ Posts   │  │ Comms   │  │ Fed     │           │
│  │ (argon2)│  │ (CRUD)  │  │ (CRUD)  │  │ (AP)    │           │
│  └────┬────┘  └────┬────┘  └────┬────┘  └────┬────┘           │
│       │              │              │              │             │
├───────┼──────────────┼──────────────┼──────────────┼─────────────┤
│                  Data Layer                                     │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │              PostgreSQL (SQLx 0.8)                       │    │
│  │  31 tables  │  TEXT PKs  │  UUID defaults  │  Indexes  │    │
│  └─────────────────────────────────────────────────────────┘    │
└─────────────────────────────────────────────────────────────────┘
```

## Module Responsibilities

### Core Modules
| Module | Responsibility | State Type |
|--------|---------------|------------|
| `auth` | User registration, login, password hashing | `PgPool` |
| `community` | Community CRUD | `PgPool` |
| `post` | Post CRUD | `PgPool` |
| `comment` | Comment CRUD | `PgPool` |
| `voting` | Upvote/downvote posts | `PgPool` |

### Feature Modules
| Module | Responsibility | State Type |
|--------|---------------|------------|
| `reaction` | Emoji reactions (toggle) | `PgPool` |
| `poll` | Poll creation and voting | `PgPool` |
| `search` | Full-text search | `PgPool` |
| `tag` | Tag system | `PgPool` |
| `hashtag` | Trending hashtags | `PgPool` |
| `event` | Events with dates | `PgPool` |
| `favorite` | Bookmark/favorite | `PgPool` |
| `scheduled_post` | Future post scheduling | `PgPool` |

### User Modules
| Module | Responsibility | State Type |
|--------|---------------|------------|
| `profile` | User profiles, pronouns, following | `PgPool` |
| `user_settings` | Theme, language, email prefs | `PgPool` |
| `notification` | User notifications | `PgPool` |

### Media Modules
| Module | Responsibility | State Type |
|--------|---------------|------------|
| `media` | Image upload (multipart) | `PgPool` |
| `video` | Video upload | `PgPool` |

### Federation Modules
| Module | Responsibility | State Type |
|--------|---------------|------------|
| `activitypub` | AP actors, WebFinger | `PgPool` |
| `rss` | RSS feed generation | `PgPool` |

### Admin Modules
| Module | Responsibility | State Type |
|--------|---------------|------------|
| `instance` | Instance blocking | `PgPool` |
| `modlog` | Moderation log | `PgPool` |
| `community_settings` | Private/NSFW settings | `PgPool` |

### Chat Module
| Module | Responsibility | State Type |
|--------|---------------|------------|
| `chat` | WebSocket + REST chat | `ChatState` |

## Data Flow

### Post Creation
```
Client → POST /api/posts
  ↓
post::create(State(pool), Json(req))
  ↓
INSERT INTO posts (title, body, community_id, author_id)
  ↓
RETURNING id, title, body, ...
  ↓
Json(PostResponse { id, title, ... })
  ↓
Client ← 200 OK + JSON
```

### Voting
```
Client → POST /api/vote
  ↓
voting::vote(State(pool), Json(req))
  ↓
INSERT INTO votes (post_id, user_id, value)
  ON CONFLICT (post_id, user_id) DO UPDATE SET value = $3
  ↓
SELECT post_id, SUM(value) as score FROM votes WHERE post_id = $1
  ↓
Json(VoteResponse { post_id, score, user_vote })
  ↓
Client ← 200 OK + JSON
```

### Authentication (Placeholder)
```
Client → POST /api/auth/register
  ↓
auth::register(State(pool), Json(req))
  ↓
hash_password(req.password) → argon2 hash
  ↓
INSERT INTO users (username, email, password_hash)
  ↓
RETURNING id, username
  ↓
Json(AuthResponse { user_id, username, token: "token-{id}" })
  ↓
Client ← 200 OK + JSON
```

## Schema Design Principles

1. **TEXT Primary Keys** — All IDs are `TEXT DEFAULT gen_random_uuid()::text`. Avoids UUID↔String conversion, simplifies serialization.

2. **Explicit Foreign Keys** — All relationships use `REFERENCES ... ON DELETE CASCADE/SET NULL`.

3. **Timestamps** — `created_at TIMESTAMPTZ DEFAULT NOW()` on all tables. `updated_at` on mutable tables.

4. **Soft Deletes** — Not implemented yet. Current deletes are hard deletes.

5. **Indexes** — Created for all foreign keys and common query patterns.

## Route Architecture

```
/                           # Hello world
/api/                       # Main API (nest)
├── /health                 # GET health check
├── /auth/                  # Authentication
│   ├── /register           # POST register
│   └── /login              # POST login
├── /communities/           # Community CRUD
│   ├── /                   # GET list, POST create
│   └── /{id}/settings/     # GET/POST settings
├── /posts/                 # Post CRUD
│   ├── /                   # GET list, POST create
│   ├── /move               # POST move between comms
│   ├── /schedule           # POST schedule future
│   └── /scheduled          # GET list scheduled
├── /vote                   # POST vote
├── /comments/              # Comment CRUD
│   └── /                   # GET list, POST create
├── /reactions/             # Emoji reactions
├── /polls/                 # Polls
├── /search                 # GET search
├── /tags/                  # Tag system
├── /hashtags/              # Hashtag system
├── /events/                # Events
├── /media/                 # Media upload
├── /video/                 # Video upload
├── /notifications/         # Notifications
├── /settings/              # User settings
├── /modlog                 # Mod log
├── /admin/                 # Admin functions
│   └── /instance/          # Instance blocking
├── /user/                  # User profiles
│   └── /{username}/        # GET profile
├── /favorites/             # Favorites
└── /chat/                  # Chat (separate nest)
    ├── /ws                 # WebSocket
    ├── /conversations      # POST create
    └── /messages           # POST send, GET list

/user/{username}            # AP actor (merge)
/community/{name}           # AP community (merge)
/.well-known/webfinger      # WebFinger (merge)
/community/{name}/rss       # RSS feed (merge)
```

## State Management

### PgPool (Most handlers)
```rust
let pool = PgPoolOptions::new()
    .max_connections(5)
    .connect(&database_url)
    .await?;

// Passed to router
Router::new()
    .route("/endpoint", handler)
    .with_state(pool.clone())
```

### ChatState (Chat module)
```rust
pub type ChatState = Arc<RwLock<HashMap<String, broadcast::Sender<String>>>>;

pub fn new_chat_state() -> ChatState {
    Arc::new(RwLock::new(HashMap::new()))
}

// Separate router with different state
let chat_routes = Router::new()
    .route("/ws", get(chat::ws_handler))
    .with_state(chat_state);
```

## Error Handling Pattern

```rust
pub async fn handler(
    State(pool): State<PgPool>,
    Json(req): Json<Request>,
) -> Result<Json<Response>, (StatusCode, String)> {
    // Database errors
    let result = sqlx::query("...")
        .bind(&param)
        .execute(&pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    
    // Not found
    let item = sqlx::query_as::<_, Row>("...")
        .fetch_optional(&pool)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "Not found".to_string()))?;
    
    Ok(Json(Response { ... }))
}
```

## Testing Strategy

### Unit Tests (in each module)
- Test request deserialization
- Test response serialization
- Test helper functions

### Integration Tests (tests/integration/)
- Test API endpoints with real HTTP requests
- Require running server on localhost:8080
- Use reqwest for HTTP client
- Test response status codes and JSON structure

### Test Data Setup
```rust
// Create prerequisite resources
let community = client.post("/api/communities")
    .json(&json!({"name": "test", "title": "Test"}))
    .send().await.unwrap().json::<Value>().await.unwrap();

// Use returned ID
let post = client.post("/api/posts")
    .json(&json!({"title": "Test", "community_id": community["id"]}))
    .send().await.unwrap().json::<Value>().await.unwrap();
```

## Performance Considerations

1. **Connection Pool** — Max 5 connections, configurable via `DB_POOL_SIZE`
2. **Query Limits** — Most list endpoints hardcode `LIMIT 50`
3. **No Caching** — All queries hit database directly
4. **No Pagination** — No offset/limit parameters yet

## Security Notes

1. **Placeholder Auth** — No real JWT/session validation
2. **No Rate Limiting** — All endpoints unlimited
3. **No Input Validation** — No length/format checks
4. **CORS Open** — `Allow-Origin: *` for development
5. **No HTTPS** — Plain HTTP on port 8080

## Deployment

### Local Development
```bash
DATABASE_URL="postgres://postgres@localhost/ferrisfeed_test" cargo run -p ferrisfeed-backend
```

### Production (Future)
- Add JWT validation
- Add rate limiting
- Add Redis caching
- Add HTTPS (reverse proxy)
- Add background job worker
- Add metrics/monitoring
