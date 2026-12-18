-- v1.9.8 parity: emoji table columns upstream Instance sync writes.
--
-- Upstream Emoji (app/models.py:4519) stores the colon-delimited token, URL,
-- aliases and owning instance_id. The port's table was created with
-- name/image_url/shortcut and no owner, so the instance-health sweep could not
-- refresh custom emoji. Add the upstream columns and backfill from the old
-- ones; the legacy columns stay so existing rows/readers keep working.
ALTER TABLE emoji ADD COLUMN IF NOT EXISTS token TEXT;
ALTER TABLE emoji ADD COLUMN IF NOT EXISTS url TEXT;
ALTER TABLE emoji ADD COLUMN IF NOT EXISTS aliases TEXT;
ALTER TABLE emoji ADD COLUMN IF NOT EXISTS instance_id BIGINT REFERENCES instance(id) ON DELETE CASCADE;

UPDATE emoji
SET token = ':' || COALESCE(shortcut, name) || ':'
WHERE token IS NULL;

UPDATE emoji
SET url = image_url
WHERE url IS NULL AND image_url IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_emoji_token ON emoji (token);
CREATE INDEX IF NOT EXISTS idx_emoji_instance_id ON emoji (instance_id);
