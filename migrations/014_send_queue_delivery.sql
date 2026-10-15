-- Outbound delivery has to survive a delay, so a queue row must carry the facts
-- delivery needs at SEND time rather than a pre-signed request.
--
-- pyfedi stores the signing material and the retry state on the row itself
-- (`app/models.py:4243` SendQueue: destination, destination_domain, actor,
-- private_key, payload, retries, max_retries, retry_reason, created, send_after)
-- and signs inside `post_request`— that is, at send time, not at enqueue time
-- (`app/activitypub/signature.py`). This port signed at enqueue and stored the
-- finished headers, which cannot work: every receiver enforces a window on the
-- signed `Date` (this port's own verifier refuses more than an hour, so does
-- Mastodon), and a row waits precisely when delivery is failing. A row enqueued
-- and drained an hour later carried a stale signature that no peer would accept,
-- and the drain kept re-sending it forever.
--
-- Two deliberate differences from upstream's row, both named where the code is:
--
--   * `actor_url` instead of `private_key`: the drain looks the key up in
--     `ap_key` by the actor it is signing as, so no private key is stored in a
--     queue table (upstream's row holds the PEM in plain text). Same fresh
--     signature, no secret at rest.
--   * `sent` is kept rather than upstream's delete-on-process, so the row is
--     evidence of what was delivered and why anything was dropped. Sent rows are
--     removed after a week, which is upstream's own retention
--     (`app/shared/tasks/maintenance.py:61` cleanup_send_queue).
--
-- Rows enqueued before this migration carry the old payload shape
-- ({"url", "headers", "body"}). The signature they hold is already worthless to
-- every peer, so the backfill recovers the SIGNER from the stored keyId and the
-- drain re-signs; nothing queued is thrown away.

ALTER TABLE send_queue
    ADD COLUMN IF NOT EXISTS destination_domain text,
    ADD COLUMN IF NOT EXISTS actor_url          text,
    ADD COLUMN IF NOT EXISTS retries            integer NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS max_retries        integer NOT NULL DEFAULT 40,
    ADD COLUMN IF NOT EXISTS retry_reason       text,
    ADD COLUMN IF NOT EXISTS send_after         timestamptz NOT NULL DEFAULT NOW(),
    ADD COLUMN IF NOT EXISTS last_attempt_at    timestamptz;

-- The host of the target inbox, as `instance.domain` stores it: no scheme, no
-- port, lowercased. A published URL carries a port when the instance is not
-- proxied and `WHERE domain = $1` would match nothing.
UPDATE send_queue
   SET destination_domain = lower(split_part(split_part(split_part(payload->>'url', '//', 2), '/', 1), ':', 1))
 WHERE destination_domain IS NULL
   AND payload->>'url' IS NOT NULL;

-- Recover the signer from the keyId the old row stored: `keyId="<actor>#main-key"`.
UPDATE send_queue
   SET actor_url = regexp_replace(payload->'headers'->>'Signature', '.*keyId="([^"#]+).*$', '\1')
 WHERE actor_url IS NULL
   AND payload ? 'headers'
   AND payload->'headers'->>'Signature' ~ 'keyId="[^"#]+';

-- The old rows must not be re-sent with the frozen headers they carry.
UPDATE send_queue
   SET payload = jsonb_build_object('url', payload->>'url', 'body', payload->'body')
 WHERE payload ? 'headers';

CREATE INDEX IF NOT EXISTS idx_send_queue_due
    ON send_queue (send_after) WHERE sent = FALSE;
CREATE INDEX IF NOT EXISTS idx_send_queue_domain
    ON send_queue (destination_domain) WHERE sent = FALSE;
