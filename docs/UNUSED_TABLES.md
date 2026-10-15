# Tables the schema declares and the backend does not use

`docs/PARITY_MATRIX.md` §5 listed **39** present-but-unused tables. That list had gone
stale: it was written against an 81-table schema and the port has since wired many of
them. Re-measured for this file against **86** tables: **24** have no reference anywhere
in `backend/src`, `tests/` or `frontend/src`.

Of those 24, **23 are pyfedi's own tables** — the schema for a feature this port has not
built yet — and exactly **one** was a port artifact. That distinction is the whole point
of this file, and it is why "delete the cheap half" was the wrong instinct: these tables
are the port's *roadmap*, and deleting them would make the schema agree with the
implementation by making it disagree with upstream — while `90-Meta/scripts/piefed_gate_audit.py`
compares the two schemas to find exactly this kind of gap.

Each row below names the upstream feature the table belongs to and the evidence for it.
A table leaves this list by getting a reader or a writer in `backend/src` — not by being
deleted, unless upstream does not have it either (that is what happened to
`community_favourite`, dropped in `migrations/013`).

`tests/integration/schema_code_agreement_tests.rs` enforces both directions: a schema
table is either referenced or listed here, and every table the code names in SQL exists.

| table | upstream feature (evidence) |
|---|---|
| `activity_batch` | ActivityPub delivery batching (`app/cli.py`) |
| `activity_log` | federation activity log (`app/activitypub/util.py`) |
| `archived_post_reply` | replies kept after a post's removal (`app/models.py`) |
| `blocked_image` | admin image blocking (`app/admin/routes.py`, `templates/admin/blocked_images.html`) |
| `bot_challenge` | anti-bot challenge on signup (`app/user/routes.py`) |
| `cms_page` | CMS pages (about/terms) (`app/main/routes.py`, `app/user/subscription.py`) |
| `community_flair_block` | flair-based blocking (`app/models.py` association) |
| `community_invitation` | invite-only communities (`app/models.py`) |
| `community_join_request` | approval-required communities (`app/shared/tasks/follows.py`) |
| `community_language` | community language tagging (`app/main/routes.py`, `app/models.py`) |
| `community_theme_allowed` | per-community theme allowlist (`app/community/util.py`) |
| `community_wiki_page` | community wiki (`app/models.py`) |
| `community_wiki_page_revision` | wiki edit history (`app/models.py`) |
| `filter` | user content filters — keywords, hide-type, expiry (`app/admin/util.py`, `app/errors/handlers.py`); its columns are still missing (`PARITY_MATRIX` §5) |
| `instance_chooser` | the admin's curated list of instances to offer new users (`app/admin/routes.py`, `app/shared/tasks/maintenance.py`); the alpha routes of that name here read nothing |
| `cron_job_log` | scheduled-job bookkeeping (`app/utils.py`) |
| `interest` | topic interest picker at signup (`app/templates/auth/choose_topics.html`) |
| `licence` | post content licences, tied to `scheduled_post.licence_id` (`app/post/_post_full.html`) |
| `passkey` | WebAuthn login (`app/auth/passkeys.py`) |
| `post_file` | image/video attachments on posts (`app/shared/post.py`) |
| `read_posts` | read/unread tracking; makes `user.hide_read_posts` real (`app/api/alpha/utils/post.py:365`) |
| `reminder` | post reminders (`app/post/routes.py`) |
| `role_permission` | permission mapping beside `role`/`user_role` (`app/admin/routes.py`) |
| `site` | the instance settings row upstream keeps in its own table; this port reads the same fields from `settings` instead, so the table exists and nothing touches it. Kept rather than dropped because moving to it is the parity direction, and that decision is not this file's to make |
| `user_extra_field` | per-user profile extras (`app/models.py`) |
| `user_follow_request` | follow requests for locked profiles (`app/shared/user.py`) |

**`read_posts` left this list first, in the same change that fixed the alpha API routes
below** — the setting `user.hide_read_posts` was being stored, exposed and served while
nothing ever wrote a read state for it to filter on.

## The other direction, which the §5 audit never looked at

Five handlers in `backend/src/alpha_post_pm.rs` named tables **this schema has never
had**, so every call to them failed against the real database:

| invented name | the real table |
|---|---|
| `post_hide` | `hidden_posts` |
| `post_read` | `read_posts` |
| `poll_option` | `poll_choice` |
| `poll_vote` | `poll_choice_vote` |
| `post_notification_subscription` | `notification_subscription` |

The port's own routes for the same operations used the real tables all along — the alpha
surface (the API the PieFed apps talk to) was the broken one. Fixed in the same commit,
with `poll_vote` now sharing `poll::cast_votes` instead of duplicating the rule.

## Divergences this file does NOT fix

- `hidden_posts` keeps upstream's column name now (`hidden_post_id`), but
  `notification_subscription` does not have upstream's columns at all: pyfedi's model is
  `(id, name, type, entity_id, user_id, created_at)` and this port's is
  `(id, user_id, community_id, post_id, topic_id, feed_id, notif_type)`. Repointing the
  alpha route at the port's shape is correct; the shape itself is a larger parity gap.
