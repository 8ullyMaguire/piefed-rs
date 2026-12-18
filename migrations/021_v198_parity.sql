-- pyfedi v1.9.1..v1.9.8 parity (origin/main 15a20f87, release v1.9.8).
--
-- Upstream migrations covered:
--   0d0f85536287  user.default_compaction
--   0eca14cdb042  post_reply(instance_id) partial index WHERE deleted = false
--   bd67763f355e  instance_ban.auto_ban
--   bda36c0167c8  mod_log.remove_data
--   d1dce63596e0  ap_create_id / ap_announce_id length 100 -> 255 (TEXT here)
--   e6ea4ce3de03  user.oidc_id (unique index)
--   ffc32c599e6c  composite vote indexes (post_id,user_id) / (post_reply_id,user_id)
--
-- Port-specific schema catches (the base schema in this port had drifted from
-- upstream on these objects, and the new v1.9.8 API reads/writes them):
--   settings.allow_local_image_posts / ban_posts
--   filter table: upstream columns (title, filter_* , hide_type, expire_after,
--     keywords) instead of the legacy (name, phrase, community_id, user_id_filtered)
--   community_flair_block: upstream community_id + community_flair_id
--   community.downvote_accept_mode: INTEGER constants -1/0/2/4/6 instead of TEXT

-- ── user ────────────────────────────────────────────────────────────────────
ALTER TABLE "user" ADD COLUMN IF NOT EXISTS default_compaction VARCHAR(30);
ALTER TABLE "user" ADD COLUMN IF NOT EXISTS oidc_id VARCHAR(255);
CREATE UNIQUE INDEX IF NOT EXISTS ix_user_oidc_id ON "user" (oidc_id);

-- ── mod_log ────────────────────────────────────────────────────────────────
ALTER TABLE mod_log ADD COLUMN IF NOT EXISTS remove_data BOOLEAN;

-- ── instance_ban ───────────────────────────────────────────────────────────
ALTER TABLE instance_ban ADD COLUMN IF NOT EXISTS auto_ban BOOLEAN DEFAULT FALSE;

-- ── indexes ────────────────────────────────────────────────────────────────
CREATE INDEX IF NOT EXISTS ix_post_reply_instance_id_not_deleted
    ON post_reply (instance_id) WHERE deleted = false;
CREATE INDEX IF NOT EXISTS ix_post_vote_post_id_user_id
    ON post_vote (post_id, user_id);
CREATE INDEX IF NOT EXISTS ix_post_reply_vote_post_reply_id_user_id
    ON post_reply_vote (post_reply_id, user_id);

-- ── settings (upstream Site columns read by /api/alpha/site + chooser) ─────
ALTER TABLE settings ADD COLUMN IF NOT EXISTS allow_local_image_posts BOOLEAN NOT NULL DEFAULT TRUE;
ALTER TABLE settings ADD COLUMN IF NOT EXISTS ban_posts BOOLEAN NOT NULL DEFAULT FALSE;

-- ── filter: the legacy table has never had a writer; replace its shape ─────
ALTER TABLE filter DROP COLUMN IF EXISTS name;
ALTER TABLE filter DROP COLUMN IF EXISTS phrase;
ALTER TABLE filter DROP COLUMN IF EXISTS community_id;
ALTER TABLE filter DROP COLUMN IF EXISTS user_id_filtered;
ALTER TABLE filter DROP COLUMN IF EXISTS created_at;
ALTER TABLE filter ADD COLUMN IF NOT EXISTS title VARCHAR(50);
ALTER TABLE filter ADD COLUMN IF NOT EXISTS filter_home BOOLEAN DEFAULT TRUE;
ALTER TABLE filter ADD COLUMN IF NOT EXISTS filter_posts BOOLEAN DEFAULT TRUE;
ALTER TABLE filter ADD COLUMN IF NOT EXISTS filter_replies BOOLEAN DEFAULT FALSE;
ALTER TABLE filter ADD COLUMN IF NOT EXISTS hide_type INTEGER DEFAULT 0;
ALTER TABLE filter ADD COLUMN IF NOT EXISTS expire_after DATE;
ALTER TABLE filter ADD COLUMN IF NOT EXISTS keywords VARCHAR(500);
CREATE INDEX IF NOT EXISTS ix_filter_user_id ON filter (user_id);

-- ── community_flair_block: upstream columns ────────────────────────────────
-- RENAME is not idempotent, and this migration runs once; a fresh database
-- always reaches this file with the 000 column name `flair_id`.
ALTER TABLE community_flair_block RENAME COLUMN flair_id TO community_flair_id;
ALTER TABLE community_flair_block ADD COLUMN IF NOT EXISTS community_id BIGINT
    REFERENCES community(id) ON DELETE CASCADE;
ALTER TABLE community_flair_block DROP COLUMN IF EXISTS created_at;
-- Backfill community_id from the flair's owning community for any rows that
-- were inserted by hand before this migration existed.
UPDATE community_flair_block cfb
   SET community_id = cf.community_id
  FROM community_flair cf
 WHERE cfb.community_flair_id = cf.id
   AND cfb.community_id IS NULL;
CREATE INDEX IF NOT EXISTS ix_community_flair_block_community_id
    ON community_flair_block (community_id);
CREATE INDEX IF NOT EXISTS ix_community_flair_block_flair_id
    ON community_flair_block (community_flair_id);
CREATE INDEX IF NOT EXISTS ix_community_flair_block_user_id
    ON community_flair_block (user_id);

-- ── downvote_accept_mode: TEXT names -> upstream integer constants ─────────
ALTER TABLE community ALTER COLUMN downvote_accept_mode DROP DEFAULT;
ALTER TABLE community ALTER COLUMN downvote_accept_mode TYPE INTEGER USING
    CASE lower(COALESCE(downvote_accept_mode, 'anyone'))
        WHEN 'anyone'   THEN 0
        WHEN 'all'      THEN 0
        WHEN 'no_one'   THEN -1
        WHEN 'none'     THEN -1
        WHEN 'members'  THEN 2
        WHEN 'instance' THEN 4
        WHEN 'trusted'  THEN 6
        ELSE 0
    END;
ALTER TABLE community ALTER COLUMN downvote_accept_mode SET DEFAULT 0;
