-- ── pyfedi: the Float columns are double precision, not REAL (float4) ─────
--
-- pyfedi declares its floating-point columns as SQLAlchemy `db.Float`:
--     reputation    = db.Column(db.Float, default=0.0)                    (app/models.py:1042)
--     attitude      = db.Column(db.Float, default=None)                  (app/models.py:1043)
--     ranking       = db.Column(db.Float, default=0.0, index=True)       (app/models.py:1741)
--     ranking_scaled= db.Column(db.Float, default=0.0, index=True)       (app/models.py:1742)
--     ranking (reply) = db.Column(db.Float, default=0.0, index=True)     (app/models.py:2854)
--
-- SQLAlchemy's `Float` without a precision maps to Postgres `double
-- precision` (float8), NOT `real` (float4). This port declared all five
-- columns `REAL` in `000_clean_schema.sql:389-390, 804-805, 861`, so the port
-- stored 4 bytes where upstream stores 8.
--
-- What that costs, measured rather than assumed:
--
--   1. THE ROUNDING IS THROWN AWAY. The port deliberately mirrors upstream's
--      7-place rounding (`post::post_ranking` ends with `round(ranked, 7)`,
--      because upstream does `round(..., 7)` at app/models.py:2650). A float4
--      column silently discards it: at a live row's magnitude (~2360.7) float4
--      holds about 4 decimal places, so a computed 2360.7167570 is stored as
--      2360.7168. Ordering impact is negligible (0.00004 in a unit where a
--      day is 1.92), but VERIFICATION impact is not: a check comparing the
--      stored value to the computed value at the computed value's own
--      precision reads `MATCH=false` while the binary is exactly right.
--
--   2. ONE OF THE FIVE WAS ALREADY A LIVE 500. `user.reputation` was read
--      as `Option<f64>` by `admin::list_users` (`admin.rs:244`) while the
--      column was REAL. sqlx type-checks a column against the Rust type on
--      read, so `GET /api/admin/users` failed to decode and answered
--      **HTTP 500 {"error":"Database error"}** on every request. The same
--      column is read as `f32` in `profile.rs` (four places) — which is why
--      the profile surface worked and the admin surface did not, and why
--      nothing noticed: the admin user list has no test.
--
--      The measurement, not an assumption: a real request against a running
--      server returned 500, and sqlx's own error says why
--      ("Rust type `Option<f64>` (as SQL type `FLOAT8`) is not compatible
--      with SQL type `FLOAT4`"). sqlx REJECTS the mismatch — it does not
--      silently decode a float8 as a float4.
--
-- The cast is a widening (float4 -> float8) and therefore lossless: no
-- row's number changes, and every existing value is exactly representable in
-- float8. The rows are already correct; they were being stored at half the
-- precision upstream keeps them at, and read at a width one of them did not
-- even agree with.
--
-- `post.ranking_scaled` is widened here even though nothing in this port
-- writes it yet (it is upstream's `scaled` sort key, a named gap): leaving
-- one column of a declared pair at the wrong width would make the pair
-- inconsistent for no reason, and upstream declares both the same way.

ALTER TABLE "user"
    ALTER COLUMN reputation TYPE DOUBLE PRECISION USING reputation::double precision,
    ALTER COLUMN attitude   TYPE DOUBLE PRECISION USING attitude::double precision;

ALTER TABLE post
    ALTER COLUMN ranking        TYPE DOUBLE PRECISION USING ranking::double precision,
    ALTER COLUMN ranking_scaled TYPE DOUBLE PRECISION USING ranking_scaled::double precision;

ALTER TABLE post_reply
    ALTER COLUMN ranking TYPE DOUBLE PRECISION USING ranking::double precision;
