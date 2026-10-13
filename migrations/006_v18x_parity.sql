-- v1.8.x parity: columns and tables added upstream between v1.7.8 and v1.8.4
-- that the port lacks. Each block names the pyfedi migration it mirrors so the
-- next upgrade diff can be done mechanically.
--
-- Source: codeberg.org/rimu/pyfedi as fetched 2026-10-13 (tags v1.7.17..v1.8.4).
-- Verified against the live port schema: of the columns pyfedi added, the port
-- already had community.{posting_warning,private,rss_url},
-- instance.posting_warning, post.{sticky,instance_sticky} and
-- post_reply.{collapsible,replies_enabled,sticky}. The rest follow.
--
-- All ADD COLUMN statements are IF NOT EXISTS so the migration is safe on a DB
-- that already carries part of the v1.8.x delta.

-- ── pyfedi 230b284eaa7f_instance_liability ─────────────────────────────────
ALTER TABLE instance ADD COLUMN IF NOT EXISTS defederated BOOLEAN;
ALTER TABLE instance ADD COLUMN IF NOT EXISTS defederated_reason VARCHAR(150);
ALTER TABLE instance ADD COLUMN IF NOT EXISTS liability BOOLEAN;

-- ── pyfedi 77af2bc5bc3b_community_hashtag ──────────────────────────────────
ALTER TABLE community ADD COLUMN IF NOT EXISTS default_hashtag VARCHAR(75) DEFAULT '';
ALTER TABLE community_flair ADD COLUMN IF NOT EXISTS default_hashtag VARCHAR(75) DEFAULT '';

-- ── pyfedi e94c00548fff_comm_posting_warning ───────────────────────────────
ALTER TABLE community ADD COLUMN IF NOT EXISTS posting_warning_override VARCHAR(512) DEFAULT '';

-- ── pyfedi d4e8677025cd_reposters ──────────────────────────────────────────
ALTER TABLE post ADD COLUMN IF NOT EXISTS from_reposter BOOLEAN;
ALTER TABLE "user" ADD COLUMN IF NOT EXISTS reposter BOOLEAN DEFAULT false;
ALTER TABLE "user" ADD COLUMN IF NOT EXISTS reposter_override BOOLEAN DEFAULT false;
ALTER TABLE "user" ADD COLUMN IF NOT EXISTS ignore_reposters INTEGER DEFAULT 0;

-- ── pyfedi 46b2b16d498b_community_rss ──────────────────────────────────────
-- Community RSS ingestion: a feed attached to a community, and the items it
-- has already turned into posts (guid is the de-duplication key).
CREATE TABLE IF NOT EXISTS rss_feed (
    id              BIGSERIAL PRIMARY KEY,
    community_id    BIGINT REFERENCES community(id),
    title           VARCHAR(512),
    url             VARCHAR(1024),
    check_frequency INTEGER,
    flair_id        BIGINT REFERENCES community_flair(id),
    next_check      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    etag            VARCHAR(512),
    last_modified   VARCHAR(128),
    last_error      TIMESTAMPTZ,
    error_count     INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS ix_rss_feed_community_id ON rss_feed (community_id);
CREATE INDEX IF NOT EXISTS ix_rss_feed_next_check ON rss_feed (next_check);

CREATE TABLE IF NOT EXISTS rss_feed_item (
    id          BIGSERIAL PRIMARY KEY,
    feed_id     BIGINT NOT NULL REFERENCES rss_feed(id),
    guid        VARCHAR(2048) NOT NULL,
    post_id     BIGINT REFERENCES post(id),
    created_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE UNIQUE INDEX IF NOT EXISTS ix_rss_feed_item_feed_guid ON rss_feed_item (feed_id, guid);
