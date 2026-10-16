-- ── pyfedi: poll.mode is Text ('single' / 'multiple'), not an Integer ────────
--
-- Found by exercising the inbound PollVote path for the first time. The Rust binds
-- 'single' / 'multiple' and compares against them (`poll.rs:66`, `poll.rs:196`),
-- which is exactly what pyfedi declares:
--     mode = db.Column(db.String(10))  # 'single' or 'multiple' determines whether
--                                      # people can vote for one or multiple options
--     (`app/models.py:3707`)
-- but `000_clean_schema.sql:990` created the column as `INTEGER DEFAULT 0`.
--
-- So every write and every read of it failed at runtime, and the whole feature was
-- unreachable from either door:
--     invalid input syntax for type integer: "single"   (SQLSTATE 22P02)
-- on `POST /api/polls` (create), on `POST /api/polls/vote` (cast), and — reached
-- through the same `poll::cast_votes` — on an inbound `PollVote` activity, which is
-- how this was found.
--
-- A plain `USING mode::text` would have turned existing 0/1 rows into '0'/'1', which
-- matches neither branch of the comparison, so the meanings are mapped instead:
-- pyfedi's own two values are single (the default) and multiple.
--
-- `poll_choice.poll_id` is left as it is: it is a nullable FK to `poll(post_id)` and
-- the code resolves the poll through `poll_choice.post_id`, so nothing depends on it.

ALTER TABLE poll ALTER COLUMN mode DROP DEFAULT;

ALTER TABLE poll
    ALTER COLUMN mode TYPE TEXT
    USING (CASE mode WHEN 1 THEN 'multiple' ELSE 'single' END);

ALTER TABLE poll ALTER COLUMN mode SET DEFAULT 'single';
