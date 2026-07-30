# pyfedi-rs API Reference

> **Auto-generated from Rust/Axum backend source** (2026-07-30)
> For comparison with the original Python PieFed API surface.

---

## Table of Contents

1. [Server Configuration](#1-server-configuration)
2. [Authentication](#2-authentication)
3. [API Endpoints — Complete Reference](#3-api-endpoints--complete-reference)
   - [3.1 Health & Root](#31-health--root)
   - [3.2 Auth (Register / Login)](#32-auth-register--login)
   - [3.3 Communities](#33-communities)
   - [3.4 Community Settings](#34-community-settings)
   - [3.5 Posts](#35-posts)
   - [3.6 Post Move (Moderation)](#36-post-move-moderation)
   - [3.7 Voting](#37-voting)
   - [3.8 Comments](#38-comments)
   - [3.9 Reactions (Emoji)](#39-reactions-emoji)
   - [3.10 Polls](#310-polls)
   - [3.11 Favorites](#311-favorites)
   - [3.12 Tags](#312-tags)
   - [3.13 Hashtags](#313-hashtags)
   - [3.14 Search](#314-search)
   - [3.15 Events](#315-events)
   - [3.16 Scheduled Posts](#316-scheduled-posts)
   - [3.17 Notifications](#317-notifications)
   - [3.18 User Settings](#318-user-settings)
   - [3.19 Profile & Following](#319-profile--following)
   - [3.20 Media Upload](#320-media-upload)
   - [3.21 Video Upload](#321-video-upload)
   - [3.22 Chat (WebSocket + REST)](#322-chat-websocket--rest)
   - [3.23 Modlog](#323-modlog)
   - [3.24 Instance Blocking (Admin)](#324-instance-blocking-admin)
   - [3.25 ActivityPub / WebFinger](#325-activitypub--webfinger)
   - [3.26 RSS Feeds](#326-rss-feeds)
4. [Database Schema](#4-database-schema)
5. [Source File Mapping](#5-source-file-mapping)
6. [Known Gaps & TODOs](#6-known-gaps--todos)
7. [Test Coverage](#7-test-coverage)

---

## 1. Server Configuration

| Property | Value |
|----------|-------|
| **Framework** | Axum 0.8 |
| **Database** | PostgreSQL (via sqlx 0.8) |
| **Auth** | Argon2 password hashing, opaque token format |
| **Default Port** | 8006 (env `PORT`) |
| **DB URL** | env `DATABASE_URL` (default: `postgres://localhost/pyfedi`) |
| **CORS** | Allow Any (all origins, methods, headers) |
| **Sessions** | tower-sessions with MemoryStore, 24h inactivity expiry |
| **Static Files** | `frontend/pkg/` via tower-http ServeDir (fallback) |
| **Chat** | In-memory broadcast channels (tokio::sync::broadcast) |
| **Migrations** | Auto-run on startup (`sqlx::migrate!`) |

### Environment Variables

| Variable | Default | Description |
|----------|---------|-------------|
| `PORT` | `8006` | HTTP listen port |
| `DATABASE_URL` | `postgres://localhost/pyfedi` | PostgreSQL connection string |

---

## 2. Authentication

### Token Format

Tokens are opaque strings: `token-{user_uuid}`.

Example: `token-550e8400-e29b-41d4-a716-446655440000`

### Auth Status

**⚠️ NO AUTH MIDDLEWARE ENFORCED.** Tokens are generated during register/login but are NOT validated on any protected endpoint. Many handlers use hardcoded placeholder user IDs (`00000000-0000-0000-0000-000000000001`) instead of extracting from session/token. Comments in code say `"// In production, get user_id from session"`.

### Password Hashing

- Algorithm: Argon2 (default parameters)
- Library: `argon2` crate v0.5
- Salt: Random per-password via `OsRng`

---

## 3. API Endpoints — Complete Reference

All API routes are prefixed with `/api/` unless otherwise noted.

### 3.1 Health & Root

#### `GET /`
- **Handler:** `hello`
- **Response:** `200` — `"Hello from pyfedi-rs!"` (plain text)

#### `GET /api/health`
- **Handler:** `health`
- **Response:**
```json
{
  "status": "ok",
  "version": "1.7.0",
  "name": "pyfedi-rs"
}
```

---

### 3.2 Auth (Register / Login)

#### `POST /api/auth/register`
- **Handler:** `auth::register`
- **Request Body:**
```json
{
  "username": "string (required, unique)",
  "email": "string (required, unique)",
  "password": "string (required)"
}
```
- **Response:** `200`
```json
{
  "user_id": "uuid-string",
  "username": "string",
  "token": "token-{user_id}"
}
```
- **Errors:** `409 CONFLICT` — duplicate username or email
- **Password Storage:** Argon2 hash

#### `POST /api/auth/login`
- **Handler:** `auth::login`
- **Request Body:**
```json
{
  "username": "string",
  "password": "string"
}
```
- **Response:** `200`
```json
{
  "user_id": "uuid-string",
  "username": "string",
  "token": "token-{user_id}"
}
```
- **Errors:** `401 UNAUTHORIZED` — invalid credentials

---

### 3.3 Communities

#### `GET /api/communities`
- **Handler:** `community::list`
- **Query Params:** None
- **Response:** `200` — Array of:
```json
[
  {
    "id": "uuid-string",
    "name": "string (unique slug)",
    "title": "string (display name)",
    "description": "string | null"
  }
]
```
- **Limit:** 50 communities, ordered by `created_at DESC`

#### `POST /api/communities`
- **Handler:** `community::create`
- **Request Body:**
```json
{
  "name": "string (required, unique slug)",
  "title": "string (required)",
  "description": "string | null"
}
```
- **Response:** `200` — Same as above
- **Errors:** `409 CONFLICT` — duplicate name

---

### 3.4 Community Settings

#### `GET /api/communities/{id}/settings`
- **Handler:** `community_settings::get_settings`
- **Path Params:** `id` — community UUID
- **Response:** `200`
```json
{
  "id": "uuid-string",
  "name": "string",
  "title": "string",
  "description": "string | null",
  "sidebar": "string | null",
  "is_private": "bool | null",
  "is_nsfw": "bool | null",
  "posting_rules": "string | null",
  "subscriber_count": "i64"
}
```
- **Errors:** `404 NOT_FOUND`

#### `POST /api/communities/{id}/settings`
- **Handler:** `community_settings::update_settings`
- **Request Body:**
```json
{
  "community_id": "string (required)",
  "title": "string | null",
  "description": "string | null",
  "sidebar": "string | null",
  "is_private": "bool | null",
  "is_nsfw": "bool | null",
  "posting_rules": "string | null"
}
```
- **Response:** `200` — Updated settings (same format as GET)
- **Note:** Uses `ON CONFLICT DO UPDATE` (upsert)

---

### 3.5 Posts

#### `GET /api/posts`
- **Handler:** `post::list`
- **Response:** `200` — Array of:
```json
[
  {
    "id": "uuid-string",
    "title": "string",
    "body": "string | null",
    "url": "string | null",
    "community_id": "uuid-string",
    "author_id": "uuid-string",
    "created_at": "ISO 8601 timestamp"
  }
]
```
- **Limit:** 50 posts, ordered by `created_at DESC`

#### `POST /api/posts`
- **Handler:** `post::create`
- **Request Body:**
```json
{
  "title": "string (required, max 500 chars)",
  "body": "string | null",
  "url": "string | null (max 2000 chars)",
  "community_id": "uuid-string (required, must exist)",
  "author_id": "uuid-string | null (optional, auto-generated if null)"
}
```
- **Response:** `200` — Post object
- **Note:** If `author_id` is null, a random UUID is generated (FK violation possible)

---

### 3.6 Post Move (Moderation)

#### `POST /api/posts/move`
- **Handler:** `post_move::move_post`
- **Request Body:**
```json
{
  "post_id": "uuid-string (required)",
  "to_community_id": "uuid-string (required)",
  "moderator_id": "uuid-string | null (optional, for mod_log)"
}
```
- **Response:** `200`
```json
{
  "post_id": "uuid-string",
  "from_community_id": "uuid-string",
  "to_community_id": "uuid-string",
  "moved": true
}
```
- **Side Effects:** Updates `posts.community_id`, inserts into `mod_log`
- **Errors:** `404 NOT_FOUND` (post not found), `400 BAD_REQUEST` (already in target community)

---

### 3.7 Voting

#### `POST /api/vote`
- **Handler:** `voting::vote`
- **Request Body:**
```json
{
  "post_id": "uuid-string (required)",
  "value": "i32 (required: 1=upvote, -1=downvote, 0=remove)",
  "user_id": "uuid-string | null (optional, placeholder if null)"
}
```
- **Response:** `200`
```json
{
  "post_id": "uuid-string",
  "score": "i64 (sum of all votes on this post)",
  "user_vote": "i32 (the value just set)"
}
```
- **Behavior:** Upsert (ON CONFLICT updates value). Value 0 deletes the vote row.
- **FK Constraint:** `user_id` must exist in `users` table

---

### 3.8 Comments

#### `GET /api/comments?post_id={post_id}`
- **Handler:** `comment::list`
- **Query Params:** `post_id` (required)
- **Response:** `200` — Array of:
```json
[
  {
    "id": "uuid-string",
    "post_id": "uuid-string",
    "body": "string",
    "author_id": "uuid-string",
    "parent_id": "uuid-string | null",
    "score": "i64 (SUM of comment_votes.value)",
    "created_at": "ISO 8601 timestamp"
  }
]
```
- **SQL:** `LEFT JOIN comment_votes`, `GROUP BY c.id`, `ORDER BY c.created_at ASC`
- **Note:** Score computed via `COALESCE(SUM(v.value), 0)`

#### `POST /api/comments`
- **Handler:** `comment::create`
- **Request Body:**
```json
{
  "post_id": "uuid-string (required)",
  "body": "string (required)",
  "parent_id": "uuid-string | null (for threaded replies)",
  "author_id": "uuid-string | null (optional, placeholder if null)"
}
```
- **Response:** `200` — Comment object with `score: 0` (via `0::bigint` cast)
- **FK Constraints:** `post_id` → `posts.id`, `author_id` → `users.id`, `parent_id` → `comments.id`

---

### 3.9 Reactions (Emoji)

#### `POST /api/reactions`
- **Handler:** `reaction::react`
- **Request Body:**
```json
{
  "target_type": "string (required: 'post' or 'comment')",
  "target_id": "uuid-string (required)",
  "emoji": "string (required, max 10 chars)",
  "user_id": "uuid-string | null (optional)"
}
```
- **Response:** `200`
```json
{
  "target_id": "uuid-string",
  "emoji": "string",
  "count": "i64 (total reactions of this emoji on this target)",
  "user_reacted": "bool (true if just added, false if just removed)"
}
```
- **Behavior:** Toggle — adds if not present, removes if present
- **Unique Constraint:** `(target_type, target_id, user_id, emoji)`

#### `GET /api/reactions?target_type={type}&target_id={id}`
- **Handler:** `reaction::list`
- **Query Params:** `target_type` (required), `target_id` (required)
- **Response:** `200` — Array of reaction objects grouped by emoji

---

### 3.10 Polls

#### `POST /api/polls`
- **Handler:** `poll::create`
- **Request Body:**
```json
{
  "post_id": "uuid-string (required)",
  "question": "string (required)",
  "options": ["string", "string", ...],
  "expires_at": "ISO 8601 timestamp | null"
}
```
- **Response:** `200`
```json
{
  "id": "uuid-string",
  "post_id": "uuid-string",
  "question": "string",
  "options": [
    { "text": "string", "votes": 0, "percentage": 0.0 }
  ],
  "total_votes": 0,
  "expires_at": "ISO 8601 | null",
  "created_at": "ISO 8601"
}
```

#### `POST /api/polls/vote`
- **Handler:** `poll::vote`
- **Request Body:**
```json
{
  "poll_id": "uuid-string (required, should be poll option id)",
  "option_index": "i32 (required, 0-based index)"
}
```
- **Response:** `200` — Updated poll with new vote counts

---

### 3.11 Favorites

#### `POST /api/favorites`
- **Handler:** `favorite::toggle_favorite`
- **Request Body:**
```json
{
  "target_type": "string (required: 'post', 'comment', or 'community')",
  "target_id": "uuid-string (required)",
  "user_id": "uuid-string | null (optional)"
}
```
- **Response:** `200`
```json
{
  "target_type": "string",
  "target_id": "uuid-string",
  "favorited": "bool (true if just added, false if just removed)"
}
```
- **Behavior:** Toggle — adds if not present, removes if present
- **Unique Constraint:** `(user_id, target_type, target_id)`

#### `GET /api/favorites?user_id={id}&type={type}`
- **Handler:** `favorite::list_favorites`
- **Query Params:** `user_id` (optional, defaults to placeholder), `type` (optional, defaults to "post")
- **Response:** `200` — Array of favorite objects

---

### 3.12 Tags

#### `GET /api/tags`
- **Handler:** `tag::list`
- **Response:** `200` — Array of:
```json
[
  {
    "id": "uuid-string",
    "name": "string",
    "post_count": "i64 (COUNT of posts using this tag)"
  }
]
```
- **Limit:** 100 tags, ordered by `post_count DESC`
- **SQL:** `LEFT JOIN post_tags`, `COUNT(pt.post_id)`

#### `POST /api/tags`
- **Handler:** `tag::create`
- **Request Body:**
```json
{
  "name": "string (required, unique, max 100 chars)"
}
```
- **Response:** `200` — Tag object with `post_count: 0`
- **Errors:** `409 CONFLICT` — duplicate name

---

### 3.13 Hashtags

#### `GET /api/hashtags/trending`
- **Handler:** `hashtag::trending`
- **Response:** `200` — Array of:
```json
[
  {
    "name": "string",
    "post_count": "i32 (from hashtags table)"
  }
]
```
- **Limit:** 20 hashtags, ordered by `post_count DESC`
- **Note:** `post_count` is `i32` (DB column is INT4)

#### `GET /api/hashtags/search?q={query}`
- **Handler:** `hashtag::search`
- **Query Params:** `q` (required)
- **Response:** `200` — Array of hashtag objects
- **SQL:** `WHERE name ILIKE '%{q}%'`

---

### 3.14 Search

#### `GET /api/search?q={query}`
- **Handler:** `search::search`
- **Query Params:**
  - `q` (required) — search term
  - `community_id` (optional, unused)
  - `sort` (optional, unused)
  - `limit` (optional, defaults to 20)
- **Response:** `200`
```json
{
  "posts": [
    {
      "id": "uuid-string",
      "title": "string",
      "body": "string | null",
      "community_name": "string",
      "score": "i64"
    }
  ],
  "communities": [
    {
      "id": "uuid-string",
      "name": "string",
      "title": "string",
      "description": "string | null"
    }
  ]
}
```
- **SQL (posts):** `WHERE p.title ILIKE '%{q}%' OR p.body ILIKE '%{q}%'`, joined with communities and votes
- **SQL (communities):** `WHERE name ILIKE '%{q}%' OR title ILIKE '%{q}%' OR description ILIKE '%{q}%'`

---

### 3.15 Events

#### `GET /api/events`
- **Handler:** `event::list`
- **Response:** `200` — Array of:
```json
[
  {
    "id": "uuid-string",
    "title": "string",
    "body": "string | null",
    "community_id": "uuid-string",
    "author_id": "uuid-string",
    "event_start": "ISO 8601",
    "event_end": "ISO 8601 | null",
    "location": "string | null",
    "created_at": "ISO 8601"
  }
]
```
- **Filter:** `WHERE event_start > NOW()` (future events only)
- **Limit:** 50, ordered by `event_start ASC`

#### `POST /api/events`
- **Handler:** `event::create`
- **Request Body:**
```json
{
  "title": "string (required, max 500 chars)",
  "body": "string | null",
  "community_id": "uuid-string (required)",
  "event_start": "ISO 8601 timestamp (required)",
  "event_end": "ISO 8601 timestamp | null",
  "location": "string | null (max 500 chars)",
  "author_id": "uuid-string | null"
}
```
- **Response:** `200` — Event object

---

### 3.16 Scheduled Posts

#### `POST /api/posts/schedule`
- **Handler:** `scheduled_post::schedule`
- **Request Body:**
```json
{
  "title": "string (required, max 500 chars)",
  "body": "string | null",
  "url": "string | null",
  "community_id": "uuid-string (required)",
  "scheduled_at": "ISO 8601 timestamp (required)",
  "author_id": "uuid-string | null"
}
```
- **Response:** `200`
```json
{
  "id": "uuid-string",
  "title": "string",
  "community_id": "uuid-string",
  "scheduled_at": "ISO 8601",
  "status": "pending"
}
```

#### `GET /api/posts/scheduled`
- **Handler:** `scheduled_post::list_scheduled`
- **Response:** `200` — Array of scheduled post objects (filtered by hardcoded user_id, `status = 'pending'`)

#### `POST /api/posts/scheduled/{id}/cancel`
- **Handler:** `scheduled_post::cancel_scheduled`
- **Response:** `200` — `{"status": "ok"}`
- **Effect:** Sets `status = 'cancelled'`

---

### 3.17 Notifications

#### `GET /api/notifications`
- **Handler:** `notification::list`
- **Response:** `200` — Array of:
```json
[
  {
    "id": "uuid-string",
    "notification_type": "string (e.g. 'reply', 'mention')",
    "message": "string",
    "read": "bool",
    "link": "string | null",
    "created_at": "ISO 8601"
  }
]
```
- **Limit:** 50, ordered by `created_at DESC`
- **Note:** Filtered by hardcoded user_id placeholder

#### `POST /api/notifications/{id}/read`
- **Handler:** `notification::mark_read`
- **Response:** `200` — `{"status": "ok"}`

#### `POST /api/notifications/read-all`
- **Handler:** `notification::mark_all_read`
- **Response:** `200` — `{"status": "ok"}`
- **Note:** Filters by hardcoded user_id placeholder

---

### 3.18 User Settings

#### `GET /api/settings`
- **Handler:** `user_settings::get_settings`
- **Response:** `200`
```json
{
  "user_id": "uuid-string",
  "display_name": "string | null",
  "bio": "string | null",
  "theme": "string | null",
  "language": "string (default 'en')",
  "email_notifications": "bool (default true)"
}
```
- **Note:** Uses hardcoded user_id placeholder

#### `POST /api/settings`
- **Handler:** `user_settings::update_settings`
- **Request Body:**
```json
{
  "display_name": "string | null",
  "bio": "string | null",
  "theme": "string | null",
  "language": "string | null",
  "email_notifications": "bool | null",
  "user_id": "uuid-string | null"
}
```
- **Response:** `200` — Updated settings (same format as GET)
- **Note:** Uses `ON CONFLICT DO UPDATE` with `EXCLUDED.*` for upsert

---

### 3.19 Profile & Following

#### `GET /api/user/{username}`
- **Handler:** `profile::get_profile`
- **Response:** `200`
```json
{
  "user_id": "uuid-string",
  "username": "string",
  "display_name": "string | null",
  "bio": "string | null",
  "pronouns": "string | null",
  "avatar_url": "string | null",
  "banner_url": "string | null",
  "post_count": "i64",
  "comment_count": "i64",
  "follower_count": "i64",
  "following_count": "i64",
  "created_at": "ISO 8601"
}
```
- **SQL:** Subqueries for counts from `posts`, `comments`, `user_follows`
- **Note:** `LEFT JOIN user_settings` for display_name, bio, etc.

#### `POST /api/user/settings/profile`
- **Handler:** `profile::update_profile`
- **Request Body:**
```json
{
  "display_name": "string | null",
  "bio": "string | null",
  "pronouns": "string | null",
  "avatar_url": "string | null",
  "banner_url": "string | null",
  "user_id": "uuid-string | null"
}
```
- **Response:** `200` — Full profile object
- **Note:** Upserts into `user_settings` table

#### `POST /api/user/{username}/follow?user_id={user_id}`
- **Handler:** `profile::follow`
- **Path Params:** `username` — target user to follow
- **Query Params:** `user_id` (optional, placeholder if null)
- **Response:** `200`
```json
{
  "status": "ok",
  "following": true
}
```
- **SQL:** `INSERT INTO user_follows ... ON CONFLICT DO NOTHING`
- **Errors:** `404 NOT_FOUND` — target user not found

#### `POST /api/user/{username}/unfollow?user_id={user_id}`
- **Handler:** `profile::unfollow`
- **Path Params:** `username` — target user to unfollow
- **Query Params:** `user_id` (optional, placeholder if null)
- **Response:** `200`
```json
{
  "status": "ok",
  "following": false
}
```
- **SQL:** `DELETE FROM user_follows WHERE ...`

---

### 3.20 Media Upload

#### `POST /api/media`
- **Handler:** `media::upload`
- **Content-Type:** `multipart/form-data`
- **Request:** Multipart form with file field
- **Response:** `200`
```json
{
  "id": "uuid-string",
  "url": "/uploads/{filename}",
  "filename": "string",
  "content_type": "string",
  "size": "i64 (bytes)",
  "created_at": "ISO 8601"
}
```
- **Note:** Currently saves metadata only (no actual file storage)
- **Errors:** `400 BAD_REQUEST` — no file uploaded

#### `GET /api/media`
- **Handler:** `media::list`
- **Response:** `200` — Array of media objects
- **Limit:** 50, ordered by `created_at DESC`

---

### 3.21 Video Upload

#### `POST /api/video`
- **Handler:** `video::upload`
- **Content-Type:** `multipart/form-data`
- **Request:** Multipart form with video file field
- **Response:** `200`
```json
{
  "id": "uuid-string",
  "url": "/uploads/videos/{filename}",
  "filename": "string",
  "thumbnail_url": "/uploads/videos/thumbs/{stem}.jpg",
  "duration_secs": "i32 | null",
  "size": "i64 (bytes)",
  "created_at": "ISO 8601"
}
```
- **Note:** Currently generates fake thumbnail URL (no actual transcoding)
- **Errors:** `400 BAD_REQUEST` — no file uploaded

---

### 3.22 Chat (WebSocket + REST)

#### `GET /api/chat/ws`
- **Handler:** `chat::ws_handler`
- **Protocol:** WebSocket upgrade
- **Behavior:** Echo server — replies with same text message

#### `POST /api/chat/conversations`
- **Handler:** `chat::create_conversation`
- **Request Body:**
```json
{
  "participant_ids": ["string", "string", ...]
}
```
- **Response:** `200`
```json
{
  "id": "uuid-string (generated, not persisted)",
  "participants": ["string", ...],
  "last_message": null
}
```
- **Note:** In-memory only — no database persistence

#### `POST /api/chat/messages`
- **Handler:** `chat::send_message`
- **Request Body:**
```json
{
  "conversation_id": "string (required)",
  "body": "string (required)"
}
```
- **Response:** `200`
```json
{
  "id": "uuid-string (generated)",
  "conversation_id": "string",
  "sender_id": "00000000-0000-0000-0000-000000000001 (hardcoded)",
  "body": "string"
}
```
- **Note:** In-memory only — no database persistence

#### `GET /api/chat/messages/{conversation_id}`
- **Handler:** `chat::list_messages`
- **Response:** `200` — `[]` (always empty, not implemented)

---

### 3.23 Modlog

#### `GET /api/modlog`
- **Handler:** `modlog::list`
- **Response:** `200` — Array of:
```json
[
  {
    "id": "uuid-string",
    "action": "string (e.g. 'move_post', 'ban_user')",
    "target_type": "string (e.g. 'post', 'user')",
    "target_id": "uuid-string",
    "reason": "string | null",
    "moderator_id": "uuid-string",
    "created_at": "ISO 8601"
  }
]
```
- **Limit:** 100, ordered by `created_at DESC`

---

### 3.24 Instance Blocking (Admin)

#### `POST /api/admin/instance/block`
- **Handler:** `instance::block`
- **Request Body:**
```json
{
  "domain": "string (required)",
  "reason": "string | null"
}
```
- **Response:** `200`
```json
{
  "domain": "string",
  "blocked": true
}
```
- **Note:** No admin auth check — placeholder middleware needed

#### `GET /api/admin/instance/unblock/{domain}`
- **Handler:** `instance::unblock`
- **Response:** `200`
```json
{
  "domain": "string",
  "blocked": false
}
```

#### `GET /api/admin/instance/blocks`
- **Handler:** `instance::list_blocks`
- **Response:** `200` — Array of domain strings
```json
["evil.example.com", "spam.net"]
```

---

### 3.25 ActivityPub / WebFinger

#### `GET /user/{username}`
- **Handler:** `activitypub::actor`
- **Accept:** `application/activity+json` (or any)
- **Response:** `200`
```json
{
  "@context": "https://www.w3.org/ns/activitystreams",
  "id": "https://example.com/user/{uuid}",
  "type": "Person",
  "preferredUsername": "string",
  "inbox": "https://example.com/user/{uuid}/inbox",
  "outbox": "https://example.com/user/{uuid}/outbox",
  "following": "https://example.com/user/{uuid}/following",
  "followers": "https://example.com/user/{uuid}/followers"
}
```
- **Note:** Domain is hardcoded to `example.com`

#### `GET /community/{name}`
- **Handler:** `activitypub::community_actor`
- **Response:** `200`
```json
{
  "@context": "https://www.w3.org/ns/activitystreams",
  "id": "https://example.com/community/{uuid}",
  "type": "Group",
  "preferredUsername": "string (name)",
  "name": "string (title)",
  "inbox": "https://example.com/community/{uuid}/inbox",
  "outbox": "https://example.com/community/{uuid}/outbox"
}
```

#### `GET /.well-known/webfinger?resource=acct:{user}@{domain}`
- **Handler:** `activitypub::webfinger`
- **Response:** `200`
```json
{
  "subject": "acct:{user}@{domain}",
  "aliases": ["https://{domain}/user/{user}"],
  "links": [
    {
      "rel": "self",
      "type": "application/activity+json",
      "href": "https://{domain}/user/{user}"
    }
  ]
}
```
- **Errors:** `400 BAD_REQUEST` — missing resource or invalid format

---

### 3.26 RSS Feeds

#### `GET /community/{name}/rss`
- **Handler:** `rss::community_feed`
- **Response:** `200` — RSS 2.0 XML
```xml
<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0">
<channel>
  <title>{community_title}</title>
  <description>Community feed</description>
  <item>
    <title>{post_title}</title>
    <description><![CDATA[{post_body}]]></description>
    <link>{post_url}</link>
    <author>{username}</author>
  </item>
  ...
</channel>
</rss>
```
- **Limit:** 20 posts per feed
- **Content-Type:** `text/html` (misconfigured, should be `application/rss+xml`)

---

## 4. Database Schema

### Tables (29 total)

| Table | Description | Key Columns |
|-------|-------------|-------------|
| `users` | User accounts | id (TEXT PK), username (UNIQUE), email (UNIQUE), password_hash |
| `communities` | Community/forum groups | id (TEXT PK), name (UNIQUE), title, creator_id → users |
| `posts` | Forum posts | id (TEXT PK), title, body, url, community_id → communities, author_id → users |
| `votes` | Post upvotes/downvotes | id (SERIAL), post_id → posts, user_id → users, value (-1/1), UNIQUE(post_id, user_id) |
| `comments` | Post comments | id (TEXT PK), post_id → posts, author_id → users, parent_id → comments (threaded), body |
| `comment_votes` | Comment upvotes/downvotes | id (SERIAL), comment_id → comments, user_id → users, value (-1/1) |
| `instance_blocks` | Blocked instances | id (SERIAL), domain (UNIQUE), reason |
| `tags` | Post tags | id (TEXT PK), name (UNIQUE, VARCHAR 100) |
| `post_tags` | Many-to-many posts↔tags | post_id → posts, tag_id → tags, composite PK |
| `events` | Community events | id (TEXT PK), title, body, community_id → communities, author_id → users, event_start, event_end, location |
| `mod_log` | Moderation log | id (TEXT PK), action, target_type, target_id, reason, moderator_id → users |
| `media` | Uploaded media | id (TEXT PK), url, filename, content_type, size, user_id → users |
| `notifications` | User notifications | id (TEXT PK), user_id → users, notification_type, message, read (bool), link |
| `user_settings` | User preferences | user_id (TEXT PK) → users, display_name, bio, theme, language, email_notifications, pronouns, avatar_url, banner_url |
| `reactions` | Emoji reactions | id (SERIAL), target_type, target_id, user_id → users, emoji, UNIQUE(target_type, target_id, user_id, emoji) |
| `polls` | Post polls | id (TEXT PK), post_id → posts, question, expires_at |
| `poll_options` | Poll answer options | id (SERIAL), poll_id → polls, text |
| `poll_votes` | Poll votes | poll_id → polls, user_id → users, option_index, composite PK |
| `hashtags` | Trending hashtags | name (VARCHAR 100 PK), post_count (INT4) |
| `videos` | Video uploads | id (TEXT PK), url, filename, thumbnail_url, duration_secs, size, user_id → users |
| `conversations` | Chat conversations | id (TEXT PK), created_at |
| `conversation_members` | Conversation participants | conversation_id → conversations, user_id → users, composite PK |
| `chat_messages` | Chat messages | id (TEXT PK), conversation_id → conversations, sender_id → users, body |
| `user_follows` | User following | follower_id → users, following_id → users, composite PK |
| `community_settings` | Community config | community_id (TEXT PK) → communities, sidebar, is_private, is_nsfw, posting_rules |
| `community_members` | Community membership | community_id → communities, user_id → users, role (default 'member'), composite PK |
| `favorites` | Bookmarks/favorites | id (SERIAL), user_id → users, target_type, target_id, UNIQUE(user_id, target_type, target_id) |
| `scheduled_posts` | Future posts | id (TEXT PK), title, body, url, community_id → communities, author_id → users, scheduled_at, status (default 'pending') |

### Indexes (25)

| Index | Table | Column(s) |
|-------|-------|-----------|
| `idx_posts_community_id` | posts | community_id |
| `idx_posts_author_id` | posts | author_id |
| `idx_posts_created_at` | posts | created_at DESC |
| `idx_votes_post_id` | votes | post_id |
| `idx_comments_post_id` | comments | post_id |
| `idx_comments_parent_id` | comments | parent_id |
| `idx_tags_name` | tags | name |
| `idx_post_tags_tag_id` | post_tags | tag_id |
| `idx_events_community_id` | events | community_id |
| `idx_events_event_start` | events | event_start |
| `idx_mod_log_created_at` | mod_log | created_at DESC |
| `idx_media_user_id` | media | user_id |
| `idx_notifications_user_id` | notifications | user_id |
| `idx_notifications_read` | notifications | user_id, read |
| `idx_reactions_target` | reactions | target_type, target_id |
| `idx_polls_post_id` | polls | post_id |
| `idx_hashtags_post_count` | hashtags | post_count DESC |
| `idx_videos_user_id` | videos | user_id |
| `idx_chat_messages_conversation` | chat_messages | conversation_id, created_at |
| `idx_conversation_members_user` | conversation_members | user_id |
| `idx_user_follows_follower` | user_follows | follower_id |
| `idx_user_follows_following` | user_follows | following_id |
| `idx_community_members_community` | community_members | community_id |
| `idx_community_members_user` | community_members | user_id |
| `idx_favorites_user` | favorites | user_id, target_type |
| `idx_scheduled_posts_pending` | scheduled_posts | status, scheduled_at (WHERE status='pending') |
| `idx_instance_blocks_domain` | instance_blocks | domain |

### Foreign Key Constraints

| From Table | Column | To Table | On Delete |
|------------|--------|----------|-----------|
| communities | creator_id | users(id) | SET NULL |
| posts | community_id | communities(id) | CASCADE |
| posts | author_id | users(id) | CASCADE |
| votes | post_id | posts(id) | CASCADE |
| votes | user_id | users(id) | CASCADE |
| comments | post_id | posts(id) | CASCADE |
| comments | author_id | users(id) | CASCADE |
| comments | parent_id | comments(id) | CASCADE |
| comment_votes | comment_id | comments(id) | CASCADE |
| comment_votes | user_id | users(id) | CASCADE |
| tags | — | — | (no FK) |
| post_tags | post_id | posts(id) | CASCADE |
| post_tags | tag_id | tags(id) | CASCADE |
| events | community_id | communities(id) | CASCADE |
| events | author_id | users(id) | CASCADE |
| mod_log | moderator_id | users(id) | (no ON DELETE) |
| media | user_id | users(id) | SET NULL |
| notifications | user_id | users(id) | CASCADE |
| user_settings | user_id | users(id) | CASCADE |
| reactions | user_id | users(id) | CASCADE |
| polls | post_id | posts(id) | CASCADE |
| poll_options | poll_id | polls(id) | CASCADE |
| poll_votes | poll_id | polls(id) | CASCADE |
| poll_votes | user_id | users(id) | CASCADE |
| videos | user_id | users(id) | SET NULL |
| conversations | — | — | (no FK) |
| conversation_members | conversation_id | conversations(id) | CASCADE |
| conversation_members | user_id | users(id) | CASCADE |
| chat_messages | conversation_id | conversations(id) | CASCADE |
| chat_messages | sender_id | users(id) | CASCADE |
| user_follows | follower_id | users(id) | CASCADE |
| user_follows | following_id | users(id) | CASCADE |
| community_settings | community_id | communities(id) | CASCADE |
| community_members | community_id | communities(id) | CASCADE |
| community_members | user_id | users(id) | CASCADE |
| favorites | user_id | users(id) | CASCADE |
| scheduled_posts | community_id | communities(id) | CASCADE |
| scheduled_posts | author_id | users(id) | CASCADE |
| instance_blocks | — | — | (no FK) |

---

## 5. Source File Mapping

| Source File | Handler(s) | Route(s) |
|-------------|------------|----------|
| `main.rs` | `health`, `hello` | `GET /api/health`, `GET /` |
| `auth.rs` | `register`, `login` | `POST /api/auth/register`, `POST /api/auth/login` |
| `community.rs` | `list`, `create` | `GET /api/communities`, `POST /api/communities` |
| `community_settings.rs` | `get_settings`, `update_settings` | `GET/POST /api/communities/{id}/settings` |
| `post.rs` | `list`, `create` | `GET/POST /api/posts` |
| `post_move.rs` | `move_post` | `POST /api/posts/move` |
| `voting.rs` | `vote` | `POST /api/vote` |
| `comment.rs` | `list`, `create` | `GET/POST /api/comments` |
| `reaction.rs` | `react`, `list` | `POST /api/reactions`, `GET /api/reactions` |
| `poll.rs` | `create`, `vote` | `POST /api/polls`, `POST /api/polls/vote` |
| `favorite.rs` | `toggle_favorite`, `list_favorites` | `POST /api/favorites`, `GET /api/favorites` |
| `tag.rs` | `list`, `create` | `GET/POST /api/tags` |
| `hashtag.rs` | `trending`, `search` | `GET /api/hashtags/trending`, `GET /api/hashtags/search` |
| `search.rs` | `search` | `GET /api/search` |
| `event.rs` | `list`, `create` | `GET/POST /api/events` |
| `scheduled_post.rs` | `schedule`, `list_scheduled`, `cancel_scheduled` | `POST /api/posts/schedule`, `GET /api/posts/scheduled`, `POST /api/posts/scheduled/{id}/cancel` |
| `notification.rs` | `list`, `mark_read`, `mark_all_read` | `GET /api/notifications`, `POST /api/notifications/{id}/read`, `POST /api/notifications/read-all` |
| `user_settings.rs` | `get_settings`, `update_settings` | `GET/POST /api/settings` |
| `profile.rs` | `get_profile`, `update_profile`, `follow`, `unfollow` | `GET /api/user/{username}`, `POST /api/user/settings/profile`, `POST /api/user/{username}/follow`, `POST /api/user/{username}/unfollow` |
| `media.rs` | `upload`, `list` | `POST /api/media`, `GET /api/media` |
| `video.rs` | `upload` | `POST /api/video` |
| `chat.rs` | `ws_handler`, `create_conversation`, `send_message`, `list_messages` | `GET /api/chat/ws`, `POST /api/chat/conversations`, `POST /api/chat/messages`, `GET /api/chat/messages/{id}` |
| `modlog.rs` | `list` | `GET /api/modlog` |
| `instance.rs` | `block`, `unblock`, `list_blocks` | `POST /api/admin/instance/block`, `GET /api/admin/instance/unblock/{domain}`, `GET /api/admin/instance/blocks` |
| `activitypub.rs` | `actor`, `community_actor`, `webfinger` | `GET /user/{username}`, `GET /community/{name}`, `GET /.well-known/webfinger` |
| `rss.rs` | `community_feed` | `GET /community/{name}/rss` |

---

## 6. Known Gaps & TODOs

### Authentication & Authorization
- [ ] **No auth middleware** — tokens generated but never validated
- [ ] **Hardcoded user IDs** in 15+ handlers (`00000000-0000-0000-0000-000000000001`)
- [ ] **No admin role checking** on instance blocking, modlog
- [ ] **Session layer** configured but not wired to handlers

### Missing Endpoints (compared to typical PieFed)
- [ ] No `POST /api/communities/{id}/join` — community membership endpoint
- [ ] No `POST /api/communities/{id}/leave` — leave community
- [ ] No `GET /api/posts/{id}` — single post detail endpoint
- [ ] No `DELETE /api/posts/{id}` — delete post
- [ ] No `PUT /api/posts/{id}` — edit post
- [ ] No `DELETE /api/comments/{id}` — delete comment
- [ ] No `PUT /api/comments/{id}` — edit comment
- [ ] No `POST /api/comment_votes` — vote on comments
- [ ] No `GET /api/users` — list users
- [ ] No `GET /api/admin/*` — admin dashboard endpoints
- [ ] No `POST /api/admin/ban` — ban user
- [ ] No `POST /api/admin/unban` — unban user
- [ ] No `GET /api/admin/users` — admin user list
- [ ] No `GET /api/admin/communities` — admin community list
- [ ] No `POST /api/admin/communities/{id}/approve` — approve community
- [ ] No `POST /api/admin/communities/{id}/reject` — reject community
- [ ] No `POST /api/admin/posts/{id}/approve` — approve post
- [ ] No `POST /api/admin/posts/{id}/reject` — reject post
- [ ] No `POST /api/admin/comments/{id}/approve` — approve comment
- [ ] No `POST /api/admin/comments/{id}/reject` — reject comment
- [ ] No `POST /api/admin/users/{id}/approve` — approve user
- [ ] No `POST /api/admin/users/{id}/reject` — reject user
- [ ] No `POST /api/admin/communities/{id}/settings` — admin community settings
- [ ] No `POST /api/admin/posts/{id}/settings` — admin post settings
- [ ] No `POST /api/admin/comments/{id}/settings` — admin comment settings
- [ ] No `POST /api/admin/users/{id}/settings` — admin user settings
- [ ] No `POST /api/admin/communities/{id}/settings/reset` — reset community settings
- [ ] No `POST /api/admin/posts/{id}/settings/reset` — reset post settings
- [ ] No `POST /api/admin/comments/{id}/settings/reset` — reset comment settings
- [ ] No `POST /api/admin/users/{id}/settings/reset` — reset user settings
- [ ] No `GET /api/admin/communities/{id}/modlog` — community modlog
- [ ] No `GET /api/admin/posts/{id}/modlog` — post modlog
- [ ] No `GET /api/admin/comments/{id}/modlog` — comment modlog
- [ ] No `GET /api/admin/users/{id}/modlog` — user modlog
- [ ] No `POST /api/admin/communities/{id}/modlog` — add community modlog entry
- [ ] No `POST /api/admin/posts/{id}/modlog` — add post modlog entry
- [ ] No `POST /api/admin/comments/{id}/modlog` — add comment modlog entry
- [ ] No `POST /api/admin/users/{id}/modlog` — add user modlog entry
- [ ] No `POST /api/admin/communities/{id}/modlog/reset` — reset community modlog
- [ ] No `POST /api/admin/posts/{id}/modlog/reset` — reset post modlog
- [ ] No `POST /api/admin/comments/{id}/modlog/reset` — reset comment modlog
- [ ] No `POST /api/admin/users/{id}/modlog/reset` — reset user modlog
- [ ] No `POST /api/admin/communities/{id}/modlog/{entry_id}` — delete community modlog entry
- [ ] No `POST /api/admin/posts/{id}/modlog/{entry_id}` — delete post modlog entry
- [ ] No `POST /api/admin/comments/{id}/modlog/{entry_id}` — delete comment modlog entry
- [ ] No `POST /api/admin/users/{id}/modlog/{entry_id}` — delete user modlog entry

### Chat
- [ ] **In-memory only** — no database persistence
- [ ] **Echo server** — no actual message routing
- [ ] **No conversation listing** endpoint

### RSS
- [ ] **Content-Type misconfigured** — returns `text/html` instead of `application/rss+xml`

### ActivityPub
- [ ] **Domain hardcoded** to `example.com` in actor URLs
- [ ] No inbox processing (federation not implemented)
- [ ] No outbox/feed generation

### Search
- [ ] `_community_id` and `_sort` query params accepted but unused

### Pagination
- [ ] All list endpoints use hardcoded `LIMIT 50` (or 20/100) — no cursor/offset pagination

### Error Handling
- [ ] Most errors return raw SQL error messages to client
- [ ] No structured error response format

---

## 7. Test Coverage

### Integration Tests (34 tests)

| Test | Endpoint | Status | Notes |
|------|----------|--------|-------|
| `test_health_endpoint` | `GET /api/health` | ✅ PASS | |
| `test_register_user` | `POST /api/auth/register` | ✅ PASS | |
| `test_login_user` | `POST /api/auth/login` | ✅ PASS | |
| `test_login_wrong_password` | `POST /api/auth/login` | ✅ PASS | 401 on wrong password |
| `test_create_community` | `POST /api/communities` | ✅ PASS | |
| `test_list_communities` | `GET /api/communities` | ✅ PASS | |
| `test_community_settings` | `GET /api/communities/{id}/settings` | ✅ PASS | |
| `test_create_post` | `POST /api/posts` | ✅ PASS | |
| `test_list_posts` | `GET /api/posts` | ✅ PASS | |
| `test_move_post` | `POST /api/posts/move` | ✅ PASS | |
| `test_vote_on_post` | `POST /api/vote` | ✅ PASS | |
| `test_create_comment` | `POST /api/comments` | ✅ PASS | |
| `test_list_comments` | `GET /api/comments` | ❌ FAIL | Comment list returns empty |
| `test_search` | `GET /api/search` | ✅ PASS | |
| `test_emoji_reaction` | `POST /api/reactions` | ✅ PASS | |
| `test_create_poll` | `POST /api/polls` | ✅ PASS | |
| `test_toggle_favorite` | `POST /api/favorites` | ✅ PASS | |
| `test_get_profile` | `GET /api/user/{username}` | ✅ PASS | |
| `test_follow_user` | `POST /api/user/{username}/follow` | ✅ PASS | |
| `test_list_notifications` | `GET /api/notifications` | ✅ PASS | |
| `test_create_and_list_tags` | `POST /api/tags`, `GET /api/tags` | ✅ PASS | |
| `test_create_event` | `POST /api/events` | ✅ PASS | |
| `test_modlog` | `GET /api/modlog` | ✅ PASS | |
| `test_instance_blocking` | `POST /api/admin/instance/block` | ✅ PASS | |
| `test_trending_hashtags` | `GET /api/hashtags/trending` | ✅ PASS | |
| `test_schedule_post` | `POST /api/posts/schedule` | ✅ PASS | |
| `test_webfinger` | `GET /.well-known/webfinger` | ✅ PASS | |
| `test_activitypub_actor` | `GET /user/{username}` | ✅ PASS | |
| `test_rss_feed` | `GET /community/{name}/rss` | ✅ PASS | |
| `test_user_settings` | `GET /api/settings` | ✅ PASS | |
| `test_update_profile_with_pronouns` | `POST /api/user/settings/profile` | ✅ PASS | |
| `test_create_conversation` | `POST /api/chat/conversations` | ✅ PASS | |
| `test_send_chat_message` | `POST /api/chat/messages` | ✅ PASS | |
| `test_video_upload_endpoint_exists` | `POST /api/video` | ✅ PASS | |

**Score: 33/34 passing (97%)**

### Known Test Issues
- `test_list_comments` — Comment creation succeeds but `GET /api/comments?post_id=X` returns empty array. Likely a sqlx deserialization issue in the list query's `GROUP BY` + `LEFT JOIN` that silently produces an empty vec.

---

*Document generated from pyfedi-rs backend source at commit `master` (2026-07-30). Compare against the original Python PieFed API to identify parity gaps.*
