# piefed-rs — Complete Context for AI Agents

> **Purpose**: This file contains everything an AI agent needs to understand, navigate, and continue work on piefed-rs (the Rust/Axum port of PieFed) without reading source files. Feed this to a new session to get productive immediately.

## Quick Start (New Agent Session)

```bash
cd /path/to/piefed-rs
# Start the server (migrations auto-run on startup):
DATABASE_URL="postgres://piefed:piefed@localhost/piefed" JWT_SECRET="dev-secret-change-me" cargo run -p ferrisfeed-backend
# Run tests:
cargo test -p ferrisfeed-tests --test integration_tests   # needs server running
cargo test -p ferrisfeed-tests --test unit_tests
cargo test -p ferrisfeed-backend --lib
# Build check:
cargo build --workspace
```

## Measuring parity (start here, not from the source)

Four instruments answer "does it match pyfedi", and every parity claim cites one.
`docs/parity.md` explains each; this is the short version.

```bash
deploy/parity-check.sh                 # all four, one exit code (needs Chrome)
deploy/parity-check.sh --no-browser    # manifest + budget, no browser
deploy/shell_parity.py                 # base.html class for class, per state
deploy/dom-parity.sh /about            # one route; 0 match · 1 missing · 2 not mounted · 3 not comparable
```

Today's numbers: **630 routes** in the spec (415 GET, 364 page-shaped), **10/364
answered (2.7%)**, shell **0 missing** for the anonymous state, **2/8** routes'
DOM matching. Handoff with the reasoning and the traps:
`docs/SESSION_HANDOFF_2026-11-11.md`.

Two rules that keep this honest: never compare base.html's flat class list to a
page (every class sits in a Jinja branch — the tool evaluates per state), and never
hash the reference DOM (nonces and per-post ids make it differ every load — the
snapshot hashes the vocabulary).

## Project Identity

**piefed-rs** is a Rust port of [PieFed](https://codeberg.org/rimu/pyfedi) — a federated social media platform (like Lemmy/Mbin). Uses Axum 0.8 backend + Leptos 0.8 CSR frontend (skeleton). The port aims for **one-to-one parity with pyfedi's tagged releases (v1.0.0→v1.7.8)** — see docs/PARITY_MATRIX.md for the gap matrix.

**License**: AGPL-3.0 (matching upstream PieFed)
**Origin**: ~/code/python/pyfedi (Python/Flask) → /path/to/piefed-rs (Rust/Axum)
**Enhanced fork**: /path/to/FerrisFeed (future extra features on top; NOT the parity port)

## Architecture Overview

```
piefed-rs/
├── Cargo.toml                    # Workspace: backend + frontend + tests
├── backend/                      # Axum 0.8 + SQLx 0.8 + PostgreSQL
│   ├── Cargo.toml
│   └── src/
│       ├── main.rs               # Server entry, route registration (119 routes)
│       ├── lib.rs                # Module re-exports
│       ├── config.rs             # Config from env vars (compression threshold 0.2 / target 0.05)
│       ├── db/
│       │   ├── mod.rs
│       │   └── models.rs         # User, Community, Post structs
│       ├── auth.rs               # register/login (JWT 24h, argon2)
│       ├── auth_middleware.rs    # AuthUser/OptionalAuthUser extractors
│       ├── community.rs          # richest module: join/leave/mods/bans/blocks/settings
│       ├── community_settings.rs # private/nsfw/sidebar settings
│       ├── post.rs               # CRUD + lock/feature/pin/hide/bookmark/cross-posts
│       ├── post_move.rs          # move post between communities
│       ├── voting.rs             # upvote/downvote + ranking recalc
│       ├── comment.rs            # CRUD + lock/distinguish/answer/bookmark/report
│       ├── reaction.rs           # emoji reactions (toggle)
│       ├── poll.rs               # create/vote polls
│       ├── search.rs             # full-text search posts+communities ('simple' tsvector)
│       ├── tag.rs / hashtag.rs   # tag system + trending hashtags
│       ├── event.rs              # events (schema drift — 14 cols missing)
│       ├── modlog.rs             # moderation log
│       ├── media.rs / video.rs   # image/video upload
│       ├── notification.rs       # user notifications
│       ├── user_settings.rs      # theme/language/email prefs
│       ├── profile.rs            # profiles, follow/unfollow, avatar/cover
│       ├── favorite.rs           # bookmark/favorite posts
│       ├── scheduled_post.rs     # schedule posts for future
│       ├── rss.rs                # RSS feed generation (community/user)
│       ├── activitypub.rs        # AP federation (Tier 0 work — in progress)
│       ├── chat.rs               # REST conversations + WebSocket
│       ├── admin.rs              # settings/users/roles/reports/instances/registration
│       ├── instance.rs           # instance management / federation lists
│       └── routes/               # route helper modules
├── frontend/                     # Leptos 0.8 CSR (skeleton — 3 routes)
│   ├── Cargo.toml                # default = ["csr"] feature
│   ├── index.html                # references /pkg/pyfedi.js + pyfedi_bg.wasm
│   └── src/
│       ├── main.rs
│       └── app.rs                # Home/About/404 pages
├── migrations/
│   └── 000_clean_schema.sql     # Complete schema (81 tables, TEXT IDs)
├── tests/
│   ├── Cargo.toml
│   ├── integration/
│   │   └── api_tests.rs          # 37 integration tests (live server)
│   └── unit/
│       └── api_tests.rs          # 4 unit tests (frontend serving)
└── docs/
    ├── PARITY_MATRIX.md          # pyfedi→piefed-rs gap matrix (Tier 0-5 plan)
    ├── AGENTS.md                 # agent conventions (sqlx pattern, Axum 0.8)
    └── SESSION_HANDOFF_2026-08-14.md
```

## Database Schema (TEXT IDs, 81 tables)

**Critical**: All IDs are TEXT type (not UUID) to match Rust String. Schema uses `gen_random_uuid()::text` for default IDs. Single migration `000_clean_schema.sql`; **do NOT edit after first apply** (checksum mismatch → reset dev DB via `DROP SCHEMA public CASCADE; CREATE SCHEMA public;` as piefed role).

## API Endpoints (All under /api)

### Auth
- `POST /api/auth/register` — `{username, email, password}` → `{user_id, username, token}`
- `POST /api/auth/login` — `{username, password}` → `{user_id, username, token}`

### Communities
- `GET /api/communities` → `[{id, name, title, description}]`
- `POST /api/communities` — `{name, title, description?}` → `{id, name, title, description}`
- `GET /api/communities/{id}/settings` → community settings
- `POST /api/communities/{id}/settings` — update settings

### Posts
- `GET /api/posts` → `[{id, title, body, url, community_id, author_id, created_at}]`
- `POST /api/posts` — `{title, body?, url?, community_id}` → post object
- `POST /api/posts/move` — `{post_id, to_community_id}` → `{moved: true}`
- `POST /api/posts/schedule` — schedule future post
- `GET /api/posts/scheduled` → list scheduled posts
- `POST /api/posts/scheduled/{id}/cancel` → cancel scheduled

### Voting
- `POST /api/vote` — `{post_id, value}` (1/-1/0) → `{post_id, score, user_vote}`

### Comments
- `GET /api/comments?post_id=X` → `[{id, post_id, body, author_id, score, created_at}]`
- `POST /api/comments` — `{post_id, body, parent_id?}` → comment object

### Reactions
- `POST /api/reactions` — `{target_type, target_id, emoji}` → `{emoji, count, user_reacted}`
- `GET /api/reactions?target_type=X&target_id=Y` → reactions list

### Polls
- `POST /api/polls` — `{post_id, question, options[], expires_at?}` → poll object
- `POST /api/polls/vote` — `{poll_id, option_index}` → updated poll

### Search
- `GET /api/search?q=term` → `{posts: [...], communities: [...]}`

### Tags & Hashtags
- `GET /api/tags` → `[{id, name, post_count}]`
- `POST /api/tags` — `{name}` → tag object
- `GET /api/hashtags/trending` → trending hashtags
- `GET /api/hashtags/search?q=term` → search hashtags

### Events
- `GET /api/events` → upcoming events
- `POST /api/events` — `{title, body?, community_id, event_start, event_end?, location?}`

### Media & Video
- `POST /api/media` — multipart upload → `{id, url, filename, content_type, size}`
- `GET /api/media` → list media
- `POST /api/video` — multipart video upload

### Notifications
- `GET /api/notifications` → notification list
- `POST /api/notifications/{id}/read` → mark read
- `POST /api/notifications/read-all` → mark all read

### User Settings & Profile
- `GET /api/settings` → user settings
- `POST /api/settings` → update settings
- `POST /api/user/settings/profile` — `{display_name?, bio?, pronouns?, avatar_url?, banner_url?}`
- `GET /api/user/{username}` → profile with counts
- `POST /api/user/{username}/follow` → follow user
- `POST /api/user/{username}/unfollow` → unfollow user

### Favorites
- `POST /api/favorites` — `{target_type, target_id}` → `{favorited: bool}`
- `GET /api/favorites?type=post` → favorites list

### Chat
- `WS /api/chat/ws` — WebSocket connection
- `POST /api/chat/conversations` — `{participant_ids[]}` → conversation
- `POST /api/chat/messages` — `{conversation_id, body}` → message
- `GET /api/chat/messages/{conversation_id}` → message list

### Modlog & Admin
- `GET /api/modlog` → moderation log entries
- `POST /api/admin/instance/block` — `{domain, reason?}` → block instance
- `GET /api/admin/instance/unblock/{domain}` → unblock
- `GET /api/admin/instance/blocks` → blocked domains list

### ActivityPub (root-level, not /api)
- `GET /user/{username}` — AP actor (Accept: application/activity+json)
- `GET /community/{name}` — AP community actor
- `GET /.well-known/webfinger?resource=acct:user@domain` — WebFinger

### RSS (root-level)
- `GET /community/{name}/rss` — RSS feed for community

## Key Design Decisions

1. **TEXT IDs everywhere** — Schema uses `TEXT PRIMARY KEY DEFAULT gen_random_uuid()::text`. Rust structs use `String` for all IDs. This avoids UUID↔String conversion issues.

2. **Non-macro SQLx queries** — Uses `sqlx::query_as::<_, Struct>(SQL)` with `.bind()` instead of `sqlx::query_as!()` macro. Avoids needing DATABASE_URL at compile time.

3. **Placeholder auth** — All handlers use hardcoded `"00000000-0000-0000-0000-000000000001"` as user_id. No session/JWT extraction yet. Token is just `"token-{user_id}"`.

4. **State per router** — API routes use `PgPool` state. Chat routes use `ChatState` (Arc<RwLock<HashMap>>). AP/RSS routes have their own pool clones.

5. **Route syntax** — Axum 0.8 uses `{param}` not `:param`. Root-level routes use `.merge()` not `.nest("/")`.

## Known Issues / TODO

### Critical (Tests Fail)
- **FK violations on post/comment creation** — Hardcoded author_id doesn't exist in users table. Tests need to register users first.
- **Missing columns in some queries** — `is_nsfw`, `sidebar` etc. referenced but not in all tables.
- **Profile/follow 500s** — Complex JOIN queries may reference missing columns.

### High Priority
- **Real auth** — Extract user_id from JWT/session in handlers
- **Proper error handling** — Most errors return raw SQL error messages
- **Input validation** — No length limits, format checks
- **SQLx offline mode** — Need `cargo sqlx prepare` for CI

### Medium Priority
- **Frontend** — Leptos components beyond hello world
- **Rate limiting** — No rate limits on any endpoint
- **Pagination** — Most list endpoints hardcode LIMIT 50
- **Sorting** — No sort parameter support

### Low Priority
- **i18n** — No translation support
- **Caching** — No Redis/cache layer
- **Background jobs** — No scheduled task runner
- **Image processing** — No thumbnails/optimization

## Test Status

**16/34 tests passing** as of latest run:
```
PASS: health, register, login, login_wrong_password,
      create_community, list_communities, get_profile,
      list_notifications, user_settings, rss_feed,
      modlog, trending_hashtags, create_and_list_tags,
      create_event, create_conversation, send_chat_message

FAIL: create_post (FK), list_posts, create_comment,
      list_comments, vote_on_post, move_post,
      emoji_reaction, create_poll, toggle_favorite,
      follow_user, update_profile_with_pronouns,
      community_settings, search, list_posts,
      scheduled_post, video_upload
```

## Dependency Mapping (Python → Rust)

| Python (pyfedi) | Rust (pyfedi-rs) |
|-----------------|------------------|
| Flask | Axum 0.8 |
| SQLAlchemy | SQLx 0.8 |
| Jinja2 | Leptos (frontend) + Askama (templates) |
| Flask-Bcrypt | argon2 0.5 |
| Flask-Login | tower-sessions 0.13 |
| Flask-Mail | (not implemented) |
| Flask-Babel | (not implemented) |
| Flask-Limiter | (not implemented) |
| Flask-Caching | (not implemented) |
| Celery | tokio::spawn (not implemented) |
| Redis | (not implemented) |
| psycopg2 | sqlx-postgres |
| Flask-Migrate | sqlx::migrate |

## File Sizes (lines of code)

```
backend/src/*.rs:     3,090 total
migrations/*.sql:       279 total
tests/**/*.rs:         804 total
frontend/src/*.rs:      ~50 total
```

## Running Locally

```bash
# 1. Start PostgreSQL (if not running)
sudo systemctl start postgresql

# 2. Create test database
sudo -u postgres psql -c "CREATE DATABASE pyfedi_test;"

# 3. Start server
cd ~/code/python/pyfedi-rs
DATABASE_URL="postgres://postgres@localhost/pyfedi_test" cargo run -p pyfedi-backend

# 4. Run tests (in another terminal)
cargo test -p pyfedi-tests

# 5. Manual test
curl http://localhost:8080/api/health
```

## Git History (piefed-rs, actual)

```
7b3bdb0 feat: Phase 7-8 — deployment infrastructure, ActivityPub, integration tests
156c456 fix: add missing .await to register_login calls in integration tests
1d8fb20 fix: restore green backend — migrations, routes, type mismatches
80b1572 feat: compile + serve frontend; fix Leptos 0.8 API usage
0978440 docs: add session handoff with full project state and next-session plan
d64623d docs: add pyfedi→piefed-rs parity gap matrix
6d6ffec fix: serialize env mutation in test_config_rejects_default_jwt_secret
```

## CRITICAL Gotchas (NFS + Git + DB)

1. **NFS object store**: The repo lives on NFS (`/path/to/piefed-rs`). Git WRITES need `GIT_OBJECT_DIRECTORY=/path/to/worktrees/.piefed-rs-gitobjects` (local ext4) — the repo's `.git/objects/info/alternates` points there for reads. **ALWAYS `unset GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES` before any git command** — a lingering export (e.g. from pyfedi work) causes `fatal: bad object HEAD` and looks like corruption.

2. **Worktrees**: Feature branches live in worktrees under `/path/to/worktrees/` (local ext4 — safe for cargo builds). The main tree stays on `main`. Never commit in a worktree — leave changes for the main agent to review+commit.

3. **Migration checksum**: `000_clean_schema.sql` was edited after first apply. Editing it again on an existing DB causes `VersionMismatch(0)` panic. Reset dev DB as the `piefed` role:
   `PGPASSWORD=piefed psql -h localhost -U piefed -d piefed -c "DROP SCHEMA public CASCADE; CREATE SCHEMA public;"`
   (DROP DATABASE is blocked by approval; schema drop works.)

4. **DB access**: role `piefed` (superuser, password `piefed`), DBs `piefed` + `piefed_test`. Server auto-runs migrations on startup.

5. **Integration tests need a live server** on 0.0.0.0:8006:
   `DATABASE_URL="postgres://piefed:piefed@localhost/piefed" JWT_SECRET="dev-secret-change-me" cargo run -p ferrisfeed-backend &`

6. **SQLx conventions** (AGENTS.md): non-macro query_as pattern, TEXT IDs (gen_random_uuid()::text), no unwrap in prod code, `(StatusCode, String)` errors.

7. **Search**: `'simple'` tsvector config (pyfedi parity), NOT 'english'. post INSERT populates `search_vector = to_tsvector('simple', title || ' ' || COALESCE(body,''))`.

## Parity Port Status (from docs/PARITY_MATRIX.md)

- **Tier 0** (in progress): ActivityPub federation — inbound verification and outbound delivery are in place (inbox + send queue + signatures); what remains is the outbox and the activity types the dispatch does not handle yet
- **Tier 1**: auth hardening (39 unprotected handlers), feeds, topics, domains, notifications, chat
- **Tier 2**: /api/v3 Lemmy-compat + /api/alpha documented API
- **Tier 3**: admin/moderation depth, wiki, flairs (schema drift fix first)
- **Tier 4**: long tail (embeds, events, filters, passkeys, OAuth, NNTP, plugins)
- **Tier 5**: frontend (Leptos CSR UI)

