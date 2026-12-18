-- v1.9.8 tag metadata: upstream Tag has display_as, post_count and banned
-- (app/models.py:318-323). The port created only (id, name, ap_id, created_at)
-- and computed counts on the fly, so /tags ordering, tag cloud global scope
-- and banned-tag visibility had nowhere to read from.
ALTER TABLE tag ADD COLUMN IF NOT EXISTS display_as TEXT;
ALTER TABLE tag ADD COLUMN IF NOT EXISTS post_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tag ADD COLUMN IF NOT EXISTS banned BOOLEAN NOT NULL DEFAULT FALSE;

UPDATE tag SET display_as = name WHERE display_as IS NULL;

-- Backfill the denormalised count from live, non-deleted posts. Upstream's
-- posts cannot carry a tag without counting it (and delete paths decrement).
UPDATE tag t
SET post_count = COALESCE(sub.n, 0)
FROM (
    SELECT pt.tag_id, COUNT(*)::int AS n
    FROM post_tag pt
    JOIN post p ON p.id = pt.post_id
    WHERE p.deleted = FALSE
    GROUP BY pt.tag_id
) sub
WHERE t.id = sub.tag_id AND t.post_count = 0;

CREATE INDEX IF NOT EXISTS idx_tag_banned ON tag (banned);
CREATE INDEX IF NOT EXISTS idx_tag_post_count ON tag (post_count DESC);
