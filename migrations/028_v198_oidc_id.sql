-- Upstream User.oidc_id (e42a871be / app/models.py:1097) — the OIDC 'sub'
-- claim, unique and indexed, up to 255 chars.
ALTER TABLE "user" ADD COLUMN IF NOT EXISTS oidc_id TEXT;
CREATE UNIQUE INDEX IF NOT EXISTS ix_user_oidc_id ON "user" (oidc_id);
