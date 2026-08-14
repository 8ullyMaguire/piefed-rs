-- Tier 1 (feeds / topics / domains) parity columns.
--
-- The port's `000_clean_schema.sql` must not be edited after first apply
-- (sqlx migration checksum), so parity columns that upstream pyfedi has but
-- the port schema lacks are added here as a new migration.
--
-- 1. topic — hierarchical tree support (pyfedi Topic model):
--      machine_name          slug used in /topic/<path> URLs
--      parent_id             self-referencing FK for the topic tree
--      show_posts_in_children include child topics' community posts
-- 2. domain — site-wide ban + mod/admin notify flags (pyfedi Domain model):
--      banned                site-wide ban (admin action)
--      notify_mods           alert community moderators on new posts
--      notify_admins         alert instance admins on new posts
--      post_warning          warning text shown on the domain page
--      warning_type          0=warning, 1=helpful context, 2=recommendation

ALTER TABLE topic
    ADD COLUMN IF NOT EXISTS machine_name         TEXT,
    ADD COLUMN IF NOT EXISTS parent_id            BIGINT REFERENCES topic(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS show_posts_in_children BOOLEAN DEFAULT FALSE;

ALTER TABLE domain
    ADD COLUMN IF NOT EXISTS banned               BOOLEAN DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS notify_mods          BOOLEAN DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS notify_admins        BOOLEAN DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS post_warning         TEXT,
    ADD COLUMN IF NOT EXISTS warning_type         INTEGER DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_topic_parent_id ON topic (parent_id) WHERE parent_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_topic_machine_name ON topic (machine_name);
CREATE INDEX IF NOT EXISTS idx_domain_banned ON domain (banned) WHERE banned = TRUE;
