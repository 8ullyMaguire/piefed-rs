# PieFed Rust Port — Master Prompt

## Goal

One-to-one port of Python PieFed (Flask + SQLAlchemy + PostgreSQL + Redis + Celery + ActivityPub) to Rust (Axum + SQLx + PostgreSQL). The result must be a fully functional, deployable backend that matches Python PieFed v1.7.0 feature-for-feature.

**No stubs. No placeholders. No hardcoded user IDs. Every endpoint must work in production.**

---

## Source Material

- **Python reference:** `~/code/python/pyfedi/` (tag v1.7.0 = commit b6f4345ed4)
- **Rust target:** `/path/to/piefed-rs/`
- **Forgejo repo:** `git.polarisocial.xyz/hirrolot/piefed-rs.git`
- **Release history:** `~/code/python/pyfedi/releases.md` (v1.0 through v1.7)

---

## Technology Mapping

| Python | Rust | Crate |
|--------|------|-------|
| Flask | Axum 0.8 | `axum` |
| SQLAlchemy | SQLx 0.8 (raw SQL, type-safe) | `sqlx` (postgres, uuid, chrono, migrate) |
| Alembic | sqlx::migrate! | `sqlx::migrate!` |
| Flask-Login + JWT + passkeys | axum-login + JSON Web Tokens + WebAuthn | `axum-login` 0.18, `jsonwebtoken` 9, `webauthn-rs` 0.5 |
| Password hashing | Argon2 | `argon2` 0.5 |
| Sessions | tower-sessions (Redis store) | `tower-sessions` 0.14, `tower-sessions-redis-store` 0.14 |
| Celery + Redis | apalis (Postgres + Redis + cron) | `apalis` 0.7 |
| Flask-Caching (Redis) | moka (in-memory) + Fred (Redis) | `moka` 0.12, `fred` 10 |
| Jinja2 | Askama (template engine) | `askama` 0.13 |
| Flask-WTF (CSRF) | tower-http middleware | `tower-http` 0.6 (cors, trace, compression, timeout) |
| Flask-Babel (i18n) | i18n crate | (TBD — `fluent` or `rust-i18n`) |
| SQLAlchemy-Searchable | PostgreSQL full-text search | sqlx raw queries |
| Flask-WTF forms | garde (validation) | `garde` 1 |
| ActivityPub federation | activitypub-federation | `activitypub_federation` 0.6 |
| Rate limiting | axum-governor | `axum-governor` 2 |
| Error handling | thiserror + anyhow | `thiserror` 2, `anyhow` 1 |
| Email (SMTP) | lettre | `lettre` 0.11 |
| Markdown rendering | pulldown-cmark + ammonia (sanitizer) | `pulldown-cmark` 0.12, `ammonia` 4 |
| File uploads | multer | `multer` 3 |
| API docs | utoipa (OpenAPI) | `utoipa` 5 |
| Observability | tracing + tracing-subscriber | `tracing` 0.1, `tracing-subscriber` 0.3 |
| Config | config crate | `config` 0.15 |
| HTTP client | reqwest | `reqwest` 0.12 |
| Date/time | chrono | `chrono` 0.4 |
| UUIDs | uuid (v4, v7) | `uuid` 1 |
| Testing coverage | cargo-tarpaulin | `cargo-tarpaulin` 0.31 |

### Cargo.toml (core dependencies)
```toml
[dependencies]
# Web framework
axum = "0.8"
tower = "0.4"
tower-http = { version = "0.6", features = ["cors", "trace", "compression", "timeout"] }

# Auth & sessions
axum-login = "0.18"
tower-sessions = "0.14"
tower-sessions-redis-store = "0.14"
jsonwebtoken = "9"
argon2 = "0.5"
webauthn-rs = "0.5"

# Database
sqlx = { version = "0.8", features = ["postgres", "runtime-tokio-rustls", "uuid", "chrono", "migrate"] }

# Background jobs
apalis = { version = "0.7", features = ["postgres", "redis", "cron"] }

# Caching & Redis
moka = { version = "0.12", features = ["future"] }
fred = "10"

# Federation
activitypub_federation = "0.6"

# Rate limiting
axum-governor = "2"

# Serialization & validation
serde = { version = "1", features = ["derive"] }
serde_json = "1"
garde = "1"

# Error handling
thiserror = "2"
anyhow = "1"

# Observability
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }

# Email
lettre = { version = "0.11", features = ["tokio1-native-tls"] }

# Utilities
config = "0.15"
reqwest = { version = "0.12", features = ["json"] }
chrono = { version = "0.4", features = ["serde"] }
uuid = { version = "1", features = ["v4", "v7", "serde"] }
pulldown-cmark = "0.12"
ammonia = "4"
multer = "3"
askama = "0.13"
utoipa = { version = "5", features = ["axum"] }

[dev-dependencies]
cargo-tarpaulin = "0.31"
```

---

## Non-Negotiable Requirements

### 1. Auth Middleware (FIRST PRIORITY)
- Every protected endpoint MUST validate the JWT/token before processing
- No endpoint may use a hardcoded user ID
- Token extraction from `Authorization` header or session cookie
- Return 401 Unauthorized for missing/invalid tokens
- Public endpoints (register, login, health, RSS, WebFinger) must work without auth

### 2. Feature Completeness
Implement ALL 44 features from Python PieFed v1.7.0. Do not skip any. Do not stub any. The feature list:

**Core (must work):**
- User registration, login, logout, password reset
- JWT/session auth with middleware on all protected routes
- Community CRUD, membership (join/leave), settings
- Post CRUD (create, read, edit, delete, lock, feature, pin)
- Comment CRUD (create, read, edit, delete)
- Voting (upvote/downvote) with quota enforcement
- Reactions (emoji)
- Polls (create, vote, close)
- Favorites (toggle, list)
- Tags (create, assign, list)
- Hashtags (auto-extract, trending)
- Events (create, list, RSVP)
- Scheduled posts (create, list, cancel)
- Search (posts, communities, users — full-text)
- User profiles (view, edit, pronouns)
- User settings (update, get)
- User following (follow, unfollow, list)
- Notifications (list, mark read, mark all read, preferences)
- Chat (create conversation, send message, list messages — **persisted to database**)
- Media upload (images, files)
- Video upload
- Modlog (all moderation actions logged)
- Instance blocking (block/unblock instances)

**Federation (must work):**
- ActivityPub: full inbox/outbox, actor endpoints, follow/accept/reject, post/comment/activity delivery, federation with other PieFed/Lemmy/Mastodon instances
- WebFinger: `/.well-known/webfinger` for actor discovery
- NodeInfo: `/.well-known/nodeinfo` descriptor

**Admin (must work):**
- Instance settings (name, description, rules)
- User management (view, ban, unban, change role)
- Community management (view, remove, approve)
- Reports (post, comment, message — create, list, resolve)
- Domain warnings
- Strict allowlist mode
- Allowed/blocked instances list

**Infrastructure (must work):**
- Background tasks (scheduled post publishing, notification delivery, federation delivery, cleanup jobs)
- Caching layer (hot posts, trending, search results)
- Rate limiting
- CORS configuration
- Proper error responses (no SQL errors leaked to clients)
- Pagination on all list endpoints (cursor-based or offset)

### 3. Test Coverage
- **Unit tests** for every module (target: 90%+ line coverage)
- **Integration tests** for every API endpoint (34+ tests minimum, matching Python test suite)
- **E2E tests** with Playwright for critical flows (register → login → create community → post → comment → vote)
- Every test must pass before moving to the next phase
- Use `cargo-tarpaulin` for coverage reporting

### 4. No Hardcoded Values
- User IDs from JWT/session, never hardcoded
- Database URL from `DATABASE_URL` env var
- Port from `PORT` env var (default 8006)
- Redis URL from `REDIS_URL` env var (if using Redis)
- Domain from `DOMAIN` env var (for ActivityPub, WebFinger)

### 5. Error Handling
- All database errors wrapped in proper HTTP error responses
- No raw SQL errors sent to clients
- Structured error types with thiserror
- Proper HTTP status codes (400, 401, 403, 404, 409, 422, 500)

---

## Phase Structure

Work in stages matching Python PieFed releases. **Do not proceed to the next phase until the current phase has full test coverage and all endpoints work without stubs.**

### Phase 0: Skeleton (v0.1.0)
- Workspace structure (backend/, frontend/, migrations/)
- Database schema (all 29+ tables)
- Health endpoint
- Hello world API + frontend
- Git init, commit, tag v0.1.0

### Phase 1: Auth + Users (v1.0)
- User registration, login, logout
- Password hashing (Argon2)
- JWT/session management
- Auth middleware (validate on all protected routes)
- User profiles, settings
- Unit + integration tests for all auth flows
- **Gate:** All auth tests pass, no hardcoded user IDs

### Phase 2: Communities (v1.1)
- Community CRUD, membership, settings
- Community moderation (join/leave/approve)
- Unit + integration tests
- **Gate:** Community tests pass

### Phase 3: Posts + Comments (v1.2)
- Post CRUD (create, read, edit, delete, lock, feature, pin)
- Comment CRUD (create, read, edit, delete)
- Voting (upvote/downvote) with quota
- Unit + integration tests
- **Gate:** Post/comment/vote tests pass

### Phase 4: Features (v1.3)
- Reactions, polls, favorites, tags, hashtags
- Events, scheduled posts
- Search (full-text)
- Unit + integration tests
- **Gate:** All feature tests pass

### Phase 5: Social (v1.4)
- User following, profiles
- Notifications (with preferences)
- Chat (database-persisted)
- Media/video upload
- Unit + integration tests
- **Gate:** Social feature tests pass

### Phase 6: Federation (v1.5)
- ActivityPub (full inbox/outbox, follow protocol, delivery)
- WebFinger
- NodeInfo
- Federation tests (mock or real instances)
- **Gate:** Federation tests pass, can communicate with other instances

### Phase 7: Admin + Moderation (v1.6)
- Admin endpoints (instance settings, user management)
- Report system (create, list, resolve)
- Modlog (all actions)
- Domain warnings, allowlist mode
- Unit + integration tests
- **Gate:** Admin/mod tests pass

### Phase 8: Infrastructure (v1.7)
- Background tasks (Celery equivalent)
- Caching layer
- Rate limiting
- i18n
- Docker support
- **Gate:** All 44 features working, full test suite passing

---

## Deployment Target

- **Server:** Orange Pi 5 (192.168.1.X)
- **Port:** 8006 (DO NOT CHANGE)
- **User:** orangepi
- **Database:** PostgreSQL on localhost
- **Systemd service** for the backend
- **Build:** `cargo build --release` (~36s on Pi)

---

## Commit Requirements

- One commit per working increment
- Conventional commits (`feat:`, `fix:`, `docs:`, `test:`)
- Each commit must be reviewable in <10 minutes
- Every commit must compile and pass existing tests
- Tag each phase completion (v0.1.0, v1.0, v1.1, ..., v1.7)

---

## What "Done" Looks Like

When this port is complete:
1. All 44 Python PieFed v1.7.0 features work in Rust
2. Full test suite passes (unit + integration + E2E)
3. Deployable on Orange Pi with systemd
4. Can federate with other ActivityPub instances
5. No stubs, no placeholders, no hardcoded user IDs
6. Auth middleware on every protected endpoint
7. Chat persists to database
8. Background tasks run (scheduled posts, notifications, federation)
9. Caching layer reduces DB load
10. Error responses are structured, not raw SQL
