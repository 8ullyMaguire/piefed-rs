-- Vote-row emoji (pyfedi PostVote.emoji / PostReplyVote.emoji, exposed by the
-- v1.9.8 /post/upvote|downvote and /comment/upvote|downvote request bodies).
-- The port keeps its INTEGER `value` scale (chk_*_value IN (1,-1)) rather than
-- upstream's FLOAT `effect`; `emoji` is the same nullable label upstream stores.
ALTER TABLE post_vote ADD COLUMN IF NOT EXISTS emoji VARCHAR(50);
ALTER TABLE post_reply_vote ADD COLUMN IF NOT EXISTS emoji VARCHAR(50);
