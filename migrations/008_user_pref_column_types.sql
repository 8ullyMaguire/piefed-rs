-- ── pyfedi: the user preference columns are Integers, not Boolean/Text ──────
--
-- Found by exercising `POST /api/users/me/settings` and `/profile` for the
-- first time: both answered 500 for *every* request, with
--     COALESCE types integer and boolean cannot be matched
--     COALESCE types integer and text cannot be matched
-- The Rust was right and the schema was wrong — `profile.rs` binds these as
-- i32, which is what pyfedi declares. `user_settings.rs` had been written to
-- match the wrong schema (bool / String), so it is aligned in the same commit.
--
-- pyfedi `app/models.py`:
--     hide_nsfw  = db.Column(db.Integer, default=1)
--     hide_nsfl  = db.Column(db.Integer, default=1)
--     hide_gen_ai= db.Column(db.Integer, default=2)   # 0 show, 1 hide, 2 label, 3 semi-transparent
--     accept_private_messages = db.Column(db.Integer, default=3)  # 0 none, 1 this instance, 2 trusted, 3 all
-- All four are on the same 0-3 scale as `ignore_bots` (admin/forms.py
-- `hide_type_choices`: Show / Hide / Blur / Transparent). A boolean cannot
-- represent Blur or "label", which is why the port's schema could not express
-- the settings the API was accepting.

-- hide_nsfw / hide_nsfl / hide_gen_ai: BOOLEAN -> INTEGER.
-- FALSE->0 (Show) / TRUE->1 (Hide) is the only mapping the boolean could hold.
ALTER TABLE "user" ALTER COLUMN hide_nsfw DROP DEFAULT;
ALTER TABLE "user" ALTER COLUMN hide_nsfw TYPE INTEGER USING (CASE WHEN hide_nsfw THEN 1 ELSE 0 END);
ALTER TABLE "user" ALTER COLUMN hide_nsfw SET DEFAULT 1;
ALTER TABLE "user" ALTER COLUMN hide_nsfw SET NOT NULL;

ALTER TABLE "user" ALTER COLUMN hide_nsfl DROP DEFAULT;
ALTER TABLE "user" ALTER COLUMN hide_nsfl TYPE INTEGER USING (CASE WHEN hide_nsfl THEN 1 ELSE 0 END);
ALTER TABLE "user" ALTER COLUMN hide_nsfl SET DEFAULT 1;
ALTER TABLE "user" ALTER COLUMN hide_nsfl SET NOT NULL;

-- hide_gen_ai keeps upstream's default of 2 (label), not 0: an account that
-- never touched the setting should get what upstream gives it.
ALTER TABLE "user" ALTER COLUMN hide_gen_ai DROP DEFAULT;
ALTER TABLE "user" ALTER COLUMN hide_gen_ai TYPE INTEGER USING (CASE WHEN hide_gen_ai THEN 1 ELSE 0 END);
ALTER TABLE "user" ALTER COLUMN hide_gen_ai SET DEFAULT 2;
ALTER TABLE "user" ALTER COLUMN hide_gen_ai SET NOT NULL;

-- accept_private_messages: TEXT -> INTEGER. The port stored a word; the names
-- are pyfedi's (`app/api/alpha/utils/user.py` maps the API's strings to these
-- integers: "None"->0, "Local"->1, "Trusted"->2). Matched case-insensitively,
-- with anything unrecognised going to 3 — which is both upstream's default and
-- what the only value in the database ('anyone') means.
ALTER TABLE "user" ALTER COLUMN accept_private_messages DROP DEFAULT;
ALTER TABLE "user" ALTER COLUMN accept_private_messages TYPE INTEGER USING (
    CASE LOWER(accept_private_messages)
        WHEN 'none'    THEN 0
        WHEN 'local'   THEN 1
        WHEN 'trusted' THEN 2
        WHEN 'anyone'  THEN 3
        WHEN 'all'     THEN 3
        ELSE 3
    END
);
ALTER TABLE "user" ALTER COLUMN accept_private_messages SET DEFAULT 3;
ALTER TABLE "user" ALTER COLUMN accept_private_messages SET NOT NULL;
