-- ── pyfedi: post.from_reposter / user.reposter* — bot & reposter visibility ──
--
-- pyfedi's Reposter feature (migration d4e8677025cd_reposters) marks an account
-- as a reposter and stamps each post it creates with `from_reposter`, so that a
-- reader can choose to hide reposts. 006_v18x_parity.sql added the four columns
-- but left three gaps that only matter once something *uses* them:

-- 1. `user.ignore_bots` was declared BOOLEAN in 000_clean_schema.sql, but
--    pyfedi's is `db.Column(db.Integer, default=0)` and the value is a
--    4-state scale from the web form's `hide_type_choices`:
--        0 = Show, 1 = Hide, 2 = Blur, 3 = Transparent
--    A boolean cannot represent Blur or Transparent, and it disagrees with the
--    sibling column 006 added: `ignore_reposters INTEGER DEFAULT 0`. The two
--    are read by the same code and must have the same type.
--    It also makes the alpha profile-update path fail at runtime, which binds
--    an i32: `COALESCE($32, ignore_bots)` with int4 against a boolean column is
--    "COALESCE types integer and boolean cannot be matched".
--    FALSE->0 / TRUE->1 is the only mapping the boolean could hold. NULL is
--    folded into 0 and the column is made NOT NULL DEFAULT 0: pyfedi leaves it
--    nullable, but every read site tests `= 1`, so NULL and 0 mean the same
--    thing ("Show"), and a nullable column read into a non-Option type is the
--    latent-500 this repo's README warns about.
ALTER TABLE "user" ALTER COLUMN ignore_bots DROP DEFAULT;
ALTER TABLE "user" ALTER COLUMN ignore_bots TYPE INTEGER
    USING (CASE WHEN ignore_bots THEN 1 ELSE 0 END);
ALTER TABLE "user" ALTER COLUMN ignore_bots SET DEFAULT 0;
ALTER TABLE "user" ALTER COLUMN ignore_bots SET NOT NULL;

-- 2. `post.from_reposter` was added nullable with no default, so rows created
--    before this migration hold NULL and every read must defend against it.
--    Give it the same shape as its sibling `from_bot` (NOT NULL DEFAULT FALSE,
--    added in 000_clean_schema.sql) so the two cannot disagree.
UPDATE post SET from_reposter = FALSE WHERE from_reposter IS NULL;
ALTER TABLE post ALTER COLUMN from_reposter SET DEFAULT FALSE;
ALTER TABLE post ALTER COLUMN from_reposter SET NOT NULL;

-- 3. Indexes. pyfedi declares `reposter`, `reposter_override` and
--    `from_reposter` with index=True; 006 added the columns without them. The
--    listing filter added alongside this migration scans exactly these.
CREATE INDEX IF NOT EXISTS idx_post_from_reposter ON post (from_reposter) WHERE from_reposter = TRUE;
CREATE INDEX IF NOT EXISTS idx_user_reposter ON "user" (reposter) WHERE reposter = TRUE;
CREATE INDEX IF NOT EXISTS idx_user_reposter_override ON "user" (reposter_override) WHERE reposter_override = TRUE;
