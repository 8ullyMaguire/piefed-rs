//! Instance health — the sweep that gives `instance.failures`, `.dormant`,
//! `.gone_forever` and `.liability` their writer.
//!
//! # What each test proves, and what it does not
//!
//! | test | proves | does not prove |
//! |---|---|---|
//! | `discovery_records_the_href_and_the_software` | a real HTTP round trip to a fixture instance fills `nodeinfo_href`, `software` and `version` | that a specific real implementation serves the shape the fixture serves |
//! | `a_500_on_nodeinfo_clears_the_href_and_counts_a_failure` | upstream's ≥300 rule: href cleared so the next pass rediscovers, `failures` incremented | that a real instance's 500 means the same thing |
//! | `five_failures_marks_it_dormant_and_sets_the_retry` | `failures > 5` → `dormant` + `start_trying_again ≈ now + 5 days` | that five is the right threshold — it is upstream's (`maintenance.py:601`) |
//! | `twelve_failures_marks_it_gone_for_ever` | `failures > 12` → `gone_forever` | anything about what other code does with `gone_forever` |
//! | `a_reachable_instance_clears_its_failures_and_dormancy` | success resets all three health fields | that a recovered instance's queue resumes — the send queue's own test owns that |
//! | `liability_follows_the_remotes_own_registration_policy` | all four registration shapes against a real `/api/v3/site` body | that the remote's self-report is true |
//! | `the_local_instance_and_the_dormant_ones_are_never_considered` | upstream's selection rule (`id != 1`, `NOT dormant`, `NOT gone_forever`) | nothing about instances arriving later |
//! | `a_banned_domain_is_skipped_entirely` | `instance_banned(domain)` is honoured before any request | that the ban list is used anywhere else |
//! | `the_admin_list_can_filter_by_liability` | the reader exists: `?liability=true` returns exactly the flagged rows | that an operator will look |
//!
//! Every test drives the **admin endpoint**, not the library, because this crate
//! deliberately does not depend on the backend lib — the same choice
//! `t0_outbound_delivery_tests.rs` makes. The endpoint is the function the ticker
//! runs, so what is exercised here is what production runs on an interval.

use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL")
        .expect("the lane exports PIEFED_TEST_URL (scripts/test-lane.sh)")
}

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL")
        .expect("the lane exports DATABASE_URL (scripts/test-lane.sh)");
    PgPool::connect(&url).await.expect("connect to the lane's postgres")
}

fn unique(suffix: &str) -> String {
    // The clock alone is not enough: two threads can read the same tick under a coarse clock,
    // and a duplicate name is a 500 from the unique index rather than a readable test failure
    // (observed as `community_name_key`, "Database error"). The counter makes uniqueness within
    // this process a property of the code rather than of the clock's resolution.
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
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

async fn register_login(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let reg: Value = client
        .post(format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
            "password": "pass123456"
        }))
        .send()
        .await
        .expect("register failed")
        .json()
        .await
        .expect("register non-JSON");
    let user_id = reg["user_id"]
        .as_i64()
        .or_else(|| reg["user_id"].as_str().and_then(|s| s.parse().ok()))
        .expect("register returned a user_id")
        .to_string();
    let login: Value = client
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": &username, "password": "pass123456"}))
        .send()
        .await
        .expect("login failed")
        .json()
        .await
        .expect("login non-JSON");
    let token = login["token"]
        .as_str()
        .expect("login returned a token")
        .to_string();
    (user_id, token)
}

/// The only endpoint that grants a role is admin-gated and a fresh instance has no
/// administrator, so a test with admin needs the write `reply_collapse_tests` uses.
async fn make_instance_admin(pool: &PgPool, user_id: &str) {
    sqlx::query(
        "INSERT INTO role (name) SELECT 'admin' WHERE NOT EXISTS (SELECT 1 FROM role WHERE LOWER(name) = 'admin')",
    )
    .execute(pool)
    .await
    .expect("find-or-create the admin role");
    sqlx::query(
        "INSERT INTO user_role (user_id, role_id)
         SELECT $1::bigint, r.id FROM role r WHERE LOWER(r.name) = 'admin' ON CONFLICT DO NOTHING",
    )
    .bind(user_id.parse::<i64>().unwrap())
    .execute(pool)
    .await
    .expect("grant the admin role");
}

// ── the fixture: a remote instance that answers nodeinfo and /api/v3/site ──────

#[derive(Clone)]
enum Mode {
    /// A healthy instance: discovery links, nodeinfo software, and a site policy.
    Healthy {
        software: String,
        version: String,
        registration_mode: &'static str,
        captcha: bool,
        email_verification: bool,
    },
    /// Every path answers this status.
    Status(u16),
    /// Discovery answers, but with no accepted `rel`.
    NoLink,
    /// Discovery answers, nodeinfo answers 200 but carries no `software`.
    NoSoftware,
    /// Lemmy-family instance with usage counts, an admin actor and custom emoji.
    Rich,
}

struct Fixture {
    port: u16,
    mode: Arc<Mutex<Mode>>,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    fn domain(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
    fn set(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }
    fn paths(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
    fn count(&self, needle: &str) -> usize {
        self.paths().iter().filter(|p| p.contains(needle)).count()
    }

    async fn start() -> Fixture {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind the fixture");
        let port = listener.local_addr().unwrap().port();
        let mode = Arc::new(Mutex::new(Mode::Status(500)));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (m, s) = (mode.clone(), seen.clone());
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = match listener.accept().await {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("fixture: accept failed, still listening: {e}");
                        continue;
                    }
                };
                let (m, s) = (m.clone(), s.clone());
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    let path = head
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    s.lock().unwrap().push(path.clone());

                    let mode = m.lock().unwrap().clone();
                    let (status, body) = match mode {
                        Mode::Status(code) => (code, "{}".to_string()),
                        Mode::NoLink => (
                            200,
                            json!({"links": [{"rel": "https://example.invalid/other", "href": "https://x/1"}]})
                                .to_string(),
                        ),
                        Mode::NoSoftware => (200, json!({"version": "2.1"}).to_string()),
                        Mode::Healthy {
                            software,
                            version,
                            registration_mode,
                            captcha,
                            email_verification,
                        } => {
                            if path.starts_with("/.well-known/nodeinfo") {
                                (
                                    200,
                                    json!({"links": [{
                                        "rel": "http://nodeinfo.diaspora.software/ns/schema/2.1",
                                        "href": format!("http://127.0.0.1:{}{}", port, "/nodeinfo/2.1")
                                    }]})
                                    .to_string(),
                                )
                            } else if path.starts_with("/nodeinfo") {
                                (
                                    200,
                                    json!({
                                        "version": "2.1",
                                        "software": {"name": software, "version": version},
                                        "usage": {"users": {"activeMonth": 7, "activeHalfyear": 42}}
                                    })
                                    .to_string(),
                                )
                            } else if path.starts_with("/api/v3/site") {
                                (
                                    200,
                                    json!({
                                        "site_view": {"local_site": {
                                            "registration_mode": registration_mode,
                                            "captcha_enabled": captcha,
                                            "require_email_verification": email_verification
                                        }},
                                        "admins": [],
                                        "custom_emojis": []
                                    })
                                    .to_string(),
                                )
                            } else {
                                (404, "{}".to_string())
                            }
                        },
                        Mode::Rich => {
                            if path.starts_with("/.well-known/nodeinfo") {
                                (
                                    200,
                                    json!({"links": [{
                                        "rel": "http://nodeinfo.diaspora.software/ns/schema/2.1",
                                        "href": format!("http://127.0.0.1:{}{}", port, "/nodeinfo/2.1")
                                    }]})
                                    .to_string(),
                                )
                            } else if path.starts_with("/nodeinfo") {
                                (
                                    200,
                                    json!({
                                        "version": "2.1",
                                        "software": {"name": "lemmy", "version": "0.19.5"},
                                        "usage": {"users": {"activeMonth": 7, "activeHalfyear": 42}}
                                    })
                                    .to_string(),
                                )
                            } else if path.starts_with("/api/v3/site") {
                                (
                                    200,
                                    json!({
                                        "site_view": {"local_site": {
                                            "registration_mode": "Open",
                                            "captcha_enabled": false,
                                            "require_email_verification": false
                                        }},
                                        "admins": [{"person": {
                                            "actor_id": format!("http://127.0.0.1:{}/u/remote_admin", port)
                                        }}],
                                        "custom_emojis": [{
                                            "custom_emoji": {
                                                "shortcode": "party",
                                                "image_url": "https://example.com/party.png",
                                                "category": "Cats"
                                            },
                                            "keywords": [{"keyword": "par"}, {"keyword": "celebrate"}]
                                        }]
                                    })
                                    .to_string(),
                                )
                            } else if path == "/u/remote_admin" {
                                (
                                    200,
                                    json!({
                                        "id": format!("http://127.0.0.1:{}/u/remote_admin", port),
                                        "type": "Person",
                                        "preferredUsername": "remote_admin",
                                        "name": "Remote Admin",
                                        "inbox": format!("http://127.0.0.1:{}/inbox", port)
                                    })
                                    .to_string(),
                                )
                            } else if path == "/redirect-actor" {
                                (302, String::new())
                            } else {
                                (404, "{}".to_string())
                            }
                        }
                    };
                    let extra = if status == 302 {
                        format!("Location: http://127.0.0.1:{port}/u/remote_admin\r\n")
                    } else {
                        String::new()
                    };
                    let response = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(), body
                    );
                    let _ = sock.write_all(response.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });
        Fixture { port, mode, seen }
    }
}

/// Insert an instance row the way the sweep expects to find one.
struct Seeded {
    id: i64,
}

async fn seed_instance(
    pool: &PgPool,
    domain: &str,
    software: &str,
    nodeinfo_href: &str,
    failures: i32,
    dormant: bool,
    gone_forever: bool,
) -> Seeded {
    // Only `domain` is NOT NULL without a default in this port's schema, so the seed
    // supplies exactly the fields the tests read and lets the rest default. Listing
    // upstream's full column set (as this first did) fails on `federated`, which this
    // port does not have — and a seed that mirrors a schema it does not own is a test
    // that breaks for reasons unrelated to what it tests.
    let id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO instance
            (domain, software, version, nodeinfo_href, failures, dormant, gone_forever, liability)
        VALUES ($1, $2, $3, $4, $5, $6, $7, FALSE)
        RETURNING id
        "#,
    )
    .bind(domain) // $1
    .bind(software) // $2
    .bind("") // $3 — version is never seeded: the sweep is what writes it
    .bind(nodeinfo_href) // $4
    .bind(failures) // $5
    .bind(dormant) // $6
    .bind(gone_forever) // $7
    .fetch_one(pool)
    .await
    .expect("seed an instance row");
    Seeded { id }
}

/// The seven fields every test asserts on. `start_trying_again` is read separately as
/// epoch seconds: this crate's sqlx has no `chrono` feature, so a `DateTime<Utc>` cannot
/// be decoded here — and the interval is what the test actually cares about.
type HealthRow = (String, String, String, i32, bool, bool, bool);

async fn row(pool: &PgPool, id: i64) -> HealthRow {
    sqlx::query_as::<_, HealthRow>(
        "SELECT software, version, nodeinfo_href, failures, dormant, gone_forever, liability FROM instance WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("the row still exists")
}

/// `start_trying_again` as seconds from now, so the 5-day retry can be asserted with a
/// tolerance instead of a decoded timestamp.
async fn retry_seconds_from_now(pool: &PgPool, id: i64) -> f64 {
    sqlx::query_scalar::<_, f64>(
        "SELECT EXTRACT(EPOCH FROM (start_trying_again - NOW()))::double precision FROM instance WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("start_trying_again is readable")
}

/// The suite's own serialization.
///
/// Every test here goes through the admin sweep, and the sweep visits *every* candidate row in
/// the database, not just this test's. Run two of these tests at once and each one's fixture
/// instance is fetched by the other's sweep, so its failure counter moves for a reason the test
/// did not cause. `clean_previous_rows` is global in the same way and runs once per process: a
/// test that seeded its row before that first call loses it. The lane has always run this target
/// with `--test-threads=1`; this makes the requirement the code's rather than the caller's.
async fn suite_guard() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    LOCK.lock().await
}

async fn run_sweep(client: &reqwest::Client, token: &str) -> Value {
    let resp = client
        .post(format!("{}/api/admin/instances/health", base_url()))
        .bearer_auth(token)
        .send()
        .await
        .expect("sweep request failed");
    assert_eq!(resp.status(), 200, "the sweep endpoint answers 200");
    resp.json().await.expect("sweep non-JSON")
}

/// Rows this suite creates carry a domain it owns: a loopback fixture port, or a
/// `*.invalid` name. A run that panics before its cleanup leaves one behind, and a
/// leftover row is not inert — the sweep visits every candidate row in the database, so
/// a stale row whose `domain` is a port the next run's fixture happens to bind adds a
/// request to that fixture's counter (which is exactly how the "never fetched" assertion
/// in `discovery_without_an_accepted_rel_is_a_failure` failed once). Cleaning up *before*
/// the suite runs, once per process, is what makes a failed run self-healing instead of
/// self-poisoning.
async fn clean_previous_rows(pool: &PgPool) {
    sqlx::query("DELETE FROM instance WHERE domain LIKE '127.0.0.1:%'")
        .execute(pool)
        .await
        .expect("remove rows left by an earlier, interrupted run");
    // Remote fixture users keep their `user_name` (`uremote_admin`) after their
    // loopback instance row is deleted (instance_id is SET NULL); a later fixture
    // on a new port would then collide on the unique user_name during upsert.
    sqlx::query(
        "DELETE FROM \"user\" WHERE ap_profile_id LIKE 'http://127.0.0.1:%' \
         OR ap_profile_id LIKE 'http://localhost:%'",
    )
    .execute(pool)
    .await
    .expect("remove remote fixture actors left by an earlier run");
}

async fn admin_ctx() -> (reqwest::Client, PgPool, String) {
    static CLEANED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    let client = reqwest::Client::new();
    let pool = pool().await;
    CLEANED
        .get_or_init(|| async { clean_previous_rows(&pool).await })
        .await;
    let (user_id, token) = register_login(&client, "insthealth").await;
    make_instance_admin(&pool, &user_id).await;
    (client, pool, token)
}

#[tokio::test]
async fn discovery_records_the_href_and_the_software() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::Healthy {
        software: "PieFed".to_string(), // uppercase on purpose: upstream lowercases
        version: "1.2.3".to_string(),
        registration_mode: "Closed",
        captcha: true,
        email_verification: true,
    });
    let (client, pool, token) = admin_ctx().await;
    let seeded = seed_instance(&pool, &fixture.domain(), "", "", 0, false, false).await;

    run_sweep(&client, &token).await;

    let (software, version, href, failures, dormant, gone, _) = row(&pool, seeded.id).await;
    assert_eq!(software, "piefed", "software is lowercased from the nodeinfo body");
    assert_eq!(version, "1.2.3");
    assert!(href.ends_with("/nodeinfo/2.1"), "the discovered href was recorded: {href}");
    assert_eq!(failures, 0);
    assert!(!dormant && !gone);
    assert!(fixture.count("/.well-known/nodeinfo") >= 1, "discovery was actually requested");
    assert!(fixture.count("/nodeinfo/2.1") >= 1, "the nodeinfo href was actually fetched");

    sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
}

#[tokio::test]
async fn a_500_on_nodeinfo_clears_the_href_and_counts_a_failure() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::Status(500));
    let (client, pool, token) = admin_ctx().await;
    let href = format!("http://{}/nodeinfo/2.1", fixture.domain());
    let seeded = seed_instance(&pool, &fixture.domain(), "piefed", &href, 0, false, false).await;

    run_sweep(&client, &token).await;

    let (_, _, href_after, failures, dormant, gone, _) = row(&pool, seeded.id).await;
    assert_eq!(failures, 1, "a non-2xx nodeinfo is one failure");
    assert_eq!(href_after, "", "the href is cleared so the next pass rediscovers it");
    assert!(!dormant && !gone, "one failure is not enough to shelve an instance");

    sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
}

#[tokio::test]
async fn five_failures_marks_it_dormant_and_sets_the_retry() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::Status(503));
    let (client, pool, token) = admin_ctx().await;
    // 5 → the failure that follows makes it 6, and upstream's rule is `> 5`
    let href = format!("http://{}/nodeinfo/2.1", fixture.domain());
    let seeded = seed_instance(&pool, &fixture.domain(), "piefed", &href, 5, false, false).await;

    run_sweep(&client, &token).await;

    let (_, _, _, failures, dormant, gone, _) = row(&pool, seeded.id).await;
    assert_eq!(failures, 6);
    assert!(dormant, "failures > 5 marks it dormant");
    assert!(!gone, "6 is not yet gone for ever");
    let days = retry_seconds_from_now(&pool, seeded.id).await / 86_400.0;
    assert!(
        (4.9..5.1).contains(&days),
        "start_trying_again is now + 5 days (upstream `maintenance.py:602`), got {days} days"
    );

    sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
}

#[tokio::test]
async fn twelve_failures_marks_it_gone_for_ever() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::Status(500));
    let (client, pool, token) = admin_ctx().await;
    let href = format!("http://{}/nodeinfo/2.1", fixture.domain());
    let seeded = seed_instance(&pool, &fixture.domain(), "piefed", &href, 12, false, false).await;

    run_sweep(&client, &token).await;

    let (_, _, _, failures, dormant, gone, _) = row(&pool, seeded.id).await;
    assert_eq!(failures, 13);
    assert!(dormant && gone, "failures > 12 marks it gone for ever");

    sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
}

#[tokio::test]
async fn a_reachable_instance_clears_its_failures_and_dormancy() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::Healthy {
        software: "lemmy".to_string(),
        version: "0.19.5".to_string(),
        registration_mode: "Closed",
        captcha: true,
        email_verification: true,
    });
    let (client, pool, token) = admin_ctx().await;
    // nine failures but not yet dormant: `dormant` rows are skipped by the selection,
    // so a row that has not crossed five is the only one a success can rescue
    let href = format!("http://{}/nodeinfo/2.1", fixture.domain());
    let seeded = seed_instance(&pool, &fixture.domain(), "lemmy", &href, 4, false, false).await;

    run_sweep(&client, &token).await;

    let (software, version, _, failures, dormant, gone, _) = row(&pool, seeded.id).await;
    assert_eq!(failures, 0, "a reachable instance is a healthy one");
    assert!(!dormant && !gone);
    assert_eq!(software, "lemmy");
    assert_eq!(version, "0.19.5");

    sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
}

#[tokio::test]
async fn liability_follows_the_remotes_own_registration_policy() {
    let _serial = suite_guard().await;
    let (client, pool, token) = admin_ctx().await;

    // upstream: Open && !captcha && !email_verification (`maintenance.py:675-677`)
    let cases: [(&str, bool, bool, bool); 4] = [
        ("Open", false, false, true),   // the one shape that is a liability
        ("Open", true, false, false),   // a captcha is a control
        ("Open", false, true, false),   // email verification is a control
        ("Closed", false, false, false) // closed registration is not a liability
    ];

    for (i, (mode, captcha, email, expected)) in cases.iter().enumerate() {
        let fixture = Fixture::start().await;
        fixture.set(Mode::Healthy {
            software: "piefed".to_string(),
            version: "1.0.0".to_string(),
            registration_mode: mode,
            captcha: *captcha,
            email_verification: *email,
        });
        let href = format!("http://{}/nodeinfo/2.1", fixture.domain());
        let seeded = seed_instance(&pool, &fixture.domain(), "piefed", &href, 0, false, false).await;

        run_sweep(&client, &token).await;

        let (_, _, _, _, _, _, liability) = row(&pool, seeded.id).await;
        assert_eq!(
            liability, *expected,
            "case {i}: registration_mode={mode} captcha={captcha} email_verification={email} \
             should give liability={expected} (upstream maintenance.py:675)"
        );
        assert!(
            fixture.count("/api/v3/site") >= 1,
            "case {i}: the sweep asked the instance for its own policy"
        );

        sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
    }
}

#[tokio::test]
async fn the_local_instance_and_the_dormant_ones_are_never_considered() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::Status(500));
    let (client, pool, token) = admin_ctx().await;

    let href = format!("http://{}/nodeinfo/2.1", fixture.domain());
    let dormant_row = seed_instance(&pool, &fixture.domain(), "piefed", &href, 9, true, false).await;
    // never contacted (it is skipped by the selection), so only uniqueness matters — a
    // fixed domain here collided with the leftover of the previous failed run
    let gone_domain = format!("gone-{}.invalid", unique("g"));
    let gone_row = seed_instance(&pool, &gone_domain, "piefed", "", 20, false, true).await;

    run_sweep(&client, &token).await;

    let (_, _, _, failures, _, _, _) = row(&pool, dormant_row.id).await;
    assert_eq!(failures, 9, "a dormant instance is skipped, not retried");
    let (_, _, _, g_failures, _, _, _) = row(&pool, gone_row.id).await;
    assert_eq!(g_failures, 20, "a gone-forever instance is never considered again");

    sqlx::query("DELETE FROM instance WHERE id IN ($1, $2)")
        .bind(dormant_row.id)
        .bind(gone_row.id)
        .execute(&pool)
        .await
        .ok();
}

#[tokio::test]
async fn a_banned_domain_is_skipped_entirely() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::Healthy {
        software: "piefed".to_string(),
        version: "1.0.0".to_string(),
        registration_mode: "Open",
        captcha: false,
        email_verification: false,
    });
    let (client, pool, token) = admin_ctx().await;
    let domain = fixture.domain();
    let seeded = seed_instance(&pool, &domain, "", "", 0, false, false).await;

    sqlx::query("INSERT INTO banned_instances (domain) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(&domain)
        .execute(&pool)
        .await
        .expect("ban the domain");

    let outcome = run_sweep(&client, &token).await;
    assert!(outcome["banned"].as_i64().unwrap_or(0) >= 1, "the sweep reports the skip: {outcome}");

    let (software, _, href, _, _, _, liability) = row(&pool, seeded.id).await;
    assert_eq!(software, "", "a banned domain is not refreshed");
    assert_eq!(href, "", "nor is its href discovered");
    assert!(!liability);
    assert_eq!(
        fixture.paths().len(),
        0,
        "no request was made to a banned domain at all"
    );

    sqlx::query("DELETE FROM banned_instances WHERE domain = $1").bind(&domain).execute(&pool).await.ok();
    sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
}

#[tokio::test]
async fn the_admin_list_can_filter_by_liability() {
    let _serial = suite_guard().await;
    let (client, pool, token) = admin_ctx().await;
    let flagged = seed_instance(&pool, &format!("liab-{}.invalid", unique("a")), "piefed", "", 0, false, false).await;
    let clean = seed_instance(&pool, &format!("liab-{}.invalid", unique("b")), "piefed", "", 0, false, false).await;
    sqlx::query("UPDATE instance SET liability = TRUE WHERE id = $1").bind(flagged.id).execute(&pool).await.unwrap();

    let listed: Value = client
        .get(format!("{}/api/admin/instances?liability=true&per_page=100", base_url()))
        .bearer_auth(&token)
        .send()
        .await
        .expect("admin instance list failed")
        .json()
        .await
        .expect("list non-JSON");

    let ids: Vec<i64> = listed["instances"]
        .as_array()
        .expect("instances is a list")
        .iter()
        .filter_map(|i| i["id"].as_i64())
        .collect();
    assert!(ids.contains(&flagged.id), "the liability row is in the filtered list");
    assert!(!ids.contains(&clean.id), "a row with liability = false is not");
    assert!(
        listed["instances"][0].get("liability").is_some(),
        "the row carries its liability flag"
    );

    sqlx::query("DELETE FROM instance WHERE id IN ($1, $2)")
        .bind(flagged.id)
        .bind(clean.id)
        .execute(&pool)
        .await
        .ok();
}

#[tokio::test]
async fn a_non_admin_cannot_run_the_sweep() {
    let _serial = suite_guard().await;
    let client = reqwest::Client::new();
    let (_, token) = register_login(&client, "notadmin").await;
    let resp = client
        .post(format!("{}/api/admin/instances/health", base_url()))
        .bearer_auth(&token)
        .send()
        .await
        .expect("request failed");
    assert_eq!(resp.status(), 403, "the sweep is admin-only");
}

/// Discovery answering 200 with links that carry no accepted `rel` is a failure, not a
/// success with nothing in it (`maintenance.py:568-570`). This is the shape a Mastodon
/// or a WordPress instance could serve, and treating it as healthy would leave the row
/// in the sweep's rotation for ever without ever filling `software`.
#[tokio::test]
async fn discovery_without_an_accepted_rel_is_a_failure() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::NoLink);
    let (client, pool, token) = admin_ctx().await;
    let seeded = seed_instance(&pool, &fixture.domain(), "", "", 2, false, false).await;

    run_sweep(&client, &token).await;

    let (software, _, href, failures, dormant, gone, _) = row(&pool, seeded.id).await;
    assert_eq!(failures, 3, "a discovery response with no usable link is one failure");
    assert_eq!(href, "", "and nothing is recorded as a href");
    assert_eq!(software, "");
    assert!(!dormant && !gone);
    // `/nodeinfo/` — with the slash — is the *href-shaped* path. A bare `/nodeinfo`
    // substring also matches the discovery path itself (`/.well-known/nodeinfo`), which
    // made this assertion fail against a correct implementation.
    assert_eq!(
        fixture.count("/nodeinfo/"),
        0,
        "a href that was never found is never fetched"
    );

    sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
}

/// A nodeinfo document that answers 200 but carries no `software` must clear the stored
/// href — otherwise the row keeps a href that will never produce a software value, and
/// a *stale* `software`/`version` from an earlier pass would sit there looking current.
#[tokio::test]
async fn nodeinfo_without_software_clears_the_href_and_keeps_the_old_value_honestly() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::NoSoftware);
    let (client, pool, token) = admin_ctx().await;
    let href = format!("http://{}/nodeinfo/2.1", fixture.domain());
    let seeded = seed_instance(&pool, &fixture.domain(), "piefed", &href, 1, false, false).await;

    run_sweep(&client, &token).await;

    let (software, _, href_after, failures, _, _, _) = row(&pool, seeded.id).await;
    assert_eq!(failures, 2, "200 without software is a failure (`maintenance.py:594-598`)");
    assert_eq!(href_after, "", "the href is cleared so the next pass rediscovers it");
    assert_eq!(
        software, "piefed",
        "the last known software is NOT overwritten with a guess — the sweep writes \
         software only from a nodeinfo body that carries it"
    );

    sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
}

/// The other side of the same boundary. Without this, `DORMANT_AFTER = 4` would pass
/// every other test in this file: the mutation gate caught that, which is the reason
/// this test exists (`> 5`, not `>= 5`, is upstream's rule at `maintenance.py:601`).
#[tokio::test]
async fn four_failures_is_still_below_the_dormancy_line() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::Status(503));
    let (client, pool, token) = admin_ctx().await;
    let href = format!("http://{}/nodeinfo/2.1", fixture.domain());
    let seeded = seed_instance(&pool, &fixture.domain(), "piefed", &href, 4, false, false).await;

    run_sweep(&client, &token).await;

    let (_, _, _, failures, dormant, gone, _) = row(&pool, seeded.id).await;
    assert_eq!(failures, 5);
    assert!(!dormant, "five is not yet more than five");
    assert!(!gone);

    sqlx::query("DELETE FROM instance WHERE id = $1").bind(seeded.id).execute(&pool).await.ok();
}

// The self-skip has no integration test here on purpose.
//
// It was one: the id-1 row was moved aside and a local-domain row with a high id put in its
// place, so that only the domain rule could skip it. It worked, and it was also the most
// fragile test in this file — an interrupted run left the impostor holding the domain and
// the local row renamed, so the *next* run failed on a UNIQUE violation, and the cleanup
// that was supposed to heal that deleted the renamed local row instead. Meanwhile the
// mutation gate showed the honest version: in this lane the local row is id 1, so the
// integration test could not tell the two rules apart at all.
//
// The rule now lives in `instance_health::is_this_instance` and is pinned by unit tests
// there, and its *effect* was measured where it actually differs from upstream: on the
// deployed instance, whose local row is not id 1 (see the round record). Deleting a test
// that cannot fail as intended is the honest half of writing one that can.

#[tokio::test]
async fn active_counts_admin_roles_and_custom_emoji_are_synced_from_site() {
    let _serial = suite_guard().await;
    let fixture = Fixture::start().await;
    fixture.set(Mode::Rich);
    let (client, pool, token) = admin_ctx().await;
    let seeded = seed_instance(&pool, &fixture.domain(), "lemmy", "", 0, false, false).await;
    let actor_id = format!("http://{}/u/remote_admin", fixture.domain());

    run_sweep(&client, &token).await;

    let (active_1mo, active_6mo): (i32, i32) =
        sqlx::query_as("SELECT active_1mo, active_6mo FROM instance WHERE id = $1")
            .bind(seeded.id)
            .fetch_one(&pool)
            .await
            .expect("usage counts stored");
    assert_eq!((active_1mo, active_6mo), (7, 42));

    let admin_user_id: i64 =
        sqlx::query_scalar(r#"SELECT id FROM "user" WHERE LOWER(ap_profile_id) = LOWER($1)"#)
            .bind(&actor_id)
            .fetch_one(&pool)
            .await
            .expect("remote admin actor stored");
    let role: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM instance_role WHERE instance_id = $1 AND user_id = $2 AND role = 'admin'",
    )
    .bind(seeded.id)
    .bind(admin_user_id)
    .fetch_one(&pool)
    .await
    .expect("role read");
    assert_eq!(role, 1, "the site's admin becomes an instance_role admin");

    let (token_col, url, category, aliases, owner): (
        String,
        String,
        String,
        String,
        Option<i64>,
    ) = sqlx::query_as(
        "SELECT token, url, category, aliases, instance_id FROM emoji WHERE token = ':party:'",
    )
    .fetch_one(&pool)
    .await
    .expect("custom emoji stored");
    assert_eq!(token_col, ":party:");
    assert_eq!(url, "https://example.com/party.png");
    assert_eq!(category, "Cats");
    assert_eq!(aliases, "par celebrate");
    assert_eq!(owner, Some(seeded.id));

    // A later site response with an empty admin list removes the stale admin
    // role; custom emoji rows are upserted and not deleted by an empty list.
    fixture.set(Mode::Healthy {
        software: "lemmy".into(),
        version: "0.19.5".into(),
        registration_mode: "Open",
        captcha: false,
        email_verification: false,
    });
    run_sweep(&client, &token).await;
    let roles_left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM instance_role WHERE instance_id = $1")
            .bind(seeded.id)
            .fetch_one(&pool)
            .await
            .expect("role count");
    assert_eq!(roles_left, 0, "stale admin role is removed");
    let emoji_left: i64 = sqlx::query_scalar("SELECT count(*) FROM emoji WHERE token = ':party:'")
        .fetch_one(&pool)
        .await
        .expect("emoji count");
    assert_eq!(emoji_left, 1);

    sqlx::query("DELETE FROM instance WHERE id = $1")
        .bind(seeded.id)
        .execute(&pool)
        .await
        .ok();
}

#[tokio::test]
async fn one_bad_instance_does_not_abort_the_sweep() {
    let _serial = suite_guard().await;
    let bad = Fixture::start().await;
    bad.set(Mode::Status(500));
    let good = Fixture::start().await;
    good.set(Mode::Healthy {
        software: "piefed".into(),
        version: "1.9.8".into(),
        registration_mode: "Closed",
        captcha: true,
        email_verification: true,
    });
    let (client, pool, token) = admin_ctx().await;
    let bad_seed = seed_instance(&pool, &bad.domain(), "piefed", "", 0, false, false).await;
    let good_seed = seed_instance(&pool, &good.domain(), "piefed", "", 0, false, false).await;

    // Make every UPDATE of the first instance raise, the way a constraint or
    // disk error during one instance's write used to abort the whole loop.
    // A dedicated function captures the id; suite_guard serializes tests.
    sqlx::query("DROP TRIGGER IF EXISTS test_isolate_instance_fail_trg ON instance")
        .execute(&pool)
        .await
        .ok();
    sqlx::query("DROP FUNCTION IF EXISTS test_isolate_instance_fail()")
        .execute(&pool)
        .await
        .ok();
    let trigger_fn = format!(
        "CREATE OR REPLACE FUNCTION test_isolate_instance_fail() RETURNS trigger \
         LANGUAGE plpgsql AS $$ BEGIN \
           IF NEW.id = {} THEN RAISE EXCEPTION 'isolated fixture failure'; END IF; \
           RETURN NEW; \
         END $$",
        bad_seed.id
    );
    sqlx::query(&trigger_fn)
        .execute(&pool)
        .await
        .expect("create per-id failure function");
    sqlx::query(
        "CREATE TRIGGER test_isolate_instance_fail_trg BEFORE UPDATE ON instance \
         FOR EACH ROW EXECUTE FUNCTION test_isolate_instance_fail()",
    )
    .execute(&pool)
    .await
    .expect("create failure trigger");

    let outcome = run_sweep(&client, &token).await;

    sqlx::query("DROP TRIGGER IF EXISTS test_isolate_instance_fail_trg ON instance")
        .execute(&pool)
        .await
        .ok();
    sqlx::query("DROP FUNCTION IF EXISTS test_isolate_instance_fail()")
        .execute(&pool)
        .await
        .ok();

    let good_row = row(&pool, good_seed.id).await;
    assert_eq!(good_row.0, "piefed", "the second instance was still refreshed");
    assert_eq!(good_row.1, "1.9.8");
    assert!(outcome.get("considered").is_some(), "sweep returned its summary: {outcome}");

    sqlx::query("DELETE FROM instance WHERE id = ANY($1)")
        .bind(vec![bad_seed.id, good_seed.id])
        .execute(&pool)
        .await
        .ok();
}

#[tokio::test]
async fn actor_fetch_refuses_to_follow_redirects() {
    let fixture = Fixture::start().await;
    fixture.set(Mode::Rich);
    let base = format!("http://{}", fixture.domain());
    let err = piefed_backend::activitypub::fetch_actor_json(&format!("{base}/redirect-actor"))
        .await
        .expect_err("302 is not a success and must not be followed");
    assert!(err.to_string().contains("not found"), "unexpected error: {err}");
    assert_eq!(fixture.count("/u/remote_admin"), 0, "the redirect target was fetched");
    let ok = piefed_backend::activitypub::fetch_actor_json(&format!("{base}/u/remote_admin"))
        .await
        .expect("direct actor GET works");
    assert_eq!(ok["preferredUsername"], "remote_admin");
}
