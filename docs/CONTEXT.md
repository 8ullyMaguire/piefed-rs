# pyfedi-rs — Complete Context for AI Agents

> **Purpose**: This file contains everything an AI agent needs to understand, navigate, and continue work on pyfedi-rs without reading source files. Feed this to a new session to get productive immediately.

## Quick Start (New Agent Session)

```bash
cd ~/code/python/pyfedi-rs
# Start the server:
DATABASE_URL="postgres://postgres@localhost/pyfedi_test" cargo run -p pyfedi-backend
# Run tests:
cargo test -p pyfedi-tests
# Build check:
cargo build -p pyfedi-backend
```

## Project Identity

**pyfedi-rs** is a Rust port of [PieFed](https://codeberg.org/rimu/pyfedi) — a federated social media platform (like Lemmy/Mbin). Uses Axum backend + Leptos frontend (skeleton). Targets full API compatibility with the Photon SvelteKit frontend via the ThreadlightClient adapter.

**License**: AGPL-3.0 (matching upstream PieFed)
**Origin**: ~/code/python/pyfedi (Python/Flask) → ~/code/python/pyfedi-rs (Rust/Axum)

## Architecture Overview

```
pyfedi-rs/
├── Cargo.toml                    # Workspace: backend + frontend + tests
├── backend/                      # Axum 0.8 + SQLx 0.8 + PostgreSQL
│   ├── Cargo.toml
│   └── src/
│       ├── main.rs               # Server entry, route registration (171 lines)
│       ├── lib.rs                # Module re-exports
│       ├── config.rs             # Config from env vars
│       ├── db/
│       │   ├── mod.rs
│       │   ├── models.rs         # User, Community, Post structs
│       │   └── schema.rs         # Doc comment only
│       ├── auth.rs               # register/login with argon2 hashing
│       ├── community.rs          # list/create communities
│       ├── community_settings.rs # private/nsfw/sidebar settings
│       ├── post.rs               # list/create posts
│       ├── post_move.rs          # move post between communities
│       ├── voting.rs             # upvote/downvote posts
│       ├── comment.rs            # list/create comments
│       ├── reaction.rs           # emoji reactions (toggle)
│       ├── poll.rs               # create/vote polls
│       ├── search.rs             # full-text search posts+communities
│       ├── tag.rs                # tag system
│       ├── hashtag.rs            # trending hashtags
│       ├── event.rs              # events with date/location
│       ├── modlog.rs             # moderation log
│       ├── media.rs              # image upload (multipart)
│       ├── video.rs              # video upload
│       ├── notification.rs       # user notifications
│       ├── user_settings.rs      # theme/language/email prefs
│       ├── profile.rs            # user profiles, pronouns, follow/unfollow
│       ├── favorite.rs           # bookmark/favorite posts
│       ├── scheduled_post.rs     # schedule posts for future
│       ├── rss.rs                # RSS feed generation
│       ├── activitypub.rs        # AP actor, community actor, WebFinger
│       └── chat.rs               # WebSocket + REST chat
├── frontend/                     # Leptos 0.8 (skeleton only)
│   ├── Cargo.toml
│   ├── index.html
│   └── src/
│       ├── main.rs
│       └── app.rs                # Hello world pages
├── migrations/
│   └── 000_clean_schema.sql     # Complete schema (279 lines)
├── tests/
│   ├── Cargo.toml
│   └── integration/
│       └── api_tests.rs          # 34 integration tests
└── .sqlx/                        # SQLx offline mode placeholder
```

## Database Schema (TEXT IDs)

**Critical**: All IDs are TEXT type (not UUID) to match Rust String. Schema uses `gen_random_uuid()::text` for default IDs.

### Tables (31 total)
```
users, communities, posts, votes, comments, comment_votes,
instance_blocks, tags, post_tags, events, mod_log, media,
notifications, user_settings, reactions, polls, poll_options,
poll_votes, hashtags, videos, conversations, conversation_members,
chat_messages, user_follows, community_settings, community_members,
favorites, scheduled_posts
```

### Key Relationships
```
users → posts (author_id)
users → comments (author_id)
communities → posts (community_id)
posts → votes (post_id)
posts → comments (post_id)
posts → reactions (target_id, target_type='post')
comments → reactions (target_id, target_type='comment')
users → user_follows (follower_id, following_id)
users → user_settings (user_id)
communities → community_settings (community_id)
```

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

## Git History

```
v0.1.0  feat: initial skeleton with hello world API + Leptos frontend
v1.0    feat: User auth, Community/Post CRUD, PostgreSQL with SQLx
v1.1    feat: Voting, comments, instance blocking, stability fixes
v1.2    feat: Search, tags, events, modlog
v1.3    feat: Media uploads, notifications, user settings
v1.4    feat: Emoji reactions, polls, hashtags
v1.5    feat: Post moving, video uploads, realtime chat (WebSocket)
v1.6    feat: Pronouns, profiles, user following, ActivityPub stubs, WebFinger
v1.7    feat: Favorites, scheduled posts, RSS feeds, advanced features
```

## Photon Frontend Compatibility

The photon frontend (~/code/js/photon) expects the Threadlight API format:
- `POST /api/v1/auth/login` with `{email, password}` (mapped from `{username, password}`)
- `GET /api/v1/posts` returns array of posts mapped through `mapPost()`
- `POST /api/v1/posts/{id}/like` with `{score}` for voting
- Comments returned as `{data: {items: [...]}}` or direct array

The ThreadlightClient adapter (photon/src/lib/api/threadlight/adapter.ts) handles the mapping between Photon's expected format and the backend responses.
