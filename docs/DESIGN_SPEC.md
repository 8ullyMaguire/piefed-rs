# pyfedi-rs — Design Specification & Python→Rust Translation Guide

> **Version:** 1.7.0 (Rust) / 1.8.0-dev (Python)
> **Last updated:** 2026-07-30
> **Purpose:** One-to-one Rust translation of the Python PieFed project. This document maps every Python module, model, route, and feature to its Rust equivalent — or marks it as missing/stubbed.

---

## Table of Contents

1. [Project Overview](#1-project-overview)
2. [Architecture Comparison](#2-architecture-comparison)
3. [Module Mapping (Python → Rust)](#3-module-mapping-python--rust)
4. [Data Models & Schema Comparison](#4-data-models--schema-comparison)
5. [Authentication & Authorization](#5-authentication--authorization)
6. [API Endpoint Mapping](#6-api-endpoint-mapping)
7. [Federation (ActivityPub)](#7-federation-activitypub)
8. [Admin Features](#8-admin-features)
9. [Chat & Messaging](#9-chat--messaging)
10. [Frontend Integration](#10-frontend-integration)
11. [Background Tasks & Workers](#11-background-tasks--workers)
12. [Caching & Performance](#12-caching--performance)
13. [Internationalization (i18n)](#13-internationalization-i18n)
14. [Plugin System](#14-plugin-system)
15. [Testing Strategy](#15-testing-strategy)
16. [Deployment Architecture](#16-deployment-architecture)
17. [What's Implemented vs Stubbed](#17-whats-implemented-vs-stubbed)
18. [Migration Path](#18-migration-path)
19. [Known Gaps & Missing Features](#19-known-gaps--missing-features)

---

## 1. Project Overview

### Python PieFed
- **Framework:** Flask 3.1 + SQLAlchemy + Flask-Migrate (Alembic)
- **Database:** PostgreSQL (via psycopg2)
- **Auth:** Flask-Login + JWT (PyJWT) + passkeys + LDAP
- **Task Queue:** Celery + Redis
- **Cache:** Flask-Caching (Redis or FileSystem)
- **Frontend:** Server-rendered Jinja2 templates + Bootstrap-Flask
- **Federation:** Full ActivityPub (inbox/outbox, signature verification, federation queue)
- **Search:** SQLAlchemy-Searchable (PostgreSQL full-text search)
- **i18n:** Flask-Babel (10 languages)
- **Plugins:** Custom plugin system with hooks
- **Version:** 1.8.0-dev

### Rust pyfedi-rs
- **Framework:** Axum 0.8 + SQLx 0.8 (async, raw SQL)
- **Database:** PostgreSQL (via sqlx)
- **Auth:** Argon2 password hashing + opaque token format (NO middleware enforcement)
- **Task Queue:** None (no background task system)
- **Cache:** None (no caching layer)
- **Frontend:** Leptos 0.8 WASM SPA + trunk build (separate from backend)
- **Federation:** Stubbed (basic ActivityPub actor endpoints, no inbox processing)
- **Search:** Simple ILIKE queries (no full-text search)
- **i18n:** None
- **Plugins:** None
- **Version:** 1.7.0

---

## 2. Architecture Comparison

### Python PieFed Architecture

```
┌─────────────────────────────────────────────────────────┐
│                     Flask Application                    │
├──────────┬──────────┬──────────┬──────────┬─────────────┤
│  Auth    │  API     │  Admin   │  Chat    │  ActivityPub│
│  (JWT,   │  (Alpha  │  (Web    │  (WS +  │  (Inbox/    │
│  Login,  │  REST)   │  Forms)  │  DB)    │  Outbox)    │
│  Passkey)│          │          │         │             │
├──────────┴──────────┴──────────┴──────────┴─────────────┤
│                    Shared Utilities                      │
│  (utils.py, community.py, post.py, reply.py, ...)       │
├─────────────────────────────────────────────────────────┤
│                   SQLAlchemy Models                     │
│  (User, Post, PostReply, Community, Topic, Feed, ...)   │
├─────────────────────────────────────────────────────────┤
│              Celery Workers + Redis                      │
│  (federation queue, email, maintenance, moderation)      │
├─────────────────────────────────────────────────────────┤
│                   PostgreSQL + Alembic                   │
└─────────────────────────────────────────────────────────┘
```

### Rust pyfedi-rs Architecture

```
┌─────────────────────────────────────────────────────────┐
│                     Axum Application                     │
├──────────┬──────────┬──────────┬──────────┬─────────────┤
│  Auth    │  API     │  Chat    │  RSS     │  ActivityPub│
│  (Argon2 │  (JSON   │  (Echo   │  (XML   │  (Stub:     │
│  + Token)│  REST)   │  Server) │  Gen)   │  Actor)     │
├──────────┴──────────┴──────────┴──────────┴─────────────┤
│               Raw SQL (sqlx::query_as)                   │
│  (No ORM — direct SQL with type-safe structs)            │
├─────────────────────────────────────────────────────────┤
│                 tower-sessions (MemoryStore)             │
├─────────────────────────────────────────────────────────┤
│                   PostgreSQL (sqlx::migrate!)            │
└─────────────────────────────────────────────────────────┘
```

### Key Architectural Differences

| Aspect | Python PieFed | Rust pyfedi-rs |
|--------|---------------|----------------|
| **ORM** | SQLAlchemy (model classes, relationships, migrations) | sqlx (raw SQL, no ORM, type-safe query_as) |
| **Migrations** | Alembic (versioned SQL files) | sqlx::migrate! (compile-time checked) |
| **Auth** | Flask-Login sessions + JWT + passkeys | Argon2 + opaque token (no middleware) |
| **Task Queue** | Celery + Redis (async workers) | None |
| **Caching** | Flask-Caching (Redis/FileSystem) | None |
| **Frontend** | Jinja2 server-rendered templates | Leptos WASM SPA (static files) |
| **Federation** | Full ActivityPub (inbox, outbox, signatures) | Stubbed (actor endpoints only) |
| **Search** | SQLAlchemy-Searchable (PostgreSQL FTS) | ILIKE pattern matching |
| **i18n** | Flask-Babel (10 languages) | None |
| **Plugins** | Custom plugin system with hooks | None |
| **Real-time** | WebSocket (Flask-SocketIO) | WebSocket (Axum, echo only) |
| **Email** | Flask-Mail (SMTP) | None |
| **File Upload** | Local filesystem + S3 (boto3) | Local only (no S3) |
| **Rate Limiting** | Flask-Limiter (Redis) | None |
| **Admin** | Full web UI (Jinja2 forms) | API-only (no admin UI) |
| **Forms** | Flask-WTF (CSRF protection) | None (JSON API only) |
| **Markdown** | markdown2 + bleach (HTML sanitization) | None |
| **Image Processing** | Pillow (resize, thumbnails) | None |
| **NNTP** | Built-in NNTP server | None |
| **LDAP** | LDAP authentication support | None |
| **Passkeys** | WebAuthn passkey support | None |
| **OAuth** | OAuth utility (social login) | None |

---

## 3. Module Mapping (Python → Rust)

### Python Module → Rust Source File

| Python Module | Python Path | Rust File | Rust Status |
|---------------|-------------|-----------|-------------|
| **Auth** | `app/auth/routes.py`, `app/auth/util.py` | `backend/src/auth.rs` | ⚠️ Partial — register/login only, no JWT/passkeys/LDAP |
| **API (Alpha)** | `app/api/alpha/routes.py`, `app/api/alpha/utils/*.py` | `backend/src/*.rs` (all handlers) | ⚠️ Partial — ~40 of ~150+ endpoints |
| **Admin** | `app/admin/routes.py`, `app/admin/util.py` | `backend/src/instance.rs`, `backend/src/modlog.rs` | ⚠️ Minimal — instance blocking only |
| **ActivityPub** | `app/activitypub/routes.py`, `app/activitypub/actor.py`, `app/activitypub/signature.py`, `app/activitypub/util.py` | `backend/src/activitypub.rs` | 🔴 Stub — actor endpoints only, no inbox/outbox/signatures |
| **Chat** | `app/chat/routes.py`, `app/chat/util.py` | `backend/src/chat.rs` | 🔴 Stub — echo server, no DB persistence |
| **Community** | `app/community/routes.py`, `app/community/util.py` | `backend/src/community.rs`, `backend/src/community_settings.rs` | ⚠️ Partial — CRUD only, no join/leave/moderate |
| **Domain** | `app/domain/routes.py`, `app/domain/forms.py` | `backend/src/instance.rs` | ⚠️ Minimal — block/unblock only |
| **Feed** | `app/feed/routes.py`, `app/feed/util.py` | — | 🔴 Missing — no feed concept |
| **Instance** | `app/instance/routes.py` | `backend/src/instance.rs` | ⚠️ Minimal — block/unblock only |
| **Main** | `app/main/routes.py`, `app/main/util.py` | `backend/src/main.rs` | ⚠️ Partial — health endpoint only |
| **Models** | `app/models.py` | `backend/src/*.rs` (struct definitions) + `migrations/000_clean_schema.sql` | ⚠️ Partial — ~30 of ~50+ models |
| **NNTP** | `app/nntp/nntpserver.py`, `app/nntp/server.py` | — | 🔴 Missing |
| **Plugins** | `app/plugins/*.py` | — | 🔴 Missing |
| **Post** | `app/post/routes.py`, `app/post/util.py` | `backend/src/post.rs`, `backend/src/post_move.rs` | ⚠️ Partial — create/list only, no edit/delete/lock/feature |
| **Reply** | `app/topic/routes.py` (replies are "topics") | `backend/src/comment.rs` | ⚠️ Partial — create/list only |
| **Search** | `app/search/routes.py` | `backend/src/search.rs` | ⚠️ Basic — ILIKE only, no FTS |
| **Shared Tasks** | `app/shared/tasks/*.py` (14 files) | — | 🔴 Missing — no background task system |
| **Tag** | `app/tag/routes.py` | `backend/src/tag.rs`, `backend/src/hashtag.rs` | ⚠️ Partial — basic CRUD |
| **Topic** | `app/topic/routes.py`, `app/topic/forms.py` | `backend/src/comment.rs` | ⚠️ Partial — comments only |
| **User** | `app/user/routes.py`, `app/user/utils.py`, `app/user/passkeys.py` | `backend/src/profile.rs`, `backend/src/user_settings.rs` | ⚠️ Partial — profile/settings only |
| **Utils** | `app/utils.py` | `backend/src/*.rs` (distributed) | ⚠️ Partial |
| **Email** | `app/email.py` | — | 🔴 Missing |
| **Constants** | `app/constants.py` | Scattered across handler files | ⚠️ Partial |

### Python Shared Utilities → Rust

| Python Utility | Purpose | Rust Equivalent |
|----------------|---------|-----------------|
| `app/shared/auth.py` | Auth helpers, permission checks | `backend/src/auth.rs` (minimal) |
| `app/shared/community.py` | Community membership, moderation | `backend/src/community.rs` (basic) |
| `app/shared/domain.py` | Domain blocking, federation | `backend/src/instance.rs` (basic) |
| `app/shared/feed.py` | Feed management | — (missing) |
| `app/shared/post.py` | Post creation, voting, flair | `backend/src/post.rs`, `backend/src/voting.rs` |
| `app/shared/reply.py` | Reply creation, threading | `backend/src/comment.rs` |
| `app/shared/site.py` | Site info, version | `backend/src/main.rs` (health only) |
| `app/shared/upload.py` | File upload handling | `backend/src/media.rs`, `backend/src/video.rs` |
| `app/shared/user.py` | User management, subscriptions | `backend/src/profile.rs`, `backend/src/user_settings.rs` |
| `app/shared/tasks/*.py` | Background task definitions | — (missing) |

### Python Models → Rust Structs + DB Tables

| Python Model | DB Table | Rust Struct(s) | Status |
|-------------|----------|----------------|--------|
| `User` | `users` | `UserRow` (in auth.rs, profile.rs) | ⚠️ Partial — no instance_id, role, etc. |
| `Community` | `communities` | `CommunityRow` (community.rs) | ⚠️ Partial — no instance_id, pinned, etc. |
| `CommunityMember` | `community_members` | — (no struct) | 🔴 Table exists, no handler |
| `Post` | `posts` | `PostRow` (post.rs) | ⚠️ Partial — no instance_id, status, type, etc. |
| `PostReply` | `comments` | `CommentRow` (comment.rs) | ⚠️ Partial — no instance_id, etc. |
| `Vote` | `votes` | `VoteRow` (voting.rs) | ✅ Basic |
| `CommentVote` | `comment_votes` | — (no struct) | 🔴 Table exists, no handler |
| `Tag` | `tags` | `TagRow` (tag.rs) | ✅ Basic |
| `PostTag` | `post_tags` | — (no struct) | 🔴 Table exists, no handler |
| `Event` | `events` | `EventRow` (event.rs) | ✅ Basic |
| `Poll` | `polls` | `PollRow` (poll.rs) | ✅ Basic |
| `PollOption` | `poll_options` | `PollOptionRow` (poll.rs) | ✅ Basic |
| `PollVote` | `poll_votes` | — (no struct) | 🔴 Table exists, no handler |
| `Reaction` | `reactions` | `ReactionRow` (reaction.rs) | ✅ Basic |
| `Favorite` | `favorites` | — (no struct, raw SQL) | ⚠️ Working but no typed struct |
| `Notification` | `notifications` | `NotificationRow` (notification.rs) | ✅ Basic |
| `UserSettings` | `user_settings` | `SettingsRow` (user_settings.rs) | ✅ Basic |
| `UserFollows` | `user_follows` | — (no struct) | 🔴 Table exists, handler exists |
| `ModLog` | `mod_log` | `ModLogRow` (modlog.rs) | ✅ Basic |
| `Media` | `media` | `MediaRow` (media.rs) | ✅ Basic |
| `Video` | `videos` | `VideoRow` (video.rs) | ✅ Basic |
| `ChatMessage` | `chat_messages` | `ChatMessage` (chat.rs) | 🔴 Stub — no DB persistence |
| `Conversation` | `conversations` | `ConversationResponse` (chat.rs) | 🔴 Stub — in-memory only |
| `ConversationMember` | `conversation_members` | — | 🔴 Table exists, no handler |
| `Instance` | — (no table) | — | 🔴 Missing — Python has rich Instance model |
| `InstanceBlock` | `instance_blocks` | — (raw SQL in instance.rs) | ⚠️ Working but no typed struct |
| `Report` | — (no table) | — | 🔴 Missing |
| `Domain` | — (no table) | — | 🔴 Missing |
| `Topic` | — (no table) | — | 🔴 Missing (Python "topics" = threaded conversations) |
| `Feed` | — (no table) | — | 🔴 Missing (Python "feeds" = topic categories) |
| `CmsPage` | — (no table) | — | 🔴 Missing |
| `Emoji` | — (no table) | — | 🔴 Missing |
| `Language` | — (no table) | — | 🔴 Missing |
| `Role` | — (no table) | — | 🔴 Missing |
| `RolePermission` | — (no table) | — | 🔴 Missing |
| `Site` | — (no table) | — | 🔴 Missing (Python has site-level config model) |
| `BannedInstances` | `instance_blocks` | — (combined) | ⚠️ Simplified |
| `AllowedInstances` | — (no table) | — | 🔴 Missing |
| `DefederationSubscription` | — (no table) | — | 🔴 Missing |
| `InstanceRole` | — (no table) | — | 🔴 Missing |
| `InstanceBan` | — (no table) | — | 🔴 Missing |
| `UserRegistration` | — (no table) | — | 🔴 Missing |
| `File` | `media` | `MediaRow` (media.rs) | ⚠️ Simplified |
| `BlockedImage` | — (no table) | — | 🔴 Missing |
| `ActivityPubLog` | — (no table) | — | 🔴 Missing |
| `CronJobLog` | — (no table) | — | 🔴 Missing |

---

## 4. Data Models & Schema Comparison

### Python PieFed Models (50+ models)

The Python version uses SQLAlchemy ORM with ~50 model classes. Key characteristics:
- **Instance-aware:** Most models have `instance_id` foreign key for federation
- **Rich status fields:** Post status (draft/reviewing/published/scheduled), report states
- **Role-based access:** `Role`, `RolePermission` models for fine-grained permissions
- **Subscription system:** CommunityMember with roles (owner/moderator/member/banned)
- **Notification types:** 15+ notification types (user, community, topic, post, reply, feed, mention, message, ban, etc.)
- **Report system:** Full report workflow (new → escalated → appealed → resolved → discarded)
- **Defederation:** `BannedInstances`, `AllowedInstances`, `DefederationSubscription`
- **ActivityPub logging:** `ActivityPubLog` for debugging federation
- **Cron logging:** `CronJobLog` for maintenance task tracking

### Rust pyfedi-rs Schema (29 tables)

The Rust version uses raw SQL with 29 tables. Key characteristics:
- **Simplified:** No instance_id on most tables (single-instance focus)
- **Basic status:** Only `scheduled_posts.status` has status tracking
- **No roles:** No Role/RolePermission models
- **Simple membership:** `community_members` with basic role column
- **Limited notifications:** Basic notification_type string, no typed enum
- **No reports:** No Report model
- **No defederation tracking:** Only basic instance_blocks
- **No AP logging:** No ActivityPubLog
- **No cron logging:** No CronJobLog

### Tables Present in Python but Missing in Rust

| Python Table | Purpose | Rust Equivalent |
|-------------|---------|-----------------|
| `instance` | Federated instance tracking | — (missing) |
| `instance_role` | Instance admin roles | — (missing) |
| `instance_ban` | Instance-level bans | — (missing) |
| `allowed_instances` | Allowlist for federation | — (missing) |
| `defederation_subscription` | Defederation subscriptions | — (missing) |
| `topic` | Threaded conversations (like Reddit posts) | — (missing, posts serve this role) |
| `feed` | Topic categories (like subreddits) | — (missing, communities serve this role) |
| `report` | Content reports | — (missing) |
| `domain` | Blocked domains | — (missing) |
| `role` | User roles | — (missing) |
| `role_permission` | Role permissions | — (missing) |
| `site` | Site-level configuration | — (missing) |
| `cms_page` | CMS pages | — (missing) |
| `emoji` | Custom emoji | — (missing) |
| `language` | Supported languages | — (missing) |
| `user_registration` | Pending registrations | — (missing) |
| `blocked_image` | Blocked image hashes | — (missing) |
| `activity_pub_log` | AP message logging | — (missing) |
| `cron_job_log` | Cron task logging | — (missing) |
| `notification_subscription` | User notification preferences | — (missing) |
| `user_note` | Admin user notes | — (missing) |

---

## 5. Authentication & Authorization

### Python PieFed Auth

| Feature | Implementation |
|---------|---------------|
| **Password Hashing** | Werkzeug (PBKDF2) |
| **Session Management** | Flask-Login (server-side sessions) |
| **JWT Tokens** | PyJWT (for API auth) |
| **Passkeys** | WebAuthn (app/auth/passkeys.py, app/user/passkeys.py) |
| **LDAP** | ldap3 (app/ldap_utils.py) |
| **OAuth** | Social login support (app/auth/oauth_util.py) |
| **Rate Limiting** | Flask-Limiter (Redis-backed) |
| **CSRF Protection** | Flask-WTF (form-level CSRF tokens) |
| **Email Verification** | SMTP-based verification flow |
| **Onboarding** | Multi-step onboarding (app/auth/onboarding.py) |
| **Roles** | Admin, Staff, Moderator, Member, Banned |
| **Permissions** | Fine-grained via RolePermission model |

### Rust pyfedi-rs Auth

| Feature | Implementation | Status |
|---------|---------------|--------|
| **Password Hashing** | Argon2 (argon2 crate) | ✅ Working |
| **Session Management** | tower-sessions (MemoryStore) | ⚠️ Configured but not wired |
| **JWT Tokens** | — | 🔴 Missing |
| **Passkeys** | — | 🔴 Missing |
| **LDAP** | — | 🔴 Missing |
| **OAuth** | — | 🔴 Missing |
| **Rate Limiting** | — | 🔴 Missing |
| **CSRF Protection** | — | 🔴 Missing (JSON API, no forms) |
| **Email Verification** | — | 🔴 Missing |
| **Onboarding** | — | 🔴 Missing |
| **Roles** | — | 🔴 Missing (no Role model) |
| **Permissions** | — | 🔴 Missing (no permission checks) |
| **Token Format** | `token-{user_uuid}` (opaque) | ⚠️ Working but not validated |

### Auth Flow Comparison

**Python:**
1. User registers → email verification → admin approval (if configured)
2. Login → Flask-Login session cookie + JWT token
3. API requests → `Authorization: Bearer {jwt_token}` header
4. Middleware validates JWT, loads user into `current_user`
5. Route decorators check permissions (`@login_required`, `@permission_required`)

**Rust:**
1. User registers → immediately active (no verification)
2. Login → returns `token-{user_id}` string
3. API requests → token passed in request body (not header)
4. **No middleware validation** — handlers use hardcoded placeholder user IDs
5. **No permission checks** — all endpoints are publicly accessible

---

## 6. API Endpoint Mapping

### Python Alpha API (Flask-Smorest)

The Python API is organized into blueprints:
- `site_bp` — Site info, instance chooser
- `misc_bp` — Search, resolve object, modlog
- `comm_bp` — Community CRUD, moderation
- `feed_bp` — Feed CRUD, follow
- `topic_bp` — Topic listing
- `user_bp` — User profile, settings, notifications
- `reply_bp` — Reply CRUD, voting, reports
- `post_bp` — Post CRUD, voting, polls, reports
- `private_message_bp` — Private messaging
- `upload_bp` — Image upload
- `admin_bp` — Admin registration approval

### Rust API Routes

The Rust API uses Axum routes defined in `main.rs`:
- `/api/*` — All REST endpoints
- `/api/chat/*` — Chat endpoints
- `/{username}` — ActivityPub actor
- `/{name}` — ActivityPub community actor
- `/.well-known/webfinger` — WebFinger

### Endpoint Count Comparison

| Category | Python Endpoints | Rust Endpoints | Coverage |
|----------|-----------------|----------------|----------|
| **Site** | ~8 | 1 (health) | 12% |
| **Auth** | ~6 | 2 (register, login) | 33% |
| **Community** | ~20 | 4 (list, create, settings get/update) | 20% |
| **Post** | ~25 | 4 (list, create, move, schedule) | 16% |
| **Reply/Comment** | ~20 | 2 (list, create) | 10% |
| **User** | ~25 | 4 (profile, update, follow, unfollow) | 16% |
| **Vote** | ~4 | 1 (vote) | 25% |
| **Reaction** | ~2 | 2 (react, list) | 100% |
| **Poll** | ~2 | 2 (create, vote) | 100% |
| **Favorite** | ~2 | 2 (toggle, list) | 100% |
| **Tag** | ~4 | 2 (list, create) | 50% |
| **Search** | ~2 | 1 | 50% |
| **Notification** | ~6 | 3 (list, mark_read, mark_all_read) | 50% |
| **Admin** | ~40+ | 3 (block, unblock, list_blocks) | 8% |
| **Chat/PM** | ~10 | 4 (ws, create_conv, send, list) | 40% |
| **Upload** | ~4 | 3 (media upload, media list, video) | 75% |
| **Modlog** | ~2 | 1 | 50% |
| **ActivityPub** | ~10 | 3 (actor, community, webfinger) | 30% |
| **RSS** | ~2 | 1 | 50% |
| **TOTAL** | ~190+ | ~43 | ~23% |

---

## 7. Federation (ActivityPub)

### Python PieFed Federation

| Feature | Status |
|---------|--------|
| **Inbox Processing** | ✅ Full implementation |
| **Outbox Sending** | ✅ Full implementation |
| **Signature Verification** | ✅ HTTP Signatures (app/activitypub/signature.py) |
| **Actor Endpoints** | ✅ User + Community actors |
| **WebFinger** | ✅ Full implementation |
| **Federation Queue** | ✅ Celery-based async queue |
| **Instance Tracking** | ✅ Full Instance model with dormancy |
| **Defederation** | ✅ Block/unblock instances |
| **Shared Inbox** | ✅ Optimized delivery |
| **Activity Types** | ✅ Create, Update, Delete, Follow, Like, Announce, etc. |
| **Anti-Spam** | ✅ New community approval, posting restrictions |
| **Federation Logs** | ✅ ActivityPubLog for debugging |

### Rust pyfedi-rs Federation

| Feature | Status |
|---------|--------|
| **Inbox Processing** | 🔴 Missing |
| **Outbox Sending** | 🔴 Missing |
| **Signature Verification** | 🔴 Missing |
| **Actor Endpoints** | ⚠️ Stub — basic JSON-LD |
| **WebFinger** | ⚠️ Stub — basic implementation |
| **Federation Queue** | 🔴 Missing (no background tasks) |
| **Instance Tracking** | 🔴 Missing (no Instance model) |
| **Defederation** | ⚠️ Basic — instance_blocks table only |
| **Shared Inbox** | 🔴 Missing |
| **Activity Types** | 🔴 Missing |
| **Anti-Spam** | 🔴 Missing |
| **Federation Logs** | 🔴 Missing |

---

## 8. Admin Features

### Python PieFed Admin

| Feature | Status |
|---------|--------|
| **Admin Dashboard** | ✅ Full web UI with system stats |
| **User Management** | ✅ List, edit, ban, unban, approve registrations |
| **Community Management** | ✅ List, edit, delete, moderate |
| **Post Management** | ✅ List, edit, delete, approve, feature, lock |
| **Reply Management** | ✅ List, edit, delete, approve |
| **Report System** | ✅ Full workflow (new → escalated → resolved) |
| **Instance Management** | ✅ Block/unblock, edit, scan |
| **Federation Control** | ✅ Allowlist/blocklist, defederation |
| **Site Settings** | ✅ Full configuration UI |
| **Newsletter** | ✅ Send newsletters to users |
| **Emoji Management** | ✅ Custom emoji CRUD |
| **CMS Pages** | ✅ Static page management |
| **Blocked Images** | ✅ Image hash blocking |
| **Modlog** | ✅ Full moderation log |
| **Import/Export** | ✅ Ban list import/export |
| **Instance Chooser** | ✅ Multi-instance support |
| **Plugin Management** | ✅ Plugin install/config |

### Rust pyfedi-rs Admin

| Feature | Status |
|---------|--------|
| **Admin Dashboard** | 🔴 Missing (no admin UI) |
| **User Management** | 🔴 Missing |
| **Community Management** | 🔴 Missing |
| **Post Management** | 🔴 Missing |
| **Reply Management** | 🔴 Missing |
| **Report System** | 🔴 Missing |
| **Instance Management** | ⚠️ Basic — block/unblock only |
| **Federation Control** | 🔴 Missing |
| **Site Settings** | 🔴 Missing |
| **Newsletter** | 🔴 Missing |
| **Emoji Management** | 🔴 Missing |
| **CMS Pages** | 🔴 Missing |
| **Blocked Images** | 🔴 Missing |
| **Modlog** | ⚠️ Basic — read-only list |
| **Import/Export** | 🔴 Missing |
| **Instance Chooser** | 🔴 Missing |
| **Plugin Management** | 🔴 Missing |

---

## 9. Chat & Messaging

### Python PieFed Chat

| Feature | Status |
|---------|--------|
| **Private Messages** | ✅ Full CRUD with DB persistence |
| **Conversations** | ✅ Threaded conversations |
| **Message Reports** | ✅ Report system for messages |
| **Read Tracking** | ✅ Unread counts, mark as read |
| **Federation** | ✅ AP Create/Update/Delete for messages |
| **Image Attachments** | ✅ Upload in messages |
| **Leave Conversation** | ✅ Soft delete |

### Rust pyfedi-rs Chat

| Feature | Status |
|---------|--------|
| **Private Messages** | 🔴 Stub — no DB persistence |
| **Conversations** | 🔴 Stub — in-memory only |
| **Message Reports** | 🔴 Missing |
| **Read Tracking** | 🔴 Missing |
| **Federation** | 🔴 Missing |
| **Image Attachments** | 🔴 Missing |
| **Leave Conversation** | 🔴 Missing |

---

## 10. Frontend Integration

### Python PieFed Frontend

| Aspect | Implementation |
|--------|---------------|
| **Rendering** | Jinja2 server-side templates |
| **CSS Framework** | Bootstrap-Flask (Bootstrap 5) |
| **JavaScript** | Minimal (progressive enhancement) |
| **Real-time** | Flask-SocketIO (WebSocket) |
| **Assets** | Flask-Compress (gzip), static files |
| **Theme** | Template-based theming |
| **i18n** | Client-side via Flask-Babel |
| **Forms** | Flask-WTF (CSRF-protected forms) |
| **Pagination** | Server-rendered pagination |
| **Search** | Server-rendered search results |

### Rust pyfedi-rs Frontend

| Aspect | Implementation |
|--------|---------------|
| **Rendering** | Leptos 0.8 WASM SPA |
| **CSS Framework** | — (no CSS framework) |
| **JavaScript** | Rust-compiled WASM |
| **Real-time** | WebSocket (echo only) |
| **Assets** | trunk build, static files in `frontend/pkg/` |
| **Theme** | — (no theming) |
| **i18n** | — |
| **Forms** | Reactive forms (Leptos signals) |
| **Pagination** | Client-side |
| **Search** | Client-side API calls |

---

## 11. Background Tasks & Workers

### Python PieFed Tasks (Celery)

| Task Category | Tasks |
|--------------|-------|
| **Federation** | Send activities, process inbox, retry failed deliveries |
| **Email** | Send verification, notifications, newsletters |
| **Maintenance** | Clean old data, update stats, check instances |
| **Moderation** | Auto-approve posts, process reports |
| **Media** | Resize images, generate thumbnails, clean orphans |
| **Search** | Update search indices |

### Rust pyfedi-rs Tasks

| Task Category | Status |
|--------------|--------|
| **Federation** | 🔴 Missing |
| **Email** | 🔴 Missing |
| **Maintenance** | 🔴 Missing |
| **Moderation** | 🔴 Missing |
| **Media** | 🔴 Missing (no processing) |
| **Search** | 🔴 Missing (no indexing) |

---

## 12. Caching & Performance

### Python PieFed Caching

| Layer | Implementation |
|-------|---------------|
| **HTTP Cache** | Flask-Compress (gzip, level 6) |
| **Application Cache** | Flask-Caching (Redis or FileSystem, 300s default) |
| **Database Cache** | SQLAlchemy query caching |
| **Template Cache** | Jinja2 template caching |
| **CDN** | Via nginx reverse proxy |

### Rust pyfedi-rs Caching

| Layer | Implementation |
|-------|---------------|
| **HTTP Cache** | — (no compression) |
| **Application Cache** | — (no caching layer) |
| **Database Cache** | — (no query caching) |
| **Template Cache** | — (WASM, no templates) |
| **CDN** | Via nginx reverse proxy |

---

## 13. Internationalization (i18n)

### Python PieFed i18n

| Feature | Status |
|---------|--------|
| **Languages** | 10 (ca, ceb, de, en, es, fil, fr, ja, uk, zh) |
| **Translation** | Flask-Babel with .po files |
| **Auto-Translation** | LibreTranslate integration |
| **Date/Time** | timezone-aware (ZoneInfo) |
| **Number Formatting** | Locale-aware |

### Rust pyfedi-rs i18n

| Feature | Status |
|---------|--------|
| **Languages** | 🔴 English only |
| **Translation** | 🔴 Missing |
| **Auto-Translation** | 🔴 Missing |
| **Date/Time** | ⚠️ UTC only (chrono) |
| **Number Formatting** | 🔴 Missing |

---

## 14. Plugin System

### Python PieFed Plugins

| Feature | Status |
|---------|--------|
| **Plugin Loader** | ✅ Dynamic loading from `app/plugins/` |
| **Hook System** | ✅ Pre/post hooks for actions |
| **Plugin Config** | ✅ Admin UI for plugin settings |
| **Example Plugin** | ✅ `app/plugins/example_plugin/` |
| **Plugin API** | ✅ Access to app context, models, utilities |

### Rust pyfedi-rs Plugins

| Feature | Status |
|---------|--------|
| **Plugin Loader** | 🔴 Missing |
| **Hook System** | 🔴 Missing |
| **Plugin Config** | 🔴 Missing |
| **Example Plugin** | 🔴 Missing |
| **Plugin API** | 🔴 Missing |

---

## 15. Testing Strategy

### Python PieFed Tests

| Test Type | Count | Tools |
|-----------|-------|-------|
| **Unit Tests** | ~20 | pytest |
| **API Tests** | ~12 | pytest + Flask test client |
| **Integration Tests** | ~5 | pytest + test database |
| **E2E Tests** | — | — |
| **Load Tests** | — | — |

### Rust pyfedi-rs Tests

| Test Type | Count | Tools |
|-----------|-------|-------|
| **Unit Tests** | ~30 | Built-in #[test] |
| **Integration Tests** | 34 | reqwest + live server |
| **E2E Tests** | — | — |
| **Load Tests** | — | — |

**Test Score:** 33/34 integration tests passing (97%)

---

## 16. Deployment Architecture

### Python PieFed Deployment

| Component | Technology |
|-----------|-----------|
| **Web Server** | Gunicorn (WSGI) |
| **Reverse Proxy** | nginx |
| **Task Queue** | Celery workers |
| **Cache/Queue** | Redis |
| **Database** | PostgreSQL + Alembic migrations |
| **Container** | Docker + docker-compose |
| **Process Manager** | systemd (or Docker) |
| **SSL** | Let's Encrypt / Cloudflare |
| **File Storage** | Local + S3 (boto3) |
| **Email** | SMTP (Flask-Mail) |

### Rust pyfedi-rs Deployment

| Component | Technology |
|-----------|-----------|
| **Web Server** | Built-in (tokio::net::TcpListener) |
| **Reverse Proxy** | nginx |
| **Task Queue** | — (none) |
| **Cache/Queue** | — (none) |
| **Database** | PostgreSQL + sqlx::migrate! |
| **Container** | — (not configured) |
| **Process Manager** | systemd |
| **SSL** | Cloudflare tunnel |
| **File Storage** | Local only |
| **Email** | — (none) |

---

## 17. What's Implemented vs Stubbed

### ✅ Fully Implemented (Working)

| Feature | Python | Rust |
|---------|--------|------|
| User registration | ✅ | ✅ |
| User login | ✅ | ✅ |
| Password hashing | ✅ | ✅ (Argon2) |
| Community CRUD | ✅ | ✅ |
| Post CRUD | ✅ | ⚠️ (create/list only) |
| Comment CRUD | ✅ | ⚠️ (create/list only) |
| Voting | ✅ | ✅ |
| Reactions | ✅ | ✅ |
| Polls | ✅ | ✅ |
| Favorites | ✅ | ✅ |
| Tags | ✅ | ✅ |
| Hashtags | ✅ | ✅ |
| Search | ✅ | ⚠️ (ILIKE only) |
| Events | ✅ | ✅ |
| Scheduled posts | ✅ | ✅ |
| Notifications | ✅ | ⚠️ (basic) |
| User profiles | ✅ | ✅ |
| User settings | ✅ | ✅ |
| User following | ✅ | ✅ |
| Media upload | ✅ | ✅ |
| Video upload | ✅ | ✅ |
| Modlog | ✅ | ⚠️ (basic) |
| Instance blocking | ✅ | ✅ |
| RSS feeds | ✅ | ✅ |
| ActivityPub actors | ✅ | ⚠️ (stub) |
| WebFinger | ✅ | ⚠️ (stub) |

### ⚠️ Partially Implemented

| Feature | Python | Rust |
|---------|--------|------|
| Post editing | ✅ | 🔴 |
| Post deletion | ✅ | 🔴 |
| Post locking | ✅ | 🔴 |
| Post featuring | ✅ | 🔴 |
| Comment editing | ✅ | 🔴 |
| Comment deletion | ✅ | 🔴 |
| Community joining | ✅ | 🔴 |
| Community leaving | ✅ | 🔴 |
| Community moderation | ✅ | 🔴 |
| User banning | ✅ | 🔴 |
| Report system | ✅ | 🔴 |
| Admin dashboard | ✅ | 🔴 |
| Email notifications | ✅ | 🔴 |
| Private messaging | ✅ | 🔴 (stub) |
| Federation | ✅ | 🔴 (stub) |

### 🔴 Missing Entirely

| Feature | Python | Rust |
|---------|--------|------|
| JWT authentication | ✅ | 🔴 |
| Passkey auth | ✅ | 🔴 |
| LDAP auth | ✅ | 🔴 |
| OAuth | ✅ | 🔴 |
| Background tasks | ✅ | 🔴 |
| Caching | ✅ | 🔴 |
| i18n | ✅ | 🔴 |
| Plugins | ✅ | 🔴 |
| NNTP | ✅ | 🔴 |
| Rate limiting | ✅ | 🔴 |
| CSRF protection | ✅ | 🔴 |
| Email verification | ✅ | 🔴 |
| Onboarding | ✅ | 🔴 |
| Role-based access | ✅ | 🔴 |
| Report workflow | ✅ | 🔴 |
| Instance tracking | ✅ | 🔴 |
| Defederation | ✅ | 🔴 |
| Image processing | ✅ | 🔴 |
| Markdown rendering | ✅ | 🔴 |
| HTML sanitization | ✅ | 🔴 |
| Topic system | ✅ | 🔴 |
| Feed system | ✅ | 🔴 |
| CMS pages | ✅ | 🔴 |
| Custom emoji | ✅ | 🔴 |
| User notes | ✅ | 🔴 |
| Blocked images | ✅ | 🔴 |
| Import/export | ✅ | 🔴 |
| Instance chooser | ✅ | 🔴 |
| Docker support | ✅ | 🔴 |

---

## 18. Migration Path

### Database Migration

1. **Export Python data:** `pg_dump` from Python PieFed PostgreSQL
2. **Schema mapping:** Python models → Rust tables (see Section 4)
3. **Data transform:** Python integer IDs → Rust TEXT UUIDs
4. **Import:** `psql` into Rust database
5. **Verify:** Run integration tests against imported data

### API Migration

1. **Endpoint mapping:** Python Alpha API → Rust routes (see Section 6)
2. **Client updates:** Update frontend to use new endpoint paths
3. **Backward compatibility:** Consider nginx rewrite rules for old paths

### Feature Parity Roadmap

| Phase | Features | Priority |
|-------|----------|----------|
| **Phase 1** | Auth middleware, JWT, permission checks | Critical |
| **Phase 2** | Post/Comment CRUD (edit, delete, lock), Community join/leave | Critical |
| **Phase 3** | Admin dashboard, User management, Report system | High |
| **Phase 4** | Federation (inbox, outbox, signatures) | High |
| **Phase 5** | Background tasks, Caching, Email | Medium |
| **Phase 6** | i18n, Plugins, NNTP, Passkeys | Low |

---

## 19. Known Gaps & Missing Features

### Critical Gaps

1. **No auth middleware** — tokens generated but never validated
2. **No permission system** — all endpoints publicly accessible
3. **No post/comment editing or deletion** — users can't manage their content
4. **No community membership** — can't join/leave communities
5. **No moderation tools** — can't ban users, lock posts, etc.
6. **No federation** — single-instance only
7. **No background tasks** — no async processing
8. **No caching** — every request hits the database

### High-Priority Gaps

9. **No admin UI** — can't manage users, communities, reports
10. **No report system** — can't report content
11. **No email notifications** — users not notified of activity
12. **No private messaging** — chat is stubbed
13. **No markdown rendering** — raw text only
14. **No image processing** — uploads stored as-is
15. **No rate limiting** — vulnerable to abuse
16. **No CSRF protection** — vulnerable to CSRF attacks

### Medium-Priority Gaps

17. **No i18n** — English only
18. **No plugins** — no extensibility
19. **No NNTP** — no Usenet access
20. **No passkeys** — no modern auth
21. **No LDAP** — no enterprise auth
22. **No OAuth** — no social login
23. **No Docker support** — manual deployment only
24. **No search indexing** — slow search on large datasets

### Low-Priority Gaps

25. **No topic system** — Python has threaded "topics"
26. **No feed system** — Python has "feeds" (topic categories)
27. **No CMS pages** — no static content management
28. **No custom emoji** — no emoji customization
29. **No user notes** — no admin annotations
30. **No blocked images** — no image hash blocking
31. **No import/export** — no data portability
32. **No instance chooser** — no multi-instance support

---

*This document should be updated as features are implemented. The goal is full parity with Python PieFed 1.8.0-dev.*
