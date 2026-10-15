-- Two schema corrections, both measured against pyfedi rather than assumed.
--
-- 1. `community_favourite` is a port artifact: this schema's own spelling of pyfedi's
--    `community_favorite` (app/models.py), referenced by nothing in backend/, tests/ or
--    frontend/ — a grep of all three finds it only in this schema's own DDL. It is
--    neither a reader nor a writer, and upstream's code cannot be pointed at the name.
--
-- 2. `read_posts` and `hidden_posts` named their post column `post_id`; pyfedi names
--    them `read_post_id` / `hidden_post_id` (app/models.py:974-988) and its own SQL
--    fragments use those names, e.g. `rp.read_post_id = p.id`
--    (app/api/alpha/utils/post.py:365, 752). Aligning them is what makes an upstream
--    query shape runnable against this schema at all; the port's own call sites change
--    in the same commit.
--
-- Neither statement is a rename-for-tidiness: one removes a table no code can use, the
-- other makes an upstream fragment portable. Nothing else in the schema references
-- either column.

DROP TABLE IF EXISTS community_favourite;

ALTER TABLE read_posts   RENAME COLUMN post_id TO read_post_id;
ALTER TABLE hidden_posts RENAME COLUMN post_id TO hidden_post_id;
