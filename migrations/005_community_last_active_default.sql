-- community.last_active had no DEFAULT (unlike post.last_active), while the
-- /api/alpha community-create handler omits the column, so it inserted NULL.
-- CommunityRow decodes last_active into a non-Option DateTime, so any later
-- read of such a community failed with
--   ColumnDecode { index: "last_active", source: UnexpectedNullError }
-- and answered 500. Verified live: 3 alphacomm_* rows with last_active IS NULL
-- and two DecodeError 500s in the server log.
--
-- Make community.last_active match post: default to NOW(), backfill existing
-- rows from created_at, then enforce NOT NULL so the decode can never fail.

ALTER TABLE community ALTER COLUMN last_active SET DEFAULT NOW();

UPDATE community SET last_active = created_at WHERE last_active IS NULL;

ALTER TABLE community ALTER COLUMN last_active SET NOT NULL;
