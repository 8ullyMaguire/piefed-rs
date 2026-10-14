-- post_reply.collapsible means "a viewer may collapse this reply", and pyfedi
-- declares it `default=True` and stamps it at insert as
-- `collapsible=user.id != post.user_id` (app/models.py:2858, 2933): a reply by
-- the post's own author is never collapsible, everyone else's is.
--
-- This port declared the column `BOOLEAN DEFAULT FALSE`, which is the opposite
-- of upstream, and no reply insert named it — so every reply here was
-- permanently non-collapsible. Nothing failed, because the two consequences
-- cancel: a low-scoring reply neither collapses (it is not collapsible) nor is
-- hidden by the viewer's `reply_hide_threshold` (which exempts
-- non-collapsible replies, app/post/util.py:163). The behaviour was "nothing
-- happens", which reads exactly like a setting that is off.
--
-- The backfill applies upstream's own insert rule to the rows that predate it,
-- rather than flagging everything collapsible: the post's author keeps their
-- replies open, which is the half of the rule that carries meaning.

ALTER TABLE post_reply ALTER COLUMN collapsible SET DEFAULT TRUE;

UPDATE post_reply r
   SET collapsible = (r.user_id IS DISTINCT FROM p.user_id)
  FROM post p
 WHERE p.id = r.post_id
   AND r.collapsible IS DISTINCT FROM (r.user_id IS DISTINCT FROM p.user_id);
