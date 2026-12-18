> Current-state pointer: [docs/STATUS.md](STATUS.md) (derived 2026-11-26; this file is retained).

# PieFed (pyfedi) → PieFed-RS Parity Matrix

> **Purpose**: First-step survey for the multi-session Python→Rust port effort. Maps what upstream
> pyfedi (Flask, codeberg.org/rimu/pyfedi) has vs what the Rust/Axum port `piefed-rs` implements,
> per tagged release milestone.
>
> **Generated**: 2026-08-14 · **Survey only** — no source modified.
>
> **Superseded on route counts (2026-11-11).** The "~576 route decorators / ~486 unique"
> figure below came from a grep that only matches the blueprint named `bp` and counts
> commented-out decorators. Measured with `ast` (`deploy/route_manifest.py`, see
> `docs/route-manifest.csv`): **630 decorators, 415 answer GET, 364 page-shaped**. The
> port's own coverage is `docs/parity-budget.md` (10/364 today), and the method — plus
> the two traps in comparing against a live reference — is `docs/parity.md`. Everything
> else in this survey (what upstream has, per feature area) still stands.
>
> **Sources**:
> - Upstream: `/path/to/pyfedi` @ `v1.7.8` (74 v1.x tags; junk tags `v1.7.10`/`v1.7.91` ignored)
> - Port: `/path/to/piefed-rs` (Axum backend `backend/src/*.rs`, 32 files; Leptos CSR skeleton `frontend/`; 81-table schema `migrations/000_clean_schema.sql`)

---

## 0. Executive Summary

| Metric | pyfedi (upstream) | piefed-rs (port) |
|---|---|---|
| Web framework | Flask 3 + Jinja templates | Axum 0.8 (API-only; no HTML rendering) |
| Route modules | 16 blueprint modules + `api/alpha` (131 documented API routes) | 30 backend modules (incl. helpers) |
| HTTP routes | ~576 route decorators (~486 unique HTML/AP + ~131 API-alpha) | ~125 leaf route registrations (~107 unique paths) |
| Backend LOC | ~60K (incl. 268 Alembic migrations) | ~13.9K Rust |
| DB tables | ~89 (across 268 migrations) | 81 (single clean-schema migration) |
| Frontend | Full server-rendered Jinja UI + themes | Leptos CSR skeleton (67 LOC) + Photon (SvelteKit) reference |
| Tests | extensive pytest suite | 34 integration tests (backend) |

**Headline gaps**: (1) ActivityPub federation is **stub-only** (actors + webfinger + nodeinfo + echo inbox — no outbox, no federation processing, no send queue); (2) the **entire HTML UI layer** is absent (Rust port is API-only; frontend is a placeholder); (3) **whole feature areas missing**: feeds (RSS ingestion/Fetcher), topics, domains, wiki, filters, bookmarks list, passkeys, OAuth (Google/Mastodon/Discord), email/notifications pipeline, newsletters, NNTP, plugins, LDAP, translation, admin CMS/emoji/blocked-images, moderation detail surfaces; (4) **schema drift** on secondary tables (flair, event, chat, modlog, scheduled_post); (5) **no auth on 39 handlers** that should require it; (6) chat WebSocket is an **echo server**, not real messaging.

---

## 1. Feature-Area Parity Table

Status legend: ✅ implemented · 🟡 partial (subset of upstream behavior) · 🟠 stub (plausible but hollow) · ❌ missing

| # | Feature area | pyfedi module(s) | piefed-rs module(s) | Status | Notes |
|---|---|---|---|---|---|
| 1 | Auth (register/login/logout, sessions) | `auth` | `auth.rs`, `auth_middleware.rs` | 🟡 | JWT (24h) instead of Flask sessions; **no logout, no CSRF, no email verification, no onboarding, no rate-limit pages** |
| 2 | OAuth / external login (Google, Mastodon, Discord) | `auth/oauth_util.py` | — | ❌ | 11 routes in pyfedi; none in port |
| 3 | Passkeys | `auth/passkeys.py` | — | ❌ | `passkey` table exists in schema but **zero code refs** |
| 4 | LDAP login | `ldap_utils.py` | — | ❌ | `/test_ldap`, `/test_ldap_login` only in pyfedi |
| 5 | Communities (CRUD, join/leave, mods, bans, blocks) | `community` | `community.rs`, `community_settings.rs` | ✅ | Covers join/leave/members/mods/ban/unban/block/report/settings. Missing: wiki, invite tokens, rate feature, flairs, membership page, theme toggle, remote fixup |
| 6 | Community wiki | `community` (wiki routes) | — | ❌ | 9 wiki routes + `community_wiki_page`/`_revision` tables exist in schema but unused |
| 7 | Community flairs | `community` + `api/alpha` | — (schema table only) | ❌ | `community_flair` schema **diverges** from pyfedi (name/icon/colour vs flair/text_color/background_color/blur_images) |
| 8 | Posts (CRUD, sort, bookmarks, cross-posts, move) | `post` | `post.rs`, `post_move.rs`, `scheduled_post.rs` | 🟡 | CRUD + lock/feature/pin/hide/bookmark/cross-posts/move/schedule present. Missing: embeds/oembed, ical, AI-check, source view, lazy replies, share-to-Mastodon, reminder, sticky/instance_sticky, post teaser translate |
| 9 | Comments (CRUD, answers, distinguish, bookmarks) | `post` (comment routes) | `comment.rs` | 🟡 | CRUD + lock/distinguish/mark-answer/bookmark/report. Missing: collapse, inline reply ajax, emoji reactions on comments, source swap, voting-activity, comment reminders |
| 10 | Voting (posts & comments, emoji votes) | `post` | `voting.rs` | 🟡 | Post/comment vote + vote lists + ranking recalc. Missing: emoji vote paths (`/{vote_direction}/{federate}/{emoji}`), vote quota, federate flag |
| 11 | Polls | `post` (`poll/*`) | `poll.rs` | ✅ | create/vote/results |
| 12 | Reactions (emoji) | `post` (`emoji_*`) | `reaction.rs` | 🟡 | react + get; pyfedi ties reactions to post/comment/teaser context with emoji list menus |
| 13 | Favorites / bookmarks | `user` (`/bookmarks`) | `favorite.rs`, `post.rs` toggle_bookmark | 🟡 | toggle + list favorites; **no bookmarks/comments page, no bookmark lists by type** |
| 14 | Search | `search`, `api/alpha misc` | `search.rs` | 🟡 | basic search + suggest; no resolve_object, no remote post retrieval, no community-id/sort params honored |
| 15 | Tags | `tag` | `tag.rs`, `hashtag.rs` | 🟡 | CRUD + posts by tag + trending hashtags; missing tag feeds, tag cloud, banned tags, tag formatting |
| 16 | Topics | `topic` | — (schema table only) | ❌ | 6 routes; topic table exists but no code |
| 17 | Feeds (curated RSS ingestion, Fetcher) | `feed` | — (schema tables only) | ❌ | 14 routes; `feed`/`feed_item` tables exist but **no code uses them** |
| 18 | RSS output | `feed`, `topic`, `tag`, `main` | `rss.rs` | 🟡 | community + user RSS only; no tag/topic/feed RSS, mislabeled content-type |
| 19 | Domains | `domain` | — (schema table only) | ❌ | 9 routes; `domain`/`domain_block` tables exist but no code |
| 20 | Instance management / federation lists | `instance`, `admin` | `instance.rs`, `admin.rs` (instances) | 🟡 | list/get/block/unblock/trust; missing instance people/posts pages, offline instance creation, allowlist mode |
| 21 | Modlog | `main` (`/modlog`) | `modlog.rs` | 🟡 | list + entry; missing admin/community moderation workflows, modlog search suggestions |
| 22 | Reports & moderation | `admin`, `community`, `post` | `admin.rs` (reports), `community.rs` (report) | 🟡 | admin list/resolve + community report; missing per-module report workflows, escalate/ignore, report pages, report lists per type |
| 23 | Admin dashboard | `admin` | `admin.rs` | 🟡 | settings/users/ban/role/reports/communities/instances/registration. Missing: topics, CMS pages, emoji admin, blocked images, federation tools (preload/remote-scan/ban-lists), newsletters, permissions, masquerade, activity replay, user edit/resend email, blocked image purge |
| 24 | User profiles & settings | `user` | `profile.rs`, `user_settings.rs` | 🟡 | profile + settings + avatar/cover + follow/block/report; missing: user notes, filters UI, blocked lists pages, import/export settings, notifications page, read-posts page, hidden posts (table exists, unused), user files (schema table missing), OAuth connect, flair unblock |
| 25 | Notifications | `user` | `notification.rs` | 🟡 | list/read/unread/all-read/unread-count/preferences; missing: goto/delete single, email notifications, notification state per type. **Mentions closed 2026-10-15 (`41b87c4`)**: a reply that names `@user@server` now writes a `NOTIF_MENTION` row (subtype `comment_mention`) — which is what `/api/alpha/user/mentions` reads — carries a `Mention` in the federated Note's `tag`, and enqueues a copy to each mentioned remote actor's inbox. Still open: the list endpoint's *shape* (upstream returns `notif_id`/`notif_subtype`/`notif_body`/`status` per item plus `counts`, this port returns its own object), and the subtype-driven unread buckets (`replies`/`mentions`/`private_messages`/`other`). |
| 26 | Scheduled posts | `user` (`/scheduled_posts`) | `scheduled_post.rs` | 🟡 | schedule/list/cancel; missing scheduled post editing UI |
| 27 | Chat / private messages | `chat` | `chat.rs` | 🟡 | REST conversations + **echo-only WebSocket**; missing: message HTML/encryption/delete/report, ban-from-mod, instance block from chat, blocked/denied pages, refresh-conversation |
| 28 | Media uploads | `api/alpha upload`, `user` files | `media.rs`, `video.rs` | 🟡 | upload/list/delete + community media + video; missing: user file manager, image delete by id, remote media handling, S3 support |
| 29 | Events | — (community events) | `event.rs` | 🟡 | event CRUD; missing event attendance/join-mode/fees/tickets (schema drift: 14 event columns missing) |
| 30 | ActivityPub federation | `activitypub` | `activitypub.rs` | 🟠 | Actor + community actor, webfinger, nodeinfo; inbox with **real signature verification** (date window, a floor on the signed set, digest exactly when a body exists, `(expires)` honoured) and Follow/Accept/Reject; **outbound delivery** of Create/Update/Delete/Like/Undo/Announce/Accept through a signed send queue with upstream's retry policy (429/5xx backoff, 410/418 gone-for-ever, dormant instances left waiting, a week's retention). **Still absent: no outbox endpoint, no AP object rendering (posts/comments), no featured, no moderators/followers collections, no host-meta, no `/api/v3` Lemmy-compat, no bridgy-fed, and inbound activity types beyond the dispatch's current set** |
| 31 | API (Lemmy-compatible `/api/v3` & `/api/v1` Mastodon) | `activitypub`, `api/alpha` | — | ❌ | pyfedi exposes `/api/v1/instance`, `/api/v3/site`, `/api/v3/federated_instances`, `/api/is_ip_banned`, `/api/is_email_banned`; none in port |
| 32 | API `/api/alpha` (flask-smorest, 131 routes) | `api/alpha` | — (partial: `/api/posts`, `/api/comments`, …) | ❌ | **No port of the documented API surface at all** — port invented its own REST layout instead |
| 33 | NNTP bridge | `nntp` | — | ❌ | Standalone server (`run_nntp.py`), no HTTP routes |
| 34 | Email (outbound, verification, newsletters, digests) | `email.py` | — | ❌ | no SMTP, no verify-email tokens, no resend, no newsletter |
| 35 | Translation / i18n | `translation.py`, `translations/` | `post.rs` translate (stub) | ❌ | LibreTranslate integration missing; `translate_post` returns literal `[Translation to X not implemented]` |
| 36 | Markdown extras (code highlighting, YouTube embeds, spoilers, image gallery) | `markdown_extras.py` | — | ❌ | |
| 37 | Plugins (hook system) | `plugins/` | — | ❌ | |
| 38 | Inoculation (anti-cult links block) | `inoculation.py` | — | ❌ | site setting exists in schema? no code |
| 39 | Dev tools (`/dev/tools`, perf test) | `dev`, `main` (`/test_*`, `/perf_test`) | — | ❌ | |
| 40 | Frontend / HTML UI | `templates/` (Jinja, themes) | `frontend/` Leptos CSR skeleton (67 LOC) | ❌ | SPA fallback serves `index.html`; no real UI |
| 41 | Background jobs (Celery, cron, send queue, maintenance) | `app/shared/tasks`, `send_queue.sh`, `weekly.sh` | — | 🟠 | **`send_queue` is implemented**: an interval drain signs each request at send time and applies upstream's retry policy, delivered rows are retained for a week, and `GET /admin/drain-send-queue` runs both by hand. **The instance-health half of the maintenance sweep now exists too** (`backend/src/instance_health.rs`, hourly interval, and `POST /api/admin/instances/health` to run it by hand): NodeInfo discovery → NodeInfo → `/api/v3/site`, writing `software`, `version`, `failures`, `dormant`, `gone_forever` (with `start_trying_again = now + 5 days` past five failures and `gone_forever` past twelve) and `liability` by upstream's own rules (`app/shared/tasks/maintenance.py:530-690`). Two corrections against what this row said before: `instance.liability` **does** exist here — migration 006 added it alongside `instance.defederated` (the earlier "no column here" was wrong) — and `failures`/`dormant`/`gone_forever` were read by the send queue and two admin listings while **nothing wrote them**, so a remote instance could not become dormant and `liability` could only ever hold what hand-written SQL left behind. Not ported from that loop, and named rather than approximated: the same response's remote **instance admin roles** (needs an `instance_role` table this port lacks) and **custom emoji** (no reader), plus upstream's Lemmy stale-href workaround. What remains of this row is `cron_job_log` (still unused) and the `weekly.sh` jobs |
| 42 | Rate limiting | `app` (flask-limiter) | — | ❌ | |
| 43 | Caching (Redis) | `app` (redis cache) | — | ❌ | config has REDIS_URL; no usage |
| 44 | Security (CSRF, HSTS, security.txt, robots, sitemap) | `main` | — | ❌ | |

---

## 2. Per-Release Feature Introductions (pyfedi v1.0.0 → v1.7.8)

Commit counts per range (from `git log --oneline <a>..<b>`):

| Release | Commits | Notable new features / modules / routes |
|---|---|---|
| **v1.1.0** | 884 | OAuth suite (**Google + Mastodon + Discord** login/connect/authorize/callback — 11 routes); plugin hook system (`app/plugins/`); LDAP utils; admin `create_offline_instance`; community owner make/remove; post lazy replies + inline reply AJAX + flair get; comment vote federation; notification read/unread; scheduled posts page; `/health`, `/test_ip`, `/test_ldap`; tag community page; AP `/f/<actor>/<feed_owner>` |
| **v1.2.0** | 433 | Explore page + menus; `rsl.xml`; content-warning page; instance chooser (admin + auth); **translation.py (LibreTranslate)**; post/comment **translate** routes; post reminders; community ical + `fixup_from_remote`; tag posts page; modlog search suggestions; `/health2`, `/test_ldap_login`, `/test_libretranslate`; AP `/post/<id>/context` |
| **v1.3.0** | 415 | **markdown_extras.py** (code highlight, spoilers, embeds); shared domain utils; alpha API domain utils; user **files manager** (`/user/files`); user settings **block lists** (user/community/domain/instance); tag cloud; chat conversation leave; protocol handler; post teaser translate; AP permalink route `/c/<name>/p/<id>/<slug>` |
| **v1.4.0** | 331 | **Emoji reactions** (post/comment emoji_list/emoji_set, vote+emoji paths); **AI content checking** (check_ai/set_ai); post source view (htmx); community **rate/ratings**; admin **emoji management**; admin **masquerade**; honeypot pages; my-year-in-review; share-to-Mastodon; post hide; comment distinguish (later); AP externalInteraction |
| **v1.5.0** | 132 | **Post moving** between communities (post_move); post preview; community search suggestions; chat refresh-conversation; bridgy-fed profile covers; post vote history display |
| **v1.6.0** | 164 | `.well-known/security.txt`; **hidden posts** page (user); **instance_sticky** posts; community **accept_invite** (invite tokens); admin resend_email; auth resend_email route; AP quote_boost_auth; community membership preview |
| **v1.7.0** | 795 | **Random post pages** (`/r/random`, `/random`, nsfw variants); `/index/feed` + feed types; `/add_post`; **bot challenge** (`/bot_challenge/<uuid>`, user variant); webhook; **NNTP server** (`app/nntp/`, `run_nntp.py`); admin **federation tools** (ban_lists, preload, remote_scan); admin `/perf_test`; dev tools activitypub page; community fave + flip_community_theme_allowed; user follow/unfollow + upvotes page; AP `/c/<actor>/subscribe`; post inline reply cancel; `set_ai`; feed `.rss` path route |
| **v1.7.8** | 45 | Post **boost** table + feature; **float post ranking** (ranking_scaled); user_follow PK migration; **block community flair** (deletion); community membership page; community edit page; user flair unblock; OpenDyslexic font + dyslexic CSS; posting-pattern chart; private-community follower fixes |

**Junk tags to ignore**: `v1.7.10`, `v1.7.91` (non-release).

---

## 3. Route-by-Route Gap List (pyfedi routes absent from piefed-rs)

> Port is **API-only** (no HTML routes); every pyfedi HTML route below is missing by design. This table
> lists the *significant* gaps, grouped by module. **~576 pyfedi route decorators vs ~125 port routes**.

### 3.1 `auth` (24 routes; port has register/login/me only)
- `GET /login`, `/logout` (HTML) — port has POST `/api/auth/login`, no logout
- `GET /register` (HTML) — port has POST `/api/auth/register`
- `GET /please_wait`, `/not_trustworthy`, `/check_email`, `/resend_email`, `/reset_password_request`, `/reset_password/<token>`, `/verify_email/<token>`, `/validation_required`, `/permission_denied`
- **All 11 OAuth routes**: google_login/connect/authorize/connect_callback, mastodon_*, discord_*

### 3.2 `activitypub` (44 routes; port has 6)
- `GET /.well-known/host-meta`
- `GET /nodeinfo/2.0`, `/nodeinfo/2.0.json`, `/nodeinfo/2.1.json` (port only has `/nodeinfo/2.1`)
- `GET /api/v1/instance`, `/api/v1/instance/domain_blocks`, `/api/v3/site`, `/api/v3/federated_instances`
- `POST /api/is_ip_banned`, `/api/is_email_banned`
- `GET /u/<actor>/outbox`, `/c/<actor>/outbox`, `/c/<actor>/featured`, `/c/<actor>/moderators`, `/c/<actor>/followers`, `/u/<actor>/followers`, `/f/<actor>/outbox`, `/f/<actor>/following`, `/f/<actor>/moderators`, `/f/<actor>/followers`
- `POST /site_inbox`, `/u/<actor>/inbox`, `/c/<actor>/inbox`, `/f/<actor>/inbox`
- `GET /post/<id>`, `/post/<id>/replies`, `/post/<id>/context`, `/c/<name>/p/<id>/<slug>`, `/comment/<id>` (AP object views)
- `GET /activities/<type>/<id>`, `/activity_result/<id>`, `/activitypub/externalInteraction`, `/quote_boost_auth`, `/testredis`

### 3.3 `community` (58 routes; port has ~16)
- Community **wiki**: `/moderate/wiki`, `/moderate/wiki/add`, `/wiki/<slug>`, `/wiki/<slug>/<rev>`, `/wiki/<slug>/<rev>/revert`, `/moderate/wiki/<page>/edit`, `/moderate/wiki/<page>/revisions`, `/moderate/wiki/<page>/delete` (8 routes)
- **Rate/ratings**: `/c/<actor>/rate`, `/c/<actor>/ratings`, `/community/rate_moderation_denied`
- **Invites**: `/<actor>/invite`, `/<actor>/accept_invite/<token>`
- Moderation: `/<actor>/moderate`, `/moderate/subscribers`, `/moderate/comments`, `/moderate/modlog`, `/moderate_report/<id>/escalate|resolve|ignore`, `/moderate/flair`, `/my_flair`
- Flairs: `/community/<id>/flair/<flair_id>`, `/community/<id>/flair/<flair_id>/delete`
- Misc: `/add_local`, `/add_remote`, `/search-names`, `/<actor>/feed`, `/<actor>/ical`, `/<actor>/subscribe|unsubscribe`, `/join_then_add`, `/submit`, `/submit/<type>`, `/edit`, `/delete`, `/moderators`, `/moderators/add|remove|find`, `/make_owner|remove_owner`, `/block`, `/ban_user_community|unban_user_community`, `/kick_user_community`, `/flip_community_theme_allowed`, `/notification`, `/fave`, `/<actor>/move`, `/leave_all`, `/lookup/<community>/<domain>`, `/check_url_already_posted`, `/community_changed`, `/membership`, `/get_sidebar/<id>`, `/c/<actor>/fixup_from_remote`

### 3.4 `post` (77 routes; port has ~16)
- **Embeds/oembed**: `/post/<id>/embed`, `/embed_code`, `/oembed`
- **Lazy replies**: `/post/<id>/lazy_replies/<nonce>`, `/comment/<id>/cancel_inline`, `/reply_inline/<nonce>`
- **Vote+emoji**: `/<vote_direction>/<federate>`, `/<vote_direction>/<federate>/<emoji>`, `/comment/<id>/<vote_direction>/<federate>`, `/emoji_list`, `/emoji_set`
- **Source view**: `/post/<id>/source/<state>`, `/comment/<id>/source/<state>`
- **AI check**: `/check_ai`, `/set_ai`, `/post_reply/<id>/check_ai`, `/choose_answer|unchoose_answer`
- **Reminders**: `/post/<id>/reminder`, `/post_reply/<id>/reminder`
- **Sticky**: `/post/<id>/sticky/<mode>`, `/instance_sticky/<mode>`
- **Translate**: `/post_teaser/<id>/translate`, `/post_reply/<id>/translate` (port translate is a stub)
- **Misc**: options_menu (3 variants), edit/delete/restore/purge pages, report page, block_user/domain/community/instance, mea_culpa, move page, search_community_suggestions, notification toggle, cross_posts, block_image(+purge), voting_activity, fixup_from_remote, cross-post, post_preview, ical, share_mastodon, find_voters, check_url_already_posted

### 3.5 `user` (58 routes; port has ~14)
- **Bookmarks pages**: `/bookmarks`, `/bookmarks/comments`
- **Notifications UI**: `/notifications`, `/notification/<id>/goto|delete|read|unread`, `/notifications/all_read`
- **Filters**: `/user/settings/filters`, `/filters/add`, `/filters/<id>/edit`, `/filters/<id>/delete`
- **Block lists**: `/user/settings/block/user|community|domain|instance`
- **Files manager**: `/user/files`, `/user/files/delete/<id>`, `/user/files/upload`
- **Settings**: `/user/settings`, `/user/settings/import_export`, `/user/connect_oauth`, `/user/remove_avatar`, `/user/remove_cover`
- **Pages**: `/people`, `/user/<id>`, `/u/<actor>/profile`, `/u/<actor>/upvotes`, `/u/<actor>/ban`, `/u/<actor>/report`, `/u/<actor>/delete`, `/delete_account`, `/u/<actor>/fediverse_redirect`, `/u/<actor>/note`, `/user/<id>/preview`, `/u/<actor>/myfeeds`, `/u/<actor>/feeds`, `/u/<actor>/feed`, `/hidden_posts` (table unused in port), `/scheduled_posts` (API-only in port), `/read-posts`, `/read-posts/<sort>`, `/read-posts/delete`, `/alerts`, `/alerts/<type>/<filter>`, `/user/lookup/<person>/<domain>`, `/user/community/<id>/unblock`, `/user/flair/<id>/unblock`, `/user/newsletter/<id>/<token>/unsubscribe`, `/user/email_notifs/<id>/<token>/unsubscribe`, `/u/<actor>/bot_challenge`

### 3.6 `admin` (51 routes; port has ~14)
- **Topics**: `/topics`, `/topic/add`, `/topic/<id>/edit`, `/topic/<id>/delete`
- **CMS pages**: `/pages`, `/pages/add`, `/pages/<id>/edit`, `/pages/<id>/delete`
- **Emoji admin**: `/emoji`, `/emoji/add`, `/emoji/<id>/edit`, `/emoji/<id>/delete`
- **Blocked images**: `/blocked_images`, `/blocked_image/<id>/edit`, `/blocked_image/add`, `/block_image_purge_posts`, `/blocked_image/<id>/delete`
- **Federation tools**: `/federation`, `/federation/preload`, `/federation/remote_scan`, `/federation/ban_lists`
- **Activities**: `/activities`, `/activity_json/<id>`, `/activity_json/<id>/replay`
- **Users**: `/users`, `/users/add`, `/user/<id>/edit`, `/user/<id>/delete`, `/user/<id>/resend_email`, `/masquerade/<id>`, `/approve_registrations`, `/approve_registrations/<id>/approve|deny`
- **Content/moderation**: `/content`, `/reports`, `/newsletter`, `/permissions`, `/site`, `/misc`, `/instance_chooser`, `/communities`, `/communities/no-topic`, `/communities/low-quality`, `/community/<id>/edit`, `/community/<id>/delete`, `/community/<id>/move/<new_owner>`, `/instance/<id>/edit`, `/instance/create_offline`, `/instances`, `/perf_test`

### 3.7 `feed` (14 routes — **entire module missing**)
- `/feed/new`, `/feed/add_remote`, `/feed/<id>/edit|delete|copy|notification`, `/feed/add_community`, `/feed/list`, `/f/<actor>`, `/f/<feed_name>/submit`, `/feed/<actor>/subscribe|unsubscribe`, `/feed/lookup/<feedname>/<domain>`, `/f/<path:feed_path>.rss`

### 3.8 `domain` (9 routes — **entire module missing**)
- `/d/<domain_id>`, `/d/<domain_id>/feed`, `/domains`, `/domains/banned`, `/domains/unban_all`, `/d/<id>/block|unblock|ban|unban`

### 3.9 `topic` (6 routes — **entire module missing**)
- `/topic/<path:topic_path>`, `/topic/<path:topic_path>.rss`, `/topic/<topic_name>/submit`, `/topic/<id>/notification`, `/topics/new`, `/topic/suggestion-denied`

### 3.10 `tag` (8 routes; port has 3)
- `/tag/<tag>`, `/tag/<tag>/feed`, `/tags`, `/tags/banned`, `/tag/<tag>/ban`, `/tag/<tag>/unban`, `/tags/cloud/<type>/<category_id>` (port has `/tags/{name}/posts` only)

### 3.11 `search` (2 routes; port has 2)
- `GET /retrieve_remote_post` missing (port has `/search` + `/suggest`)

### 3.12 `instance` (6 routes; port has 5)
- `/instance/<domain>/people`, `/instance/<domain>/posts` (HTML browse) missing

### 3.13 `main` (56 routes; port has ~4)
- **Home**: `/home`, `/home/<sort>`, `/home/<sort>/<view_filter>`, `/topics`, `/add_post`, `/communities`, `/modlog`, `/about`, `/privacy`, `/keyboard_shortcuts`, `/communities_menu`, `/explore_menu`, `/topics_menu`, `/feeds_menu`, `/share`, `/protocol_handler`, `/feeds`, `/explore`, `/r/random`, `/random`, `/r/randnsfw`, `/randomnsfw`, `/content_warning`, `/anoobis`, `/bot_challenge/<uuid>`, `/my-year-in-review/<year>`, `/index/feed`, `/index/feed/<feed_type>`, `/find_voters`, `/actor`
- **Dev/test**: `/test`, `/test_email`, `/test_redis`, `/test_ip`, `/test_s3`, `/test_hashing`, `/test_ldap`, `/test_ldap_login`, `/test_libretranslate`, `/honey`, `/honey/<whatever>`, `/replay_inbox`
- **Well-known**: `/robots.txt`, `/.well-known/security.txt`, `/sitemap.xml`, `/rsl.xml`, `/service_worker.js`, `/manifest.json`, `/static/manifest.json`
- `/webhook` (port has `/api/health` only)

### 3.14 `chat` (13 routes; port has 6)
- `/chat`, `/chat/<id>`, `/chat/<to>/new`, `/chat/denied`, `/chat/blocked`, `/chat/empty`, `/chat/ban_from_mod/<user>/<community>`, `/chat/<id>/options`, `/chat/<id>/delete`, `/chat/<instance>/block_instance`, `/chat/<id>/report`, `/chat/refresh-conversation/<id>` — port has REST conversations + echo WS only

### 3.15 `dev` (2 routes — **entire module missing**)
- `/dev/tools`, `/dev/tools/activitypub`

### 3.16 `api/alpha` (131 documented routes — **entire API surface missing**)
Site (5), Misc (search/resolve/suggest/modlog), Community (follow/leave_all/block/mod/ban/flair…), Feed (2), Topic (list), User (20: me/unread/replies/mentions/media/block/notifications/verify_credentials/ban/unban/totp/export/import/list_logins…), Comment (16), Post (22), PrivateMessage (13), Upload (3), Image delete, Admin (registration apps, purge person/community/post/comment), Custom emoji (3), Alpha user (register/captcha/password reset/totp/delete_account…) — **no `/api/alpha` prefix in port at all**; port exposes a parallel, differently-shaped REST API.

---

## 4. piefed-rs Module Classification (stub vs real)

Method: handler-body size, SQL-query density, TODO markers, route registration.

| Module | LOC | Handlers | SQL qry | Verdict | Notes |
|---|---|---|---|---|---|
| `community.rs` | 1317 | 14 | 48 | ✅ implemented | richest module; join/leave/mods/bans/blocks/settings |
| `profile.rs` | 1382 | 12 | 31 | ✅ implemented | profile + settings + follow/block + avatar/cover |
| `comment.rs` | 1098 | 9 | 33 | ✅ implemented | CRUD + lock/distinguish/answer/bookmark/report |
| `admin.rs` | 1125 | 14 | 24 | ✅ implemented | settings/users/roles/reports/instances/registration |
| `post.rs` | 886 | 12 | 22 | 🟡 partial | translate = stub (`[Translation ... not implemented]`); get_post is 70-char passthrough; no sort variants beyond hot/new/top |
| `instance.rs` | 615 | 8 | 19 | ✅ implemented | |
| `activitypub.rs` | 609 | 6 | 9 | 🟠 **stub** | README-confirmed: actors + webfinger + nodeinfo + inbox; no outbox/send/signatures/objects |
| `voting.rs` | 531 | 4 | 20 | ✅ implemented | vote + recalc ranking |
| `media.rs` | 568 | 4 | 9 | 🟡 partial | no S3, no delete-by-id route, no image processing |
| `search.rs` | 364 | 2 | 11 | 🟡 partial | params `_community_id`/`_sort` unused |
| `rss.rs` | 343 | 2 | 4 | 🟡 partial | wrong content-type; only community/user |
| `event.rs` | 289 | 2 | 10 | 🟡 partial | schema drift (14 missing columns) |
| `chat.rs` | 637 | 6 | 21 | 🟡 partial | **WS is an echo server**; REST OK |
| `auth.rs` | 181 | 3 | 3 | 🟡 partial | register/login/me only; no logout/password reset/email |
| `auth_middleware.rs` | 115 | 0 | 0 | ✅ | JWT verify; **39 handlers lack auth extractor** |
| `post_move.rs`, `reaction.rs`, `poll.rs`, `tag.rs`, `hashtag.rs`, `favorite.rs`, `scheduled_post.rs`, `modlog.rs`, `notification.rs`, `user_settings.rs`, `community_settings.rs`, `video.rs` | 145–372 | 1–5 | 2–13 | ✅ implemented (smaller scope) | each covers its pyfedi counterpart's *core* ops |
| `config.rs`, `error.rs`, `db/*`, `lib.rs` | — | — | — | ✅ infra | |

**Auth coverage**: 89 of 128 handlers take `AuthUser`/`OptionalAuthUser`; 39 don't (public reads, but also `create_post`, `edit_post`, `delete_post`, `lock_post`, `feature_post`, `pin_post`, `hide_post`, `toggle_bookmark`, `create_comment`, `edit_comment`, `delete_comment`, `mark_answer`, `report_comment`, `join`-family, `schedule`, `move_post`, `upload_avatar`…). No role-based checks in instance/modlog handlers.

---

## 5. Schema Parity (81-table migration vs pyfedi)

Core tables match pyfedi column-for-column: `user` (95/95), `post` (56/56), `post_reply` (43/43), `community` (68/68), `instance` (23/23), `feed` (38/38), `report` (16/16), `notification` (10/10), `poll` (5/5), `community_ban`, `post_bookmark`, `emoji`.

**"Column-for-column" counts names, not types, and `notification` is where that mattered.** `notification.subtype` was INTEGER in the port and is `db.String(50)` in pyfedi (`app/models.py:3661`) — a vocabulary (`comment_mention`, `post_mention`, `chat_message`, `new_follower`, …) that upstream *filters on* (`app/api/alpha/utils/user.py:146-207`) and declares required as `notif_subtype` on its API schema (`app/api/alpha/schema.py:1166`). Migration `012_notification_subtype_text.sql` converts it and maps the four pairs the port has ever written; it also repairs rows where a Follow had been stamped `notif_type 7` (NOTIF_MESSAGE) instead of `13` (NOTIF_FOLLOW). Corrected 2026-10-15 (`41b87c4`).

**Missing tables (pyfedi has, port doesn't)**: `allowed_instances`, `banned_instances`, `community_favorite` (port uses `community_favourite`), `defederation_subscription`, `event_user`, `feed_member`, `filter_keyword`, `post_language`, `rating`, `user_file` (10 tables)

**Schema drift (columns wrong/missing)**:
- `community_flair`: port `name/icon/colour` vs pyfedi `flair/text_color/background_color/blur_images` — **incompatible**
- `event`: 14 columns missing (anonymous_participation, buy_tickets_link, end, event_fee_*, external_participation_url, full, join_mode, …)
- `chat_message`: 7 missing (body_html, deleted, edited_at, encrypted, recipient_id, reported, sender_id)
- `mod_log`: 5 missing (link, link_text, public, reply_id, type)
- `scheduled_post`: 7 missing (domain_id, from_bot, indexable, licence_id, microblog, nsfl, sticky)
- `user_follower`: 5 missing (id, is_accepted, is_inward, local_user_id, remote_user_id)
- `filter`: 7 missing (expire_after, filter_home/posts/replies, hide_type, keywords, title)
- `emoji`: 4 missing (aliases, instance_id, token, url)
- `domain`: 6 missing (banned, notify_admins, notify_mods, post_count, post_warning, warning_type)
- `topic`: 5 missing (countries, machine_name, num_communities, parent_id, show_posts_in_children)

**Present-but-unused tables** (in schema, zero backend refs — the current list and count are maintained by `90-Meta/scripts/piefed_gate_audit.py` in `docs/UNUSED_TABLES.md`; `send_queue` has since been wired): activity_batch, activity_log, archived_post_reply, blocked_image, bot_challenge, cms_page, community_favourite, community_flair*, community_invitation, community_join_request, community_language, community_theme_allowed, community_wiki_page(+revision), cron_job_log, domain_block, feed_item, feed_join_request, filter, instance_ban, instance_chooser, interest, ip_ban, language, licence, passkey, post_boost, post_file, post_flair, read_posts, reminder, revoked_token, role_permission, user_extra_field, user_flair, user_follow_request, user_note

---

## 6. Prioritized Implementation Order (max parity per effort)

**Tier 0 — Federation core (the product doesn't federate without it)**
1. **ActivityPub outbox + object rendering** (posts/comments/collections) — pyfedi `activitypub/routes.py` actor/outbox/context/replies logic; port already has actor/webfinger/nodeinfo skeleton.
2. **Inbox processing + send queue** (create/update/delete activities, Follow/Accept, signature verification via `activitypub/signature.py`) — send_queue table already exists.
3. **AP actors for feeds/communities** (`/f/<actor>` actor + outbox) and host-meta.

**Tier 1 — Horizontal features with existing schema (tables already there, just wire them)**
4. **Auth hardening**: auth extractor on the 39 unprotected handlers; add logout/revocation (revoked_token table), email verification, password reset, onboarding.
5. **Feeds (RSS ingestion)**: `feed.rs` — pyfedi `feed/` routes; feed/feed_item/feed_join_request tables exist.
6. **Topics**: `topic.rs` — topic table exists; 6 routes; fixes community topic_id FK usage.
7. **Domains**: `domain.rs` — domain/domain_block tables exist; 9 routes.
8. **Notifications pipeline**: goto/delete + per-type state + email notifications (notification_subscription table exists). **Done 2026-10-15 (`41b87c4`):** mentions — the writer for `notif_type = 6` and the `notification.subtype` text conversion (migration 012). The list endpoint's upstream shape (`notif_id`/`notif_subtype`/`notif_body`/`status` + `counts`) and the subtype-driven unread buckets are still open.
9. **Bookmarks/favorites pages**: wire favorite.rs + post_bookmark into list endpoints.
10. **Chat**: replace echo WS with conversation-scoped broadcast + persistence (chat_message table exists); add delete/report/leave.

**Tier 2 — API surface parity (Lemmy-compat matters for app ecosystem)**
11. **`/api/v3` Lemmy-compatible endpoints** (site, federated_instances, modlog, community/post/comment/user actions) — pyfedi `activitypub` + `api/alpha` shapes.
12. **`/api/alpha` documented API** (131 routes) — largest single surface; high value for third-party clients.

**Tier 3 — Admin & moderation depth**
13. Admin: topics, CMS pages, emoji, blocked images, federation tools (preload/remote-scan/ban-lists), activities replay, masquerade, user edit/resend-email.
14. Moderation workflows: report escalate/ignore/resolve per module, community mod queues, modlog search.
15. Community wiki (schema exists) + flairs (fix schema drift first).

**Tier 4 — Long tail**
16. Post depth: embeds/oembed, source view, reminders, ical, share-to-Mastodon, AI-check, lazy replies, sticky, teaser translate.
17. Events completion (schema drift fix + attendance), user files manager (user_file table), filters (filter table), passkeys, OAuth (Google/Mastodon/Discord), LDAP, NNTP bridge, plugins, inoculation, markdown extras (needs a Markdown engine w/ pygments-style highlighting), i18n/translation (LibreTranslate client), email/outbound pipeline (SMTP), rate limiting, Redis caching, background jobs (Celery equivalents).

**Tier 5 — Frontend**
18. Real Leptos CSR UI (or integrate Photon SvelteKit) covering the API surface; themes; i18n UI.

---

## 6.1 Route/column-level verification against each upstream release tag (2026-10-15)

§3 lists routes and §5 lists columns, but neither is attributed to the release that
added it, so "is this tag's surface complete?" had no mechanical answer. It does now:
`python3 ~/secondbrain/90-Meta/scripts/piefed_gate_audit.py` (re-runnable; writes
`gate-audit.json` beside it). Every route and column added by each upstream tag from
`v1.0.0` to `v1.7.8` is diffed against what this port serves and has.

Result: **27 API routes and 38 columns short across the nine gates.** 25 of the 27
routes are in the v1.0.0 baseline and form one coherent cluster — account management
and 2FA (`change_password`, `delete_account`, `export_settings`/`import_settings`,
`list_logins`, `totp/generate`, `totp/update`, `verify_email`, …) plus community
moderation (`ban_user`, `hide`, `remove`, `transfer`) and admin
(`purge/comment`). The other two are `/upload/community_image` (v1.2.0) and
`/community/rate` (v1.4.0) — and community rates is missing in all three parts it
needs, the route plus `community.total_ratings` and `community.average_rating`.

Three measurement traps, recorded because each one produced a false answer first:

- Upstream's API is ONE Flask-Smorest blueprint tree (`app/api/alpha/`), so grep the
  whole tag tree, and match paths by **suffix** — this port registers some routes
  blueprint-relative (`/upload/community_image`), so a literal `/api` + path match
  reports existing features as missing.
- Alembic here uses **batch mode**: `with op.batch_alter_table('t') as batch_op:` then
  `batch_op.add_column(sa.Column(...))`. The table name is context, not an argument.
- This port's own schema must be read from the **live database**, not parsed from the
  migrations: parsing counted 303 of the 836 column names and reported columns the
  port has as missing. `live-schema.txt` is the `information_schema` dump.

## 7. Behaviour-level verification: the four upstream tests, imported (2026-10-15)

§3–§6 measure *surface* — routes, columns, tables. Behaviour needs the upstream tests,
so four of them are now a target in this repo,
`tests/integration/g10_upstream_spec_tests.rs`: `test_api_post_list.py`,
`test_post_vote.py`, `test_content_filter.py`, `test_gallery_thumbnail.py`.
**12 pass, 6 ignored, 0 failing** — each ignored case names its reason, so
`cargo test --test g10_upstream_spec_tests -- --ignored` is the behaviour gap list.

**It found a real defect on the first run, which is the argument for importing them.**
`test_api_post_list.py` asserts a *voted* post sorts above a *newer* unvoted one in
`hot`; this port could not do that. Its `hot` listing ordered by `post.ranking_scaled`
— a column **nothing in this port has ever written**, so every post tied at its
`DEFAULT 0.0` and `posted_at DESC` decided everything: "hot" was "new" under another
name. The column the vote path did write, `post.ranking`, used a formula upstream does
not have (`score + (up - down) * 0.1`, i.e. `1.1 * score`, since `score` already *is*
`up - down`) and was read by nothing.

Fixed to upstream's own rule, one definition for both of upstream's writers
(`models.py:2153` insert, `models.py:2776` vote recalc) and one reader
(`models.py:1822` the `hot` order):

```
ranking = sign(score) * log10(max(|score|, 1)) + (epoch_seconds(posted_at) - 1685766018) / 45000
```

`1685766018` is Reddit's epoch offset; `/45000` makes one day worth ~1.92 order. The
vote recalc is `post_ranking(spicy_score() + reply_count, posted_at)`, and at the
shipped `SPICY_*` defaults (all 1.0) `spicy_score() == score` exactly — upstream's
`tests/test_post_vote.py` states that in words — so this is upstream's behaviour here,
not an approximation. The spicy amplification itself is a **named gap**.

**Named gap, deliberately left unwritten:** `post.ranking_scaled`
(`ranking + community.scale_by()`, ordered on for the `scaled` sort at
`models.py:1827`) needs a subscription-influence measure this port has no equivalent
of. It is not approximated; the column stays at its default and the sort is not offered.

Two findings about the upstream tests themselves, recorded so they are not
re-derived: `test_content_filter_square_bracket_filter` **does not test what its name
says** (it asserts against `self.content_filters`, not the local dict it builds), and
**"reversal" is a real API operation** — `app/api/alpha/utils/post.py:1503` maps
`score == 0` to it — while this port's `validate_vote_value` accepts only ±1, so the
two reversal tests are ignored against a request the port cannot express. That is a
narrower port, not drift.

Verified by mutation (4/4 killed, 0 survived): `hot` back to the unwritten column,
insert-time ranking dropped, the formula back to `1.1 * score`, and the vote path's
refresh dropped — each killed by a named test.


---

## v1.9.0 (2026-11-15) — shared blocklists, TOTP, auto-ban, voting pattern, admin reset

Upstream `v1.9.0` = `daaaff92`; delta from `v1.8.12` is 145 commits, 64 files,
+3594/-491, two Alembic migrations (`17f1fd2970a4_blocklists.py`, `747528f748ff_totp.py`).
Full port record, deviations and mutation evidence: `docs/plan/2026-11-15-v190-parity.md`.

| Upstream feature | Status | Port home | Proof |
|---|---|---|---|
| Shared blocklists (4 tables + `user_block.blocked_via_blocklist`) | ported | `backend/src/blocklist.rs`, `migrations/020_v190_blocklists_totp.sql` | `v190_tests` ×5 |
| Blocklist federation: `type: Blocklist` at `/b/{name}`, `following` = items, `Follow`/`Undo`, `Announce(Add\|Remove)`, `Delete`, `%name@host` WebFinger | ported | `blocklist.rs` + arms in `activitypub::{inbox,handle_follow,handle_undo,handle_delete}` | `v190_tests` actor/webfinger + `ap_moderation_tests` 42/42 |
| Blocklist REST (`/api/alpha/blocklist*`) and SPA routes (`/api/blocklists*`) | ported | `blocklist.rs` | `v190_tests` ×5 |
| TOTP 2FA + trusted devices | ported | `backend/src/totp.rs` | RFC 6238 vectors + `v190_tests` ×2 |
| Auto-ban on a followed instance's ban, keyword-matched | ported | `backend/src/auto_ban.rs` + `handle_block` arm | `v190_tests` ×2, 3 unit tests |
| Voting-pattern graph on user profiles | ported (data; the SPA draws it) | `profile::get_profile` → `voting_pattern` | `v190_tests` ×1 |
| Admin resets any local user's password | ported | `admin::reset_user_password` | `v190_tests` ×1 |
| `matrix_user_id` editable via API | already present pre-1.9.0 | `profile.rs` | — |
| Scheduled post endpoints | already present pre-1.9.0, incl. `community_id` | `backend/src/scheduled_post.rs` | — |
| Fediverse statistics page | present pre-1.9.0 as `/api/statistics` (no caching layer) | `instance.rs` | — |
| Inline comment editor | SPA concern, no backend delta | — | — |
| `/admin/votes` inauthentic-behaviour reports | present as `/api/votes` (migration 018, `user_ban_vote`) | `vote_routes` | — |

Named gaps in this milestone: the TOTP QR *image* (the URI is served; encoding a PNG is a
dependency decision), and `statistics` caching (`6380a700`), which the port does not need
because the series is computed on request over a small local corpus.

**Reviewer surface is not upstream parity.** The auto-ban row above already implements the
2026-11-17 PieFed article: follow instances, accept reasons by keyword, reversible by `Undo`. Do not
rebuild it. A TL>=N "who deserves a ban" ranking is refused estate-wide (ADR 0072); any reviewer
surface is a read-only case queue with reason codes, distinct-signal counts and sample sizes, feeding
the existing ledger/cases substrate. If this port grows that surface, it is a fork-layer feature
declared in the estate roadmap, not a parity change.


---

## v1.9.8 (2026-12-18) — ported against upstream `daaaff92..15a20f87`

Upstream baseline `daaaff92` (v1.9.0) → target `origin/main` `15a20f87` (2026-12-17;
the `v1.9.8` tag `c8559de5` differs only in version strings). Delta measured:
191 commits (162 non-merge), 128 files, +17,805/−11,343, 7 Alembic revisions.
Spec `docs/spec/2026-12-18-v198-parity.md`, plan `docs/plan/2026-12-18-v198-parity.md`.

**Every row below is ported and proven. There are no unimplemented v1.9.8 rows.**
Server-rendered Jinja shells stay out of scope by spec §Non-goals; their data
surfaces are served as SPA JSON, and the web auth/anoobis routes are mounted at
their upstream paths.

| Upstream v1.9.8 feature | Status | Port home | Proof |
|---|---|---|---|
| 7 upstream migrations + port schema repairs (`filter` columns, flair block FKs, integer `downvote_accept_mode`, AP field widths) | ported | `migrations/021_v198_parity.sql`, `022_v198_vote_emoji.sql` | `schema_code_agreement_tests` 4/0; `v18x_schema_tests` 3/0 |
| Non-toggling post/comment upvote/downvote with `emoji`, advisory-lock serialisation, blocked-downvote no-op | ported | `alpha_post_pm.rs`, `alpha_user_reply.rs`, `voting.rs` | `v198_tests` votes; `ap_vote_tests` 7/0 |
| Keyword filter CRUD, ownership, absent-vs-null `expire_after` | ported | `alpha_user_reply.rs` | `v198_tests::keyword_filters_crud_and_ownership`; `t2_viewer_filter_surfaces_tests` 11/0 |
| `/user/block/list_all` five groups + shared `next_page` | ported | `alpha_user_reply.rs` | `v198_tests::block_list_all_groups_and_flair_block` |
| `/community/flair/block` + blocked flair marking | ported | `alpha_site_comm.rs` | `v198_tests::block_list_all_groups_and_flair_block` |
| Community `ai_generated`, integer `downvote_accept_mode` | ported | `alpha_site_comm.rs`, `community.rs`, `community_settings.rs` | `v198_tests::community_and_site_expose_v198_fields`; `t2_alpha_site_comm_tests` 14/0 |
| `/site` + instance chooser new fields (`captcha_enabled`, `require_email_verification`, `new_account_posts_need_approval`, `allow_local_image_posts`, `application_question`, `all_languages`, `software`) | ported | `alpha_site_comm.rs` | `v198_tests::community_and_site_expose_v198_fields` |
| Ban `expires_at`/`purge_content`/`ban_ip_address`, self checks, `banned_until`, `ban_user`/`unban_user` modlog `remove_data`, moderator guard, alpha modlog `banned`/`banned_from_community` arrays | ported | `alpha_user_reply.rs`, `alpha_site_comm.rs`, `modlog.rs`, `error.rs` | `v198_tests::site_ban_expiry_moderator_guard_and_modlog_remove_data` |
| Alpha `Api` error envelope `{code,message,status}` | ported | `error.rs` | `v198_tests::alpha_auth_errors_use_upstream_api_auth_envelope` |
| Registration validation/application flow (`password_verify`, closed/application mode, honeypot key, password rules, username regex/admin, email/user/community/feed/blocklist uniqueness, application row, deferred JWT, verify_email_sent) | ported | `alpha_user_reply.rs`, `captcha.rs`, `email.rs` | `v198_tests::alpha_registration_validation_and_outcomes`; `v198_captcha_generation_and_consumption`; `v198_email_verification_token_link_verifies_once_and_rotates` |
| Auth extractor state errors (`incorrect_login`, `deleted`, `site_ban`, `email_not_verified`, `registration_application_is_pending`) as 401 Api envelope | ported | `auth_middleware.rs` | `v198_tests::alpha_auth_errors_use_upstream_api_auth_envelope`; `t2_alpha_user_reply_tests` 12/0 |
| Markdown allowlist: `input` checkbox-only, empty non-fragment anchor expansion, fragment anchors without rel/target, invisible/ellipsis span unwrap | ported | `markdown.rs` | `markdown::tests` 35/0 |
| `instance_ban.auto_ban` marker set on auto-ban, Undo only reverses `auto_ban=TRUE`, manual site-ban upsert does not overwrite auto marker | ported | `auto_ban.rs`, `activitypub.rs` | `v190_tests` 10/0 |
| Deleted local post/comment AP documents return 200 `Tombstone` with canonical id/context | ported | `activitypub.rs` | `v198_tests::deleted_posts_and_comments_are_served_as_tombstones` |
| PM conversation `person_id` optional: no params → empty 200, `person_id` alone → shared conversations, sender/recipient message filter | ported | `private_message.rs` | `v198_tests::private_message_conversation_person_id_is_optional` |
| Notifications `status` Read/Unread/New/All SQL filtering, supported notif_type/subtype, next_page | ported | `alpha_user_reply.rs` | `v198_tests::v198_notifications_status_filters_and_supported_subtypes`; `v198_notifications_return_nested_views_and_accept_upstream_state_keys` |
| **LD JSON-LD signature verification** (proof verification, expiry, created-in bounds, local contexts, no redirects, sub-claim) | ported | `ld_signature.rs`, `activitypub.rs`, `ap_contexts/*` | `ld_signature::` 9/0; `v198_tests::v198_ld_signature_fallback_accepts_only_verified_graph` |
| **Announce security** (announcer must own announced community/feed/blocklist; no local announcer; no announced ban/join; wrap inner activity and dispatch) | ported | `activitypub.rs`, `blocklist.rs` | `v198_tests::v198_announce_security_rejects_person_and_local_forgeries`; `v198_community_announce_create_in_own_community_dispatches`; `v198_announce_ordered_collection_list_and_url_boost_wrapping` |
| CPython `activity_is_type` polymorphic type arrays | ported | `utils.rs`, `activitypub.rs` | `utils::tests`; `v198_tests` Announce/LD dispatch |
| Markdown blockquote/list/newline/list-indent/hr/blockquote_text delta beyond allowlist | ported | `markdown.rs` | `markdown::tests` 35/0 incl. `v198_markdown_blockquote_list_and_bold_delta` |
| New nested notification representations (`_process_notification_item` user/post/community/reply/feed views) | ported | `alpha_user_reply.rs`, `alpha_post_pm.rs`, `alpha_site_comm.rs` | `v198_tests::v198_notifications_return_nested_views_and_accept_upstream_state_keys` |
| Email delivery/SMTP for verification; captcha generator/store | ported | `email.rs`, `captcha.rs`, `migrations/023_v198_captcha.sql` | `v198_tests::v198_captcha_generation_and_consumption`; `v198_email_verification_token_link_verifies_once_and_rotates` |
| OIDC connect/disconnect, Discord error strings, web-login route behaviour, profile `alternate_url`, Persian locale, OIDC `oidc_name` | ported | `oauth.rs`, `profile.rs`, `alpha_user_reply.rs`, `migrations/028_v198_oidc_id.sql` | `v198_oauth_connect_disconnect_oidc_flow_and_discord_errors`; `v198_web_login_routes_alternate_url_and_persian_choice`; `v198_alpha_login_failure_messages_match_upstream_and_tokens_are_401`; `t2_alpha_user_reply_tests` 12/0 |
| Tag pages `/tags` ordering and `/tags/cloud` (50/100 limits, 30-day window) | ported | `tag.rs`, `post.rs`, `migrations/024_v198_tag_columns.sql` | `v198_tests::v198_tag_cloud_limits_window_ordering_and_relationships`; `post_tag_tests` 6/0 |
| Content-retention/banned transparency pages, ETag `site_last_active`, `Cache-Control` for anoobis and RSS, `mark_site_active` | ported | `transparency.rs`, `site_activity.rs`, `rss.rs`, `anoobis.rs`, `migrations/027_v198_content_retention_integer.sql` | `v198_tests::v198_content_retention_page_gated_and_lists_communities`; `v198_site_last_active_drives_rss_etags_and_cache_timeout`; `v198_anoobis_page_cache_header_and_next_validation` |
| Background jobs: prune image cache command, JSON-LD context refresh, send-queue batching, same-actor inbox serialisation, no-redirect fetch, instance-health per-instance isolation/admin role sync | ported | `ops.rs`, `inbox_lock.rs`, `ld_signature.rs`, `send_queue.rs`, `instance_health.rs`, `lemmy_compat.rs`, `main.rs`, migrations `025`/`026` | `v198_tests::v198_purge_remote_image_cache_dry_run_then_clears_and_prunes`; `instance_health_tests` 16/0 (isolation, admin sync, no-redirect); `inbox_lock::` tests |
| `/community/list` `q` also matches `Community.name`, plus `type_`/`show_nsfw`/`nsfl`/`genai` filters | ported | `alpha_site_comm.rs` | `v198_tests::v198_community_list_q_matches_name_and_applies_type_and_show_filters` |
| `app/utils.py` helper deltas (`is_image_url`/`is_video_url` None-safe, `get_notable_accounts`, `blockquote_text`, `emoji_filter_conditions`, `allowed_tags` module constant) | ported | `utils.rs`, `markdown.rs`, `lemmy_compat.rs` | `utils::` 5/0; `markdown::` 35/0; `lemmy_compat` tests; `v198_lemmy_site_reads_settings_emoji_filter_column` |

Verification run 2026-12-18 on this commit: combined lane
`v198_tests instance_health_tests schema_code_agreement_tests post_tag_tests
t2_viewer_filter_surfaces_tests t2_alpha_site_comm_tests t2_alpha_user_reply_tests
ap_vote_tests t0_quote_request_tests v18x_schema_tests v190_tests post_read_tests`
→ **lane exit 0**; counts in table above (`v198_tests` 29/0, `instance_health_tests`
16/0, `schema_code_agreement_tests` 4/0, `post_tag_tests` 6/0,
`t2_viewer_filter_surfaces_tests` 11/0, `t2_alpha_site_comm_tests` 14/0,
`t2_alpha_user_reply_tests` 12/0, `ap_vote_tests` 7/0, `t0_quote_request_tests` 6/0,
`v18x_schema_tests` 3/0, `v190_tests` 10/0, `post_read_tests` 2/0);
`cargo test --lib` → **261 passed / 0 failed**.
