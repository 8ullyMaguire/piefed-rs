-- `instance.active_1mo` / `instance.active_6mo` and the partial index that makes
-- counting them cheap.
--
-- The columns are pyfedi's (`app/models.py:113-114`, both `Integer default 0`).
-- `/statistics` renders `instance.active_1mo` for every instance it lists, and
-- `main/routes.py:1326-1331` refreshes the local row once a day from
-- `activitypub/util.py:71-73`.
--
-- The index is `migrations/versions/7c5a293ed40c_nodeinfo_indexes.py:22`
-- verbatim, predicate included: the three counting queries
-- (`active_day`/`active_month`/`active_half_year`) all filter on the same three
-- flags, so a plain `last_seen` index would be read with a filter on top of it.
ALTER TABLE instance ADD COLUMN IF NOT EXISTS active_1mo INTEGER DEFAULT 0;
ALTER TABLE instance ADD COLUMN IF NOT EXISTS active_6mo INTEGER DEFAULT 0;

CREATE INDEX IF NOT EXISTS idx_user_local_active_last_seen
    ON "user" (last_seen)
    WHERE ap_id IS NULL
      AND verified IS TRUE
      AND banned IS FALSE
      AND deleted IS FALSE;
