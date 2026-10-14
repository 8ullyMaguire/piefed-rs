-- 009 — RSS feed ingestion.
--
-- pyfedi's `Post` model carries `flair_id` (`app/models.py`), and a community's
-- RSS feed names the flair its posts should receive (`rss_feed.flair_id`, which
-- this schema already has with its own foreign key). Without the column on
-- `post`, a feed configured with a flair silently drops it: the write path
-- looks like it works and the tag never appears — the same shape as
-- `body_html` (read by four handlers, computed by none) and `hide_bot`/`bio`
-- (written, non-existent).
--
-- Nullable on purpose: only feed posts and flair-selecting clients set it, and
-- pyfedi's column is nullable too.

ALTER TABLE post
    ADD COLUMN IF NOT EXISTS flair_id bigint REFERENCES community_flair(id);

COMMENT ON COLUMN post.flair_id IS
    'Community flair for this post (pyfedi Post.flair_id). Set from rss_feed.flair_id by RSS ingestion; null for unflaired posts.';
