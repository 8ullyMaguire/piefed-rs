# Decisions — piefed-rs

## Uniform refusal index (derived 2026-11-26)

Only refusals with a literal source line are transcribed; no new policy is invented here.

| Source | Line | Recorded refusal (verbatim) |
|---|---:|---|
| [`docs/API_REFERENCE.md`](../docs/API_REFERENCE.md) | 859 | - **Response:** `200` — `[]` (always empty, not implemented) |
| [`docs/API_REFERENCE.md`](../docs/API_REFERENCE.md) | 1217 | - [ ] No inbox processing (federation not implemented) |
| [`docs/CONTEXT.md`](../docs/CONTEXT.md) | 111 | **Critical**: All IDs are TEXT type (not UUID) to match Rust String. Schema uses `gen_random_uuid()::text` for default IDs. Single migration `000_clean_schema.sql`; **do NOT edit after first apply** (checksum mismatch → reset dev DB via `DROP SCHEMA public CASCADE; CREATE SCHEMA public;` as piefed role). |
| [`docs/CONTEXT.md`](../docs/CONTEXT.md) | 267 | \| Flask-Mail \| (not implemented) \| |
| [`docs/CONTEXT.md`](../docs/CONTEXT.md) | 268 | \| Flask-Babel \| (not implemented) \| |
| [`docs/CONTEXT.md`](../docs/CONTEXT.md) | 269 | \| Flask-Limiter \| (not implemented) \| |
| [`docs/CONTEXT.md`](../docs/CONTEXT.md) | 270 | \| Flask-Caching \| (not implemented) \| |
| [`docs/CONTEXT.md`](../docs/CONTEXT.md) | 271 | \| Celery \| tokio::spawn (not implemented) \| |
| [`docs/CONTEXT.md`](../docs/CONTEXT.md) | 272 | \| Redis \| (not implemented) \| |
| [`README.md`](../README.md) | 34 | endpoints. Do not use the route count as a progress metric. |
| [`README.md`](../README.md) | 66 | Migrations run on startup. **`PORT` defaults to 8006**, which is held by an |

Existing decision/ADR documents are retained unchanged and listed above as sources.


## v1.9.8 single-process stand-ins (2026-12-18)

- Inbox same-actor serialisation uses an in-process per-actor async mutex
  (`backend/src/inbox_lock.rs`) instead of Redis; site activity uses an atomic
  millisecond timestamp and the `instance.site_last_active` column
  (`backend/src/site_activity.rs`). Rejected: introducing a Redis client solely
  for v1.9.8, which would add an operational dependency the port does not have.
- Transparency pages are served as SPA JSON (`/api/communities/retention`,
  `/api/communities/banned`, `/api/users/banned`) behind `SHOW_TRANSPARENCY`;
  upstream's Jinja templates are out of scope per the spec.
- Announce URL-object boosts accept remote URLs and log local targets as
  ignored, matching upstream's ownership-neutral duplicate rule when no inner
  actor is vouched for.
