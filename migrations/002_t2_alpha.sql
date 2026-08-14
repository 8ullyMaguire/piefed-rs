-- Tier 2 (/api/alpha: Post + PrivateMessage + Upload + Admin) parity columns.
--
-- The port's `000_clean_schema.sql` must not be edited after first apply
-- (sqlx migration checksum), so parity columns that upstream pyfedi has but
-- the port schema lacks are added here as a new migration.
--
-- 1. chat_message — private message parity columns used by the /api/alpha
--    private_message endpoints (pyfedi ChatMessage model):
--      deleted           author soft-delete (DELETE /private_message)
--      reported          message was reported (shown in report views)
--      body_html         rendered markdown (PUT /private_message)
-- 2. conversation_member.joined — pyfedi's "leave conversation" flag.
--    The alpha PM list/conversation endpoints only return conversations the
--    user has not left. The port's 000 schema has no `joined` column; the
--    chat.rs leave endpoint hard-deletes the membership row, so a separate
--    soft-leave flag is required to match pyfedi semantics.

ALTER TABLE chat_message
    ADD COLUMN IF NOT EXISTS deleted          BOOLEAN DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS reported         BOOLEAN DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS body_html        TEXT;

ALTER TABLE conversation_member
    ADD COLUMN IF NOT EXISTS joined           BOOLEAN DEFAULT TRUE;

CREATE INDEX IF NOT EXISTS idx_chat_message_conversation_id
    ON chat_message (conversation_id);
CREATE INDEX IF NOT EXISTS idx_chat_message_recipient_read
    ON chat_message (conversation_id, read) WHERE read = FALSE;
