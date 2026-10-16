//! This instance's own row in `instance`, and what depends on it.
//!
//! pyfedi creates it at init and this port did not, so a fresh database had
//! **zero** instance rows. Nothing reported an error, because a missing row is
//! indistinguishable from an unconfigured one — which is what made this worth a
//! test rather than a note: the site-wide posting warning had nowhere to live,
//! resolving the local instance by domain matched nothing, and both
//! "federated instances" lists guessed which row was local by `id = 1`.
//!
//! The community-level propagation of that warning (community override, then the
//! instance's, in pyfedi order, on both surfaces) is pinned in
//! `posting_warning_tests`; this file pins the row itself.

use serde_json::Value;
use sqlx::PgPool;
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").unwrap_or_else(|_| {
        panic!(
            "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
             PIEFED_TEST_URL=http://localhost:8099. There is no default on purpose: \
             the binary defaults to port 8006, which an unrelated service holds on \
             the build host."
        )
    })
}

/// The identity the row is keyed by. The same rule `config::stored_domain` uses,
/// written out here so the test and the server agree without the test importing
/// server internals: an empty `DOMAIN` is an unset `DOMAIN`.
fn local_domain() -> String {
    std::env::var("DOMAIN")
        .ok()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

/// The test database. Required, like `PIEFED_TEST_URL` and for the same reason.
///
/// The fallback here used to be `postgres://piefed@localhost:5432/piefed` — the
/// **deployed** instance's own URL. The integration targets register users,
/// create communities and post, so on any host whose Postgres trusts local
/// connections a run without this variable set would have written test data into
/// the live database. It failed loudly on the deployment only because that role
/// needs a password (`28P01 password authentication failed`) — the failure was
/// the accident that protected production, not a guarantee.
fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        panic!(
            "DATABASE_URL must point at a throwaway database, not the deployed one: \
             the integration tests write. There is no default on purpose — the previous \
             fallback was the deployed instance's URL, so a run on the deployment host \
             without this set would have written test users and communities into the live \
             database. Use e.g. postgres://piefed@127.0.0.1:5455/piefed_test"
        )
    })
}

async fn pool() -> PgPool {
    let url = database_url();
    PgPool::connect(&url).await.expect("db connect")
}

fn unique(suffix: &str) -> String {
    // The clock alone is not enough: two threads can read the same tick under a coarse clock,
    // and a duplicate name is a 500 from the unique index rather than a test failure you can
    // read (observed as `community_name_key`, "Database error"). The counter makes uniqueness
    // within this process a property of the code rather than of the clock's resolution.
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{}_{}_{:x}_{}",
        suffix,
        std::process::id(),
        ts as u64,
        N.fetch_add(1, Ordering::Relaxed)
    )
}

async fn get_json(path: &str) -> Value {
    let url = format!("{}{}", base_url(), path);
    reqwest::Client::new()
        .get(&url)
        .send()
        .await
        .unwrap_or_else(|e| panic!("GET {url} failed: {e}"))
        .json()
        .await
        .unwrap_or_else(|e| panic!("GET {url} was not JSON: {e}"))
}

/// Every `domain` value anywhere in a payload. The lists nest their rows, and
/// these assertions are about which domains appear — so collect the field
/// wherever it is rather than guessing the shape.
fn domains_in(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                if k == "domain" {
                    if let Some(d) = val.as_str() {
                        out.push(d.to_string());
                    }
                }
                domains_in(val, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|i| domains_in(i, out)),
        _ => {}
    }
}

#[tokio::test]
async fn a_running_instance_has_its_own_row() {
    let pool = pool().await;
    let domain = local_domain();

    let row: Option<(i64, Option<String>)> =
        sqlx::query_as("SELECT id, software FROM instance WHERE domain = $1")
            .bind(&domain)
            .fetch_optional(&pool)
            .await
            .expect("query failed");

    let (id, software) = row.unwrap_or_else(|| {
        panic!(
            "no `instance` row for this server's own domain ({domain}). pyfedi creates one \
             at init; without it the site-wide posting warning has nowhere to live and both \
             federated-instance lists have to guess which row is local."
        )
    });

    assert!(
        id > 0,
        "the local instance row must have a real id, got {id}"
    );
    assert_eq!(
        software.as_deref(),
        Some("piefed-rs"),
        "the local row should name this software, so instance lists do not show it as \
         'unknown'"
    );
}

#[tokio::test]
async fn the_local_instance_is_not_listed_as_a_federated_one() {
    let pool = pool().await;
    let domain = local_domain();
    let remote = format!("{}.example", unique("remoteinst"));

    // A genuinely remote instance, so that "the local one is absent" is not a
    // statement about an empty list.
    sqlx::query(
        "INSERT INTO instance (domain, software) VALUES ($1, 'mastodon') \
         ON CONFLICT (domain) DO NOTHING",
    )
    .bind(&remote)
    .execute(&pool)
    .await
    .expect("insert remote instance");

    let mut results = Vec::new();
    for path in [
        "/api/alpha/federated_instances",
        "/api/v3/federated_instances",
    ] {
        let body = get_json(path).await;
        let mut domains = Vec::new();
        domains_in(&body, &mut domains);
        results.push((path, body, domains));
    }

    // Clean up before asserting, so a failure here cannot leave a fake remote
    // instance behind for another test file to trip over.
    let _ = sqlx::query("DELETE FROM instance WHERE domain = $1")
        .bind(&remote)
        .execute(&pool)
        .await;

    for (path, body, domains) in results {
        assert!(
            domains.iter().any(|d| d == &remote),
            "{path} must list a real remote instance ({remote}); it listed {domains:?}: {body}"
        );
        assert!(
            !domains.iter().any(|d| d == &domain),
            "{path} listed this instance ({domain}) as a federated one. 'Local' is the \
             configured domain, not `id = 1` — the id is only 1 until something else \
             inserts a row first. Full payload: {body}"
        );
    }
}

#[tokio::test]
async fn the_site_wide_posting_warning_is_readable_from_that_row() {
    let pool = pool().await;
    let domain = local_domain();

    let original: String =
        sqlx::query_scalar("SELECT COALESCE(posting_warning, '') FROM instance WHERE domain = $1")
            .bind(&domain)
            .fetch_one(&pool)
            .await
            .unwrap_or_else(|e| {
                panic!(
                    "could not read this instance's own row ({domain}): {e}. The row is what \
                     gives the site-wide posting warning somewhere to live."
                )
            });

    let marker = format!("site policy {}", unique("marker"));
    sqlx::query("UPDATE instance SET posting_warning = $1 WHERE domain = $2")
        .bind(&marker)
        .bind(&domain)
        .execute(&pool)
        .await
        .expect("set the warning");

    let body = get_json("/api/alpha/site").await;

    // Restore before asserting: this row is shared with every other test in the
    // run, and a failing assertion must not leave a warning on the instance.
    sqlx::query("UPDATE instance SET posting_warning = $1 WHERE domain = $2")
        .bind(&original)
        .bind(&domain)
        .execute(&pool)
        .await
        .expect("restore the warning");

    // The site payload nests it under `site`; assert the object is there first, so
    // a payload that stops carrying a `site` key cannot pass this vacuously.
    let site = body
        .get("site")
        .unwrap_or_else(|| panic!("the site payload has no `site` object: {body}"));
    assert_eq!(
        site["posting_warning"].as_str(),
        Some(marker.as_str()),
        "the site payload must carry the warning stored on this instance's own row — \
         otherwise the setting is unreadable on the instance that owns it: {body}"
    );
}
