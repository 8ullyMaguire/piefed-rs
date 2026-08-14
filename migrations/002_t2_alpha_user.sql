-- Tier 2 (alpha API: user + reply) parity columns.
--
-- The port's `000_clean_schema.sql` must not be edited after first apply
-- (sqlx migration checksum), so parity columns that upstream pyfedi has but
-- the port schema lacks are added here as a new migration.
--
-- Verified against the port schema (migrations/000_clean_schema.sql):
--   * "user" ALREADY has totp_enabled (settings.totp_enabled too) and pyfedi
--     exposes no TOTP routes -> nothing to add.
--   * user_note ALREADY has `note` (pyfedi's API writes UserNote.body, but the
--     alpha note handler stores the text in the port's canonical `note`
--     column) -> nothing to add.
--   * user_extra_field ALREADY has label + value -> nothing to add.
--   * report ALREADY has `reasons` (the alpha comment-report handler stores
--     the reason there) -> nothing to add.
--   * language table exists but is EMPTY -> seed English so comment creation
--     with a language_id is possible.
--
-- 1. language — seed the English row (id 1) used by comment creation's
--    language_id fallback.

INSERT INTO language (code, name)
SELECT 'en', 'English'
WHERE NOT EXISTS (SELECT 1 FROM language WHERE code = 'en');

-- 2. user_flair — add the free-text flair column pyfedi's UserFlair API
--    (user/community/flair text) writes; the port table only stores a
--    community_flair_id reference.

ALTER TABLE user_flair ADD COLUMN IF NOT EXISTS flair TEXT;
