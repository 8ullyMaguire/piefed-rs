-- Upstream Community.content_retention is db.Integer, default -1
-- (app/models.py:631). The port's baseline schema created it as TEXT, which
-- broke the retention comparisons and label arithmetic.
ALTER TABLE community ALTER COLUMN content_retention DROP DEFAULT;
ALTER TABLE community ALTER COLUMN content_retention TYPE INTEGER
    USING CASE
        WHEN content_retention IS NULL OR btrim(content_retention) = '' THEN NULL
        ELSE content_retention::integer
    END;
ALTER TABLE community ALTER COLUMN content_retention SET DEFAULT -1;
