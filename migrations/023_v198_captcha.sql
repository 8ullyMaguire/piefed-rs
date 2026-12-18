-- v1.9.8 captcha store. Upstream keeps `captcha_<uuid>` in Redis for 30
-- minutes (app/utils.py create_captcha/decode_captcha). This port has no Redis
-- client, so the transient challenge lives in Postgres with the same TTL and
-- one-shot delete semantics.
CREATE TABLE IF NOT EXISTS captcha_challenge (
    uuid        TEXT PRIMARY KEY,
    code        TEXT NOT NULL,
    expires_at  TIMESTAMPTZ NOT NULL
);
