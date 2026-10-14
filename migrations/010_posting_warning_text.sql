-- ── pyfedi: a posting warning is TEXT the moderator wrote, not a flag ───────
--
-- pyfedi `app/models.py`:
--     Community.posting_warning          = db.Column(db.String(512))   # :612
--     Community.posting_warning_override = db.Column(db.String(512))   # :613
--     Instance.posting_warning           = db.Column(db.String(512))   # :109
--
-- and the behaviour that gives them meaning, `app/community/routes.py` on the
-- create-post page (GET):
--     if community.posting_warning or community.posting_warning_override:
--         flash(community.posting_warning_override or community.posting_warning)
--     if community.instance.posting_warning:
--         flash(community.instance.posting_warning)
--
-- The port declared community.posting_warning and instance.posting_warning as
-- BOOLEAN (000_clean_schema.sql), and 006 added posting_warning_override as
-- VARCHAR(512) — so the override could hold "read the rules before posting"
-- while the warning it overrides could hold only TRUE. That is not a cosmetic
-- mismatch: it made the feature impossible to build. There was no message to
-- show a poster, so nothing could be shown, and nothing was: the only code in
-- the tree that touched posting_warning was the settings round-trip in
-- community_settings.rs, which read the boolean and wrote it back. Nothing has
-- ever displayed it. A boolean cannot carry a message, exactly as
-- 008_user_pref_column_types.sql found that a boolean cannot carry "Blur".
--
-- Data: TRUE/FALSE carried no text, so there is nothing to preserve and nothing
-- to invent. Both columns become '' — the honest value, since the port never
-- had a message to lose and (checked by grep) never surfaced the flag to a
-- user either. Writing 'true' into a column that is shown to posters would
-- invent a warning, which is worse than having none.
--
-- community.posting_warning_override is already VARCHAR(512) from 006 and is
-- left as it is; this migration only aligns the two columns that were typed
-- wrongly, and 011 wires the behaviour that reads all three.

ALTER TABLE community ALTER COLUMN posting_warning DROP DEFAULT;
ALTER TABLE community ALTER COLUMN posting_warning TYPE VARCHAR(512) USING (''::VARCHAR(512));
ALTER TABLE community ALTER COLUMN posting_warning SET DEFAULT '';
ALTER TABLE community ALTER COLUMN posting_warning SET NOT NULL;

ALTER TABLE instance ALTER COLUMN posting_warning DROP DEFAULT;
ALTER TABLE instance ALTER COLUMN posting_warning TYPE VARCHAR(512) USING (''::VARCHAR(512));
ALTER TABLE instance ALTER COLUMN posting_warning SET DEFAULT '';
ALTER TABLE instance ALTER COLUMN posting_warning SET NOT NULL;
