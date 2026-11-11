-- `app/models.py:1021` — `ban_votes = db.Column(db.Boolean, default=False)`.
--
-- The sibling flags already exist here (`ban_posts`, `ban_comments`), and
-- `ban_comments` is already enforced (`comment.rs`, the comment-creation guard),
-- but `ban_votes` was missing from the schema entirely, so the two upstream
-- predicates that read it — `can_upvote` and `can_downvote`
-- (`app/utils.py:2132`, `:2176`) — had nothing to read and every vote from a
-- muted account was accepted.
--
-- NOT NULL with a default, matching `banned` and the other ban flags in this
-- schema: the column is read on every vote, so a NULL would have to be
-- coalesced at each read site, and `default=False` upstream means the same
-- thing.
ALTER TABLE "user"
    ADD COLUMN IF NOT EXISTS ban_votes BOOLEAN NOT NULL DEFAULT FALSE;

COMMENT ON COLUMN "user".ban_votes IS
    'Voting muted by an admin; can_upvote/can_downvote refuse (app/models.py:1021)';
