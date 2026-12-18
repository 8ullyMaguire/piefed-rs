-- v1.9.8 parity: settings.emoji_filter read by emoji_filter_conditions.
--
-- Upstream keeps settings in a key/value table and admin_emoji_filter writes
-- the `emoji_filter` row (app/admin/routes.py:2567). The port stores settings
-- as one row with typed columns; without this column GET /api/v3/site failed
-- with 42703 "column emoji_filter does not exist" on a migrated deployment.
ALTER TABLE settings ADD COLUMN IF NOT EXISTS emoji_filter TEXT NOT NULL DEFAULT '';
