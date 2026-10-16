//! Instance health — the maintenance sweep that **writes** what the rest of this
//! port only reads.
//!
//! `instance.failures`, `instance.dormant`, `instance.gone_forever` and
//! `instance.liability` all exist in the schema and all four were read by something
//! (two admin listings, the send queue's dormant/410 handling, the instance list)
//! while **nothing in this build ever wrote them**. A column with readers and no
//! writer is not a missing feature, it is a feature whose only writer is a task this
//! port does not have: upstream pyfedi refreshes every remote instance from celery
//! beat's maintenance batch (`app/cli.py` → `monitor_healthy_instances`,
//! `app/shared/tasks/maintenance.py:530`). This module is that task.
//!
//! # What it does, in upstream's order
//!
//! For every instance that is neither dormant nor gone for ever and is not the local
//! site (`Instance.gone_forever == False, Instance.dormant == False, Instance.id != 1`):
//!
//! 1. **NodeInfo discovery** — if the row has no `nodeinfo_href`, GET
//!    `<scheme>://<domain>/.well-known/nodeinfo` and take the first link whose `rel`
//!    is the 2.0 or 2.1 schema (`maintenance.py:557-566`). Finding one records it and
//!    **resets** `failures`, `dormant` and `gone_forever` — a reachable instance is a
//!    healthy one. Finding none, or a status ≥ 300, or a transport error, is a
//!    failure.
//! 2. **NodeInfo itself** — GET the stored href and read
//!    `software.name`/`software.version` into `software`/`version`, lowercased and
//!    truncated to 50 characters (`maintenance.py:583-593`), again resetting the three
//!    health fields. A status ≥ 300 **clears the href** as well, so the next pass
//!    rediscovers it, and is a failure. So is a 200 that carries no `software`.
//! 3. **A failure escalates**: `failures += 1`, `most_recent_attempt = now`, and
//!    **`failures > 5` marks it dormant with `start_trying_again = now + 5 days`**,
//!    **`failures > 12` marks it gone for ever** (`maintenance.py:598-624`). Those
//!    thresholds are what the send queue's retry policy already consults.
//! 4. **Liability** — for an instance that is still online and reports itself as
//!    `lemmy`, `piefed` or `pylova`, GET `<scheme>://<domain>/api/v3/site` and set
//!    `liability` from the site's own registration policy:
//!
//!    ```text
//!    liability = registration_mode == 'Open'
//!                && captcha_enabled is false
//!                && require_email_verification is false
//!    ```
//!
//!    (`maintenance.py:675-677` — "open registration with no captcha makes them a
//!    source of problems"). Only those three software families reach this step, which
//!    is why `liability` is *not* a general property of every instance and Mastodon
//!    rows keep whatever they had.
//!
//! # What was deliberately not ported, and why
//!
//! * The same `/api/v3/site` response also refreshes **remote instance admin roles**
//!   and **custom emoji** (`maintenance.py:641-674`). Admin roles need an
//!   `instance_role` table, which this build does not have; emoji need the `emoji`
//!   table, which exists but has no reader here either. Porting either would write
//!   rows nothing consumes — the failure this module exists to fix — so both are
//!   **named as absent**, not approximated.
//! * Upstream's Lemmy special case (`maintenance.py:548-552`: a Lemmy ≥ 0.19.4 whose
//!   stored href ends in `nodeinfo/2.0.json` is re-discovered because that path went
//!   stale) is **not** carried. It is a workaround for Lemmy's own URL change, and
//!   this port has no field evidence that it matters; carrying it would be cargo
//!   cult. Recorded, not built.
//!
//! # One deliberate divergence, named
//!
//! Upstream hardcodes `https://`. This module takes the **scheme** as an argument so
//! the sweep can be pointed at a plain-HTTP fixture — without that seam the only way
//! to observe a single row's behaviour would be to own a real domain, which is not
//! testable and would have shipped exactly the kind of unverified code this round
//! exists to replace. `main.rs` passes `INSTANCE_FETCH_SCHEME`, defaulting to
//! `https`.

use crate::error::AppResult;
use serde_json::Value;
use sqlx::PgPool;

/// Upstream sends this on both requests (`maintenance.py:535`).
const ACCEPT: &str = "application/activity+json";

/// `get_request_instance` uses a client with a timeout; a health check that can hang
/// is worse than one that fails, because it holds the whole sweep.
const REQUEST_TIMEOUT_SECS: u64 = 10;

/// `failures > 5` → dormant (`maintenance.py:601`).
const DORMANT_AFTER: i32 = 5;
/// `failures > 12` → gone for ever (`maintenance.py:604`).
const GONE_AFTER: i32 = 12;
/// `start_trying_again = now + 5 days` (`maintenance.py:602`).
///
/// `i32` because `make_interval(days => …)` takes an `int`: binding this as `i64` is a
/// hard Postgres error (`function make_interval(days => bigint) does not exist`), which
/// only a live database says out loud.
const RETRY_AFTER_DAYS: i32 = 5;

/// The three nodeinfo `rel` values upstream accepts.
const NODEINFO_RELS: [&str; 4] = [
    "http://nodeinfo.diaspora.software/ns/schema/2.0",
    "https://nodeinfo.diaspora.software/ns/schema/2.0",
    "http://nodeinfo.diaspora.software/ns/schema/2.1",
    "https://nodeinfo.diaspora.software/ns/schema/2.1",
];

/// The software families whose `/api/v3/site` upstream reads (`maintenance.py:636`).
const SITE_VIEW_SOFTWARE: [&str; 3] = ["lemmy", "piefed", "pylova"];

/// Is this row *this* server?
///
/// Upstream excludes its own instance with `Instance.id != 1` (`maintenance.py:537`): pyfedi
/// creates its local row first, so it is always id 1. This port's local row comes from
/// `ensure_local_instance` and takes whatever the sequence gives it — measured on the
/// deployed instance, where three seeded remotes produced `4 considered`: the fourth was the
/// instance itself. Fetching yourself is usually harmless (it succeeds, refreshing your own
/// software/version) but it is not harmless when you cannot reach yourself, because the
/// failure would escalate to dormant and then gone-forever **for the local row** on the
/// strength of a request the selection was supposed to exclude. So: id 1, or our own domain.
///
/// A pure function rather than a SQL clause because the clause could not be tested — the
/// lane's local row *is* id 1, so no test there can tell the two rules apart (the mutation
/// gate said so: removing the domain clause left every test passing).
pub fn is_this_instance(id: i64, domain: &str, local_domain: &str) -> bool {
    id == 1 || domain.eq_ignore_ascii_case(local_domain)
}

#[derive(Debug, Default, serde::Serialize)]
pub struct InstanceHealth {
    /// Rows the sweep considered (online, remote).
    pub considered: i64,
    /// Rows whose nodeinfo href was discovered this pass.
    pub discovered: i64,
    /// Rows whose software/version were (re)read this pass.
    pub refreshed: i64,
    /// Rows that recorded a failure this pass.
    pub failed: i64,
    /// Rows whose `liability` was (re)decided this pass.
    pub liability: i64,
    /// Rows skipped because this site bans that domain.
    pub banned: i64,
    /// Rows skipped because they are this server's own row.
    pub skipped_self: i64,
}

/// A candidate row, as selected.
///
/// The href is coalesced in SQL rather than decoded as `Option`: `instance.software`,
/// `.nodeinfo_href`, `.failures`, `.dormant` and `.gone_forever` are all **nullable** in
/// this schema, and the first version of this query selected them raw. Against the test
/// database — which has rows from other tests and from hand-written SQL — that produced
/// `ColumnDecode { index: "software", source: UnexpectedNullError }` and the endpoint
/// answered 500 for every request, a failure no fixture-shaped test would have shown.
/// Nothing `Option`s here, so no path can panic on a NULL: absence is the empty string,
/// which is also what "no href yet" means to the discovery step.
#[derive(Debug, sqlx::FromRow)]
struct Candidate {
    id: i64,
    domain: String,
    nodeinfo_href: String,
}

/// The first accepted nodeinfo link in a `/.well-known/nodeinfo` body
/// (`maintenance.py:557-566`). Pure, so the rel set is testable without a server.
pub fn nodeinfo_link(discovery: &Value) -> Option<String> {
    discovery.get("links")?.as_array()?.iter().find_map(|link| {
        let rel = link.get("rel")?.as_str()?;
        if NODEINFO_RELS.contains(&rel) {
            link.get("href")?.as_str().map(|s| s.to_string())
        } else {
            None
        }
    })
}

/// `software.name` lowercased and both fields truncated to 50 characters
/// (`maintenance.py:588-589`).
///
/// Truncation is by **characters, not bytes**: upstream's `[:50]` counts characters
/// and a byte slice here would panic on the first non-ASCII instance name.
pub fn nodeinfo_software(nodeinfo: &Value) -> Option<(String, String)> {
    let software = nodeinfo.get("software")?;
    let name = software.get("name")?.as_str()?;
    let version = software.get("version").and_then(|v| v.as_str()).unwrap_or("");
    Some((truncate50(&name.to_lowercase()), truncate50(version)))
}

fn truncate50(s: &str) -> String {
    s.chars().take(50).collect()
}

/// Upstream's liability rule (`maintenance.py:675-677`): open registration, no
/// captcha, no email verification.
///
/// A field that is **absent** is not `false` to a Python `is False` check but *is*
/// false to a missing-key read in Rust, and the two only differ on a malformed
/// payload. Upstream's response always carries all three, so the strict reading is the
/// faithful one; a missing field declines to call an instance a liability.
pub fn is_liability(local_site: &Value) -> bool {
    let open = local_site.get("registration_mode").and_then(|v| v.as_str()) == Some("Open");
    let no_captcha = local_site.get("captcha_enabled").and_then(|v| v.as_bool()) == Some(false);
    let no_email = local_site
        .get("require_email_verification")
        .and_then(|v| v.as_bool())
        == Some(false);
    open && no_captcha && no_email
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// GET a JSON document, or `None` for anything that is not a 200 with a JSON body.
/// The caller does not distinguish "no such host" from "500" from "not JSON":
/// upstream treats all of them as one failure (`maintenance.py:571-577`).
async fn get_json(client: &reqwest::Client, url: &str) -> Option<Value> {
    let response = client.get(url).header("Accept", ACCEPT).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<Value>().await.ok()
}

/// Record one failure and apply upstream's escalation.
///
/// Every column is coalesced on the way in as well as on the way out: `failures` can be
/// NULL in this schema, and `NULL + 1 > 5` is NULL, which would have written NULL into
/// `dormant` instead of a decision.
async fn record_failure(pool: &PgPool, id: i64) -> AppResult<()> {
    sqlx::query(
        r#"
        UPDATE instance SET
            failures = COALESCE(failures, 0) + 1,
            most_recent_attempt = NOW(),
            dormant = COALESCE(dormant, FALSE) OR (COALESCE(failures, 0) + 1) > $2,
            start_trying_again = CASE
                WHEN (COALESCE(failures, 0) + 1) > $2 THEN NOW() + make_interval(days => $3)
                ELSE start_trying_again END,
            gone_forever = COALESCE(gone_forever, FALSE) OR (COALESCE(failures, 0) + 1) > $4,
            updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(DORMANT_AFTER)
    .bind(RETRY_AFTER_DAYS)
    .bind(GONE_AFTER)
    .execute(pool)
    .await?;
    Ok(())
}

/// A reachable instance is a healthy one: upstream clears all three fields on both
/// successes (`maintenance.py:564-566` and `:590-592`).
async fn record_success(pool: &PgPool, id: i64) -> AppResult<()> {
    sqlx::query(
        r#"
        UPDATE instance SET
            failures = 0, dormant = FALSE, gone_forever = FALSE, updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// The sweep. `scheme` is `https` in production and `http` only for the tests.
pub async fn monitor_healthy_instances(pool: &PgPool, scheme: &str) -> AppResult<InstanceHealth> {
    let mut outcome = InstanceHealth::default();

    // upstream's selection (`maintenance.py:537-540`), with one addition.
    //
    // Upstream excludes `Instance.id != 1`, which is how it knows its own row: pyfedi
    // creates the local instance first, so it is always id 1. This port's local row comes
    // from `ensure_local_instance` and takes whatever the sequence gives it, so id 1 alone
    // is not a reliable way to recognise ourselves. The SQL keeps upstream's `id <> 1` and
    // the loop asks `is_this_instance` for the rest (see its docs for the measurement).
    let local_domain = crate::config::stored_domain();
    let candidates = sqlx::query_as::<_, Candidate>(
        r#"
        SELECT i.id, i.domain,
               COALESCE(i.nodeinfo_href, '') AS nodeinfo_href
        FROM instance i
        WHERE COALESCE(i.gone_forever, FALSE) = FALSE
          AND COALESCE(i.dormant, FALSE) = FALSE
          AND i.id <> 1
        ORDER BY i.id
        "#,
    )
    .fetch_all(pool)
    .await?;

    let client = client();

    for candidate in candidates {
        if is_this_instance(candidate.id, &candidate.domain, &local_domain) {
            outcome.skipped_self += 1;
            continue;
        }
        // `instance_banned(domain)`, and flipboard.com, are skipped before anything
        // else (`maintenance.py:542-545`).
        let banned = domain_is_banned(pool, &candidate.domain).await?;
        if banned || candidate.domain == "flipboard.com" {
            outcome.banned += 1;
            continue;
        }
        outcome.considered += 1;

        // 1. discovery, when the row has no href yet
        let mut href = candidate.nodeinfo_href.clone();
        if href.is_empty() {
            let url = format!("{scheme}://{}/.well-known/nodeinfo", candidate.domain);
            match get_json(&client, &url).await {
                Some(body) => match nodeinfo_link(&body) {
                    Some(found) => {
                        sqlx::query(
                            "UPDATE instance SET nodeinfo_href = $2, updated_at = NOW() WHERE id = $1",
                        )
                        .bind(candidate.id)
                        .bind(&found)
                        .execute(pool)
                        .await?;
                        record_success(pool, candidate.id).await?;
                        href = found;
                        outcome.discovered += 1;
                    }
                    None => {
                        record_failure(pool, candidate.id).await?;
                        outcome.failed += 1;
                        continue;
                    }
                },
                None => {
                    record_failure(pool, candidate.id).await?;
                    outcome.failed += 1;
                    continue;
                }
            }
        }

        // 2. nodeinfo itself
        let nodeinfo = get_json(&client, &href).await;
        let software = nodeinfo.as_ref().and_then(nodeinfo_software);
        match software {
            Some((name, version)) => {
                sqlx::query(
                    "UPDATE instance SET software = $2, version = $3, updated_at = NOW() WHERE id = $1",
                )
                .bind(candidate.id)
                .bind(&name)
                .bind(&version)
                .execute(pool)
                .await?;
                record_success(pool, candidate.id).await?;
                outcome.refreshed += 1;
                // 4. liability, for the three families that answer /api/v3/site
                if SITE_VIEW_SOFTWARE.contains(&name.as_str()) {
                    let site_url = format!("{scheme}://{}/api/v3/site", candidate.domain);
                    if let Some(site) = get_json(&client, &site_url).await {
                        if let Some(local_site) = site.get("site_view").and_then(|v| v.get("local_site"))
                        {
                            let liability = is_liability(local_site);
                            sqlx::query("UPDATE instance SET liability = $2, updated_at = NOW() WHERE id = $1")
                                .bind(candidate.id)
                                .bind(liability)
                                .execute(pool)
                                .await?;
                            outcome.liability += 1;
                        }
                    }
                }
            }
            None => {
                // upstream clears the href as well, so the next pass rediscovers it
                // (`maintenance.py:596-598`)
                sqlx::query("UPDATE instance SET nodeinfo_href = '', updated_at = NOW() WHERE id = $1")
                    .bind(candidate.id)
                    .execute(pool)
                    .await?;
                record_failure(pool, candidate.id).await?;
                outcome.failed += 1;
            }
        }
    }

    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

#[test]
    fn our_own_row_is_recognised_by_id_or_by_domain() {
        // upstream's rule: the local row is id 1 (`maintenance.py:537`)
        assert!(is_this_instance(1, "anything.example", "localhost"));
        // and this port's, where the local row is whatever the sequence gave it
        assert!(is_this_instance(42, "localhost", "localhost"));
        assert!(
            is_this_instance(42, "LOCALHOST", "localhost"),
            "the comparison is case-insensitive: domains are, and the deployed config is lowercase"
        );
        // a remote instance that merely shares a prefix or a suffix is not us
        assert!(!is_this_instance(42, "localhost.evil.example", "localhost"));
        assert!(!is_this_instance(42, "notlocalhost", "localhost"));
        assert!(!is_this_instance(42, "lemmy.world", "localhost"));
    }

    #[test]
    fn the_first_accepted_nodeinfo_rel_wins_and_others_are_ignored() {
        let body = json!({"links": [
            {"rel": "https://example.invalid/about", "href": "https://a/1"},
            {"rel": "http://nodeinfo.diaspora.software/ns/schema/2.1", "href": "https://b/2.1"},
            {"rel": "https://nodeinfo.diaspora.software/ns/schema/2.0", "href": "https://c/2.0"}
        ]});
        assert_eq!(nodeinfo_link(&body).as_deref(), Some("https://b/2.1"));
        assert_eq!(nodeinfo_link(&json!({"links": []})), None);
        assert_eq!(nodeinfo_link(&json!({})), None);
        // a 2.1 link with no href is not a discovery
        assert_eq!(
            nodeinfo_link(&json!({"links": [{"rel": "http://nodeinfo.diaspora.software/ns/schema/2.1"}]})),
            None
        );
    }

    #[test]
    fn software_is_lowercased_and_truncated_by_characters() {
        let (name, version) =
            nodeinfo_software(&json!({"software": {"name": "PieFed", "version": "1.8.4"}})).unwrap();
        assert_eq!(name, "piefed");
        assert_eq!(version, "1.8.4");

        // 60 characters of multi-byte text: a byte slice would panic here, which is
        // exactly the trap this pins (upstream's `[:50]` counts characters)
        let long: String = "é".repeat(60);
        let (name, _) = nodeinfo_software(&json!({"software": {"name": long, "version": "x"}})).unwrap();
        assert_eq!(name.chars().count(), 50);

        // a missing version is empty, not absent: the column is NOT NULL
        let (_, version) = nodeinfo_software(&json!({"software": {"name": "lemmy"}})).unwrap();
        assert_eq!(version, "");
        assert_eq!(nodeinfo_software(&json!({"version": "2.1"})), None);
    }

    #[test]
    fn liability_is_open_registration_with_no_controls_at_all() {
        let site = |mode: &str, captcha: bool, email: bool| {
            json!({
                "registration_mode": mode,
                "captcha_enabled": captcha,
                "require_email_verification": email
            })
        };
        assert!(is_liability(&site("Open", false, false)));
        assert!(!is_liability(&site("Open", true, false)), "a captcha is a control");
        assert!(!is_liability(&site("Open", false, true)), "email verification is a control");
        assert!(!is_liability(&site("Closed", false, false)));
        assert!(!is_liability(&site("Approval", false, false)));
        // a payload missing the fields declines to call anyone a liability
        assert!(!is_liability(&json!({"registration_mode": "Open"})));
    }
}

/// Is this domain on the site's ban list? Case-insensitive, as upstream's `instance_banned` is.
///
/// Lives here because this module is compiled by BOTH the library and the binary, and the
/// ActivityPub inbox needs the same answer the sweep does: upstream refuses to act on a vote
/// from a banned instance (`app/activitypub/routes.py:2350`), so without one definition a
/// defederated instance could still move a score.
pub(crate) async fn domain_is_banned(pool: &PgPool, domain: &str) -> AppResult<bool> {
    let banned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM banned_instances WHERE lower(domain) = lower($1))",
    )
    .bind(domain)
    .fetch_one(pool)
    .await?;
    Ok(banned)
}

/// The same question for an instance row a caller already holds a reference to.
///
/// Takes an `Option` because a remote actor's `instance_id` is nullable in this schema, and
/// "no instance on record" is not "banned" — refusing those votes would be a rule nobody wrote.
pub(crate) async fn instance_is_banned(pool: &PgPool, instance_id: Option<i64>) -> AppResult<bool> {
    let Some(instance_id) = instance_id else {
        return Ok(false);
    };
    let domain: Option<String> = sqlx::query_scalar("SELECT domain FROM instance WHERE id = $1")
        .bind(instance_id)
        .fetch_optional(pool)
        .await?;
    match domain {
        Some(d) => domain_is_banned(pool, &d).await,
        None => Ok(false),
    }
}
