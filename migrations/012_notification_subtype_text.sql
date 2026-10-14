-- ── notification.subtype is a *word* in pyfedi, not a number ────────────────
--
-- Found by needing ONE value: `comment_mention`. pyfedi's
-- `app/models.py:3661` declares
--     subtype = db.Column(db.String(50), index=True)
-- and every writer in it names a word — `comment_mention`, `post_mention`,
-- `chat_message`, `new_follower`, `new_reply_on_followed_comment`,
-- `top_level_comment_on_followed_post`, `chat_conversation_reported`, … The
-- port declared the column INTEGER and filled it with copies of the
-- notification *type* (7, 20, 30) or 0, which cannot express any of them.
--
-- This is not cosmetic: the subtype is what pyfedi's unread counter and its
-- replies/mentions endpoints *filter on* (`app/api/alpha/utils/user.py:146-167`
-- and `:190-207`), and `notif_subtype` is a required String on the alpha API
-- schema (`app/api/alpha/schema.py:1166`). With numbers in the column,
-- `subtype = 'comment_mention'` matches nothing, and the port's own
-- `/user/mentions` — which reads `notif_type = 6` — could only ever answer with
-- an empty list, because nothing in the port ever wrote a 6 either.
--
-- The three pairs below are every pair the port has ever written, mapped to the
-- word pyfedi writes for that same event:
--     (7, 7)   chat.rs:205, private_message.rs:413   -> 'chat_message'
--     (7, 0)   profile.rs:760 (a Follow)             -> 'new_follower'
--     (20, 20) chat.rs:950                           -> 'chat_conversation_reported'
--     (20, 30) private_message.rs:782                -> 'chat_conversation_reported'
--
-- The (7, 0) rows are also *mislabelled*: a follow was stamped
-- `notif_type 7` (= NOTIF_MESSAGE, "I have a new chat message",
-- app/constants.py:63) where pyfedi uses NOTIF_FOLLOW = 13 (`:69`). Subtype 0
-- is what distinguishes them from a real message in the same rows, so the same
-- migration repairs the type. The application-side writer is fixed in the same
-- commit; this is the existing rows.
--
-- Anything else becomes NULL rather than a number-as-text: a subtype string is
-- a tag other code matches on, and "5" matches nothing. NULL is also a value
-- pyfedi writes deliberately (no subtype, e.g. app/shared/tasks/notes.py:1168).

ALTER TABLE notification ALTER COLUMN subtype TYPE TEXT USING (
    CASE
        WHEN notif_type = 7  AND subtype = 0 THEN 'new_follower'
        WHEN notif_type = 7  AND subtype = 7 THEN 'chat_message'
        WHEN notif_type = 20 THEN 'chat_conversation_reported'
        ELSE NULL
    END
);

UPDATE notification
   SET notif_type = 13
 WHERE notif_type = 7
   AND subtype = 'new_follower';

-- pyfedi indexes it (`db.Column(db.String(50), index=True)`); the unread-count
-- and mentions queries filter on this column alone.
CREATE INDEX IF NOT EXISTS ix_notification_subtype ON notification (subtype);
