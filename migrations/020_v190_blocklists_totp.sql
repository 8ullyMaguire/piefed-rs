-- 020_v190_blocklists_totp.sql
--
-- pyfedi v1.9.0 (codeberg.org/rimu/pyfedi, tag v1.9.0 = daaaff92) adds three
-- features that need schema: shared blocklists, TOTP two-factor, and the
-- auto-ban config. Two upstream Alembic revisions carry them:
--
--   * migrations/versions/17f1fd2970a4_blocklists.py — blocklist,
--     blocklist_item, blocklist_member, blocklist_join_request and
--     user_block.blocked_via_blocklist
--   * migrations/versions/747528f748ff_totp.py — user_totp_secret,
--     user_trusted_device
--
-- Column order, names and nullability follow the Alembic files, with two
-- deliberate differences, both because this schema is not upstream's:
--
--   1. Types are the port's: BIGINT ids, TIMESTAMPTZ timestamps. Upstream's
--      Integer/DATETIME map to BIGINT/TIMESTAMPTZ here for every other table,
--      and a blocklist row joins `user` and `instance`, so the types have to
--      agree or the FK fails to create.
--   2. The auto-ban settings live as two columns on the port's single-row
--      `settings` table, not as rows in upstream's key/value `settings`
--      (name PK, value JSON string, `app/models.py:3578`). The port modelled
--      that table as one wide row and every reader here goes through it; the
--      VALUES still read back the way upstream's do — a JSON array of instance
--      ids and a newline-separated keyword string — so the behaviour that
--      `get_setting('auto_ban_instances', [])` gives pyfedi is preserved.
--
-- NOT NULL is set on the two join keys of each child table and on the UUID of
-- a join request, which upstream leaves nullable. A NULL row there is a row no
-- query in either codebase can use: `blocklist_item.blocklist_id IS NULL` is
-- in no blocklist, and `blocklist_join_request.uuid` is interpolated into the
-- Follow id.

-- --- Shared blocklists --------------------------------------------------
-- A blocklist is a user-owned, federated actor (type 'Blocklist') at
-- /b/{machine_name}. Its `following` collection is the accounts it blocks;
-- its members are the local users who subscribed.
CREATE TABLE blocklist (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT REFERENCES "user"(id) ON DELETE CASCADE,
    title                   VARCHAR(256),
    machine_name            VARCHAR(50),
    description             TEXT,
    description_html        TEXT,
    public_key              TEXT,
    private_key             TEXT,
    subscriptions_count     INTEGER DEFAULT 0,
    instance_id             BIGINT REFERENCES instance(id) ON DELETE SET NULL,
    num_blocked             INTEGER DEFAULT 0,
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    last_edit               TIMESTAMPTZ DEFAULT NOW(),
    ap_id                   VARCHAR(255),
    ap_profile_id           VARCHAR(255) UNIQUE,
    ap_public_url           VARCHAR(255),
    ap_followers_url        VARCHAR(255),
    ap_following_url        VARCHAR(255),
    ap_domain               VARCHAR(255),
    ap_preferred_username   VARCHAR(255),
    ap_fetched_at           TIMESTAMPTZ,
    ap_deleted_at           TIMESTAMPTZ,
    ap_inbox_url            VARCHAR(255),
    ap_outbox_url           VARCHAR(255),
    ap_moderators_url       VARCHAR(255)
);

CREATE INDEX idx_blocklist_ap_id ON blocklist (ap_id);
CREATE INDEX idx_blocklist_instance_id ON blocklist (instance_id);
CREATE INDEX idx_blocklist_machine_name ON blocklist (machine_name);
CREATE INDEX idx_blocklist_user_id ON blocklist (user_id);
-- One local blocklist per name: upstream's uniqueness is enforced by the
-- route's `apply_blocklist_url_rules` query, and this makes the race lose.
CREATE UNIQUE INDEX uq_blocklist_local_machine_name
    ON blocklist (machine_name) WHERE ap_id IS NULL;

-- The accounts on a list.
CREATE TABLE blocklist_item (
    id                      BIGSERIAL PRIMARY KEY,
    blocklist_id            BIGINT NOT NULL REFERENCES blocklist(id) ON DELETE CASCADE,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE
);

CREATE INDEX idx_blocklist_item_blocklist_id ON blocklist_item (blocklist_id);
CREATE INDEX idx_blocklist_item_user_id ON blocklist_item (user_id);
-- `add_to_blocklist` checks for an existing row and returns False; the index is
-- what stops two concurrent adds from both passing that check.
CREATE UNIQUE INDEX uq_blocklist_item ON blocklist_item (blocklist_id, user_id);

-- The subscribers. The owner is always a member with is_owner = TRUE.
CREATE TABLE blocklist_member (
    id                      BIGSERIAL PRIMARY KEY,
    blocklist_id            BIGINT NOT NULL REFERENCES blocklist(id) ON DELETE CASCADE,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    is_owner                BOOLEAN DEFAULT FALSE,
    created_at              TIMESTAMPTZ DEFAULT NOW()
);

CREATE INDEX idx_blocklist_member_blocklist_id ON blocklist_member (blocklist_id);
CREATE INDEX idx_blocklist_member_user_id ON blocklist_member (user_id);
CREATE UNIQUE INDEX uq_blocklist_member ON blocklist_member (blocklist_id, user_id);

-- A pending Follow to a remote blocklist, kept so that leaving can Undo the
-- exact activity that was sent (`join_blocklist` in app/shared/blocklist.py).
CREATE TABLE blocklist_join_request (
    id                      BIGSERIAL PRIMARY KEY,
    uuid                    UUID NOT NULL,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    blocklist_id            BIGINT NOT NULL REFERENCES blocklist(id) ON DELETE CASCADE
);

CREATE INDEX idx_blocklist_join_request_blocklist_id ON blocklist_join_request (blocklist_id);
CREATE INDEX idx_blocklist_join_request_uuid ON blocklist_join_request (uuid);
CREATE UNIQUE INDEX uq_blocklist_join_request ON blocklist_join_request (blocklist_id, user_id);

-- Which block a row in user_block came from. A hand-made block is FALSE and the
-- blocklist code never removes it; this is the whole reason the column exists.
ALTER TABLE user_block ADD COLUMN blocked_via_blocklist BOOLEAN DEFAULT FALSE NOT NULL;

-- --- TOTP two-factor ----------------------------------------------------
-- The secret is stored encrypted, never in plaintext. Upstream uses
-- cryptography.fernet with a key derived from SECRET_KEY
-- (app/models.py:_totp_fernet); the port uses AES-256-GCM under a key derived
-- from JWT_SECRET. Same property, different primitive — see backend/src/totp.rs.
-- 165 chars is upstream's width and comfortably holds base64(nonce|ct|tag).
CREATE TABLE user_totp_secret (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    totp_secret             VARCHAR(165),
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    last_used_at            TIMESTAMPTZ
);

CREATE INDEX idx_user_totp_secret_user_id ON user_totp_secret (user_id);

-- A device that may skip the code: the browser holds the token in a cookie.
CREATE TABLE user_trusted_device (
    id                      BIGSERIAL PRIMARY KEY,
    user_id                 BIGINT NOT NULL REFERENCES "user"(id) ON DELETE CASCADE,
    token                   VARCHAR(150),
    created_at              TIMESTAMPTZ DEFAULT NOW(),
    last_used_at            TIMESTAMPTZ,
    expires_at              TIMESTAMPTZ,
    user_agent              VARCHAR(150)
);

CREATE INDEX idx_user_trusted_device_user_id ON user_trusted_device (user_id);
CREATE UNIQUE INDEX uq_user_trusted_device_token ON user_trusted_device (token) WHERE token IS NOT NULL;

-- --- Auto-ban -----------------------------------------------------------
-- Follow these instances' bans, and only when the reason matches one of these
-- keywords (an empty keyword list accepts every ban from a followed instance).
ALTER TABLE settings ADD COLUMN auto_ban_instances JSONB NOT NULL DEFAULT '[]'::jsonb;
ALTER TABLE settings ADD COLUMN auto_ban_instances_keywords TEXT NOT NULL DEFAULT '';
