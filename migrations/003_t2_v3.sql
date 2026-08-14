-- Tier 2 (v3): Lemmy /api/v3 + Mastodon /api/v1 + ban-check compat endpoints.
--
-- Mirrors pyfedi's `BannedInstances` / `AllowedInstances` models and the
-- `/api/is_ip_banned` / `/api/is_email_banned` handlers (app/activitypub/routes.py):
-- the port schema (000_clean_schema.sql) has `instance_ban` / `domain_block` /
-- `ip_ban` tables but no admin-managed instance allow/ban lists, so those are
-- added here. `ip_ban` already exists in the port schema, so the v3 migration
-- only adds the two instance-list tables; /api/is_email_banned reuses the
-- existing `user.banned` semantics from pyfedi (see 000_clean_schema.sql line
-- 364) — no email table is needed.

-- 1. allowed_instances — Allowlisted instances (pyfedi AllowedInstances)
CREATE TABLE IF NOT EXISTS allowed_instances (
    id                      BIGSERIAL PRIMARY KEY,
    domain                  TEXT UNIQUE NOT NULL,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

-- 2. banned_instances — Admin-banned instances (pyfedi BannedInstances)
CREATE TABLE IF NOT EXISTS banned_instances (
    id                      BIGSERIAL PRIMARY KEY,
    domain                  TEXT UNIQUE NOT NULL,
    reason                  TEXT,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_banned_instances_domain ON banned_instances (domain);
CREATE INDEX IF NOT EXISTS idx_allowed_instances_domain ON allowed_instances (domain);
