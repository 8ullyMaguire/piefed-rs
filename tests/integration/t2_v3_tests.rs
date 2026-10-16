//! Tier 2 (v3): Lemmy `/api/v3` + Mastodon `/api/v1` + ban-check compat
//! endpoints (PieFed-RS).
//!
//! Requires a running server at PIEFED_TEST_URL (no default) (PORT env supported) with the
//! `lemmy_compat::router()` merged at the TOP level of the app router
//! (absolute `/api/v1/...`, `/api/v3/...`, `/api/is_...` paths).
//!
//! Run with:
//!   cargo test -p ferrisfeed-tests --test t2_v3_tests -- --test-threads=1

use reqwest;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on \
         purpose: the binary defaults to port 8006, which an unrelated service \
         holds on the build host, so a defaulted run silently tests the wrong \
         server and reports API failures that are not bugs.",
    )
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

/// Register a user and return (username, token).
async fn register_and_get_token(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
            "password": "pass123456"
        }))
        .send()
        .await
        .expect("register failed");
    assert!(
        resp.status().is_success(),
        "register failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("register non-JSON");
    let token = body["token"]
        .as_str()
        .expect("no token in register response")
        .to_string();
    (username, token)
}

// ══════════════════════════════════════════════════════════════
// GET /api/v1/instance
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_v1_instance_shape() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/v1/instance", base_url()))
        .send()
        .await
        .expect("GET /api/v1/instance failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.expect("non-JSON response");

    // Exact pyfedi shape: title, uri, stats{user_count,status_count,domain_count},
    // registrations, approval_required
    assert!(body["title"].is_string());
    assert!(body["uri"].is_string());
    assert!(body["stats"]["user_count"].is_number());
    assert!(body["stats"]["status_count"].is_number());
    assert_eq!(body["stats"]["domain_count"], 1);
    assert!(body["registrations"].is_boolean());
    assert!(body["approval_required"].is_boolean());
    assert!(body["uri"].as_str().unwrap().contains("localhost"));
}

// ══════════════════════════════════════════════════════════════
// GET /api/v1/instance/domain_blocks
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_v1_domain_blocks_empty() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/v1/instance/domain_blocks", base_url()))
        .send()
        .await
        .expect("GET domain_blocks failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.expect("non-JSON response");
    assert!(body.is_array(), "domain_blocks must be a JSON array");
}

#[tokio::test]
async fn test_v1_domain_blocks_shape_with_ban() {
    let client = reqwest::Client::new();
    let domain = format!("blocked-{}.example.org", unique("t2db"));
    let token = register_and_get_token(&client, "t2dbuser").await.1;

    // Seed a banned instance directly (the compat endpoint has no admin
    // write path; pyfedi's BannedInstances is admin-managed).
    let pool = sqlx::PgPool::connect(
        &std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed@localhost/piefed".to_string()),
    )
    .await
    .expect("connect to dev DB");
    let _ = sqlx::query("DELETE FROM banned_instances WHERE domain = $1")
        .bind(&domain)
        .execute(&pool)
        .await;
    sqlx::query("INSERT INTO banned_instances (domain, reason) VALUES ($1, $2)")
        .bind(&domain)
        .bind("spam")
        .execute(&pool)
        .await
        .expect("seed banned instance");
    pool.close().await;

    let resp = client
        .get(&format!("{}/api/v1/instance/domain_blocks", base_url()))
        .send()
        .await
        .expect("GET domain_blocks failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.expect("non-JSON response");
    assert!(body.is_array());

    // Mastodon shape: objects with domain, digest (sha256 hex), severity, comment
    let entry = body
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["domain"].as_str() == Some(domain.as_str()))
        .expect("seeded domain must appear in domain_blocks");
    assert_eq!(entry["severity"], "suspend");
    assert_eq!(entry["comment"], "spam");
    let digest = entry["digest"].as_str().unwrap();
    assert_eq!(digest.len(), 64, "digest must be a sha256 hex digest");

    // Cleanup
    let _ = sqlx::query("DELETE FROM banned_instances WHERE domain = $1")
        .bind(&domain)
        .execute(&pool)
        .await;
    let _ = token;
}

// ══════════════════════════════════════════════════════════════
// GET /api/v3/site
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_v3_site_shape() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/v3/site", base_url()))
        .send()
        .await
        .expect("GET /api/v3/site failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.expect("non-JSON response");

    // Top-level keys (pyfedi lemmy_site_data)
    assert!(body["site_view"].is_object());
    assert!(body["admins"].is_array());
    assert!(body["version"].is_string());
    assert!(body["all_languages"].is_array());
    assert!(body["discussion_languages"].is_array());
    assert!(body["taglines"].is_array());
    assert!(body["custom_emojis"].is_array());

    // site block
    let site = &body["site_view"]["site"];
    assert_eq!(site["id"], 1);
    assert!(site["name"].is_string());
    assert!(site["actor_id"].is_string());
    assert!(site["inbox_url"].is_string());
    assert!(site["instance_id"].is_number());

    // local_site block
    let local = &body["site_view"]["local_site"];
    assert!(local["registration_mode"].is_string());
    assert!(local["federation_enabled"].is_boolean());
    assert!(local["site_setup"].is_boolean());
    assert!(local["enable_downvotes"].is_boolean());

    // counts block
    let counts = &body["site_view"]["counts"];
    for k in [
        "users",
        "posts",
        "comments",
        "communities",
        "users_active_day",
        "users_active_week",
        "users_active_month",
        "users_active_half_year",
    ] {
        assert!(counts[k].is_number(), "counts.{} missing", k);
    }
}

// ══════════════════════════════════════════════════════════════
// GET /api/v3/federated_instances
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_v3_federated_instances_shape_with_blocked() {
    let client = reqwest::Client::new();
    let domain = format!("federated-{}.example.org", unique("t2fi"));
    let _token = register_and_get_token(&client, "t2fiuser").await.1;

    let pool = sqlx::PgPool::connect(
        &std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed@localhost/piefed".to_string()),
    )
    .await
    .expect("connect to dev DB");

    // Seed a remote instance + a banned instance.
    // NOTE: pyfedi's federated_instances filters `id != 1` (the local
    // instance row). On a fresh dev DB the local instance row may not exist
    // yet, so an inserted instance can take id=1 and be hidden. Re-seed after
    // any id collision to keep the test deterministic: insert a dummy first so
    // our test instance never lands on id 1.
    let guard: Option<i64> = sqlx::query_scalar("SELECT id FROM instance ORDER BY id LIMIT 1")
        .fetch_optional(&pool)
        .await
        .expect("read first instance id");
    let local_id: i64 = match guard {
        Some(first) => first,
        None => {
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO instance (domain) VALUES ('local.example.org') RETURNING id",
            )
            .fetch_one(&pool)
            .await
            .expect("seed local instance row");
            id
        }
    };
    // Ensure our seeded remote instance is not the local row (id != 1):
    // if the guard ended up taking id 1, bump the sequence past it.
    if local_id == 1 {
        let _: i64 = sqlx::query_scalar(
            "SELECT setval('instance_id_seq', GREATEST((SELECT COALESCE(MAX(id), 1) FROM instance), 1))",
        )
        .fetch_one(&pool)
        .await
        .expect("bump instance sequence");
    }
    sqlx::query(
        r#"INSERT INTO instance (domain, software, version)
           VALUES ($1, 'lemmy', '0.19.7')
           ON CONFLICT (domain) DO UPDATE SET software = EXCLUDED.software, version = EXCLUDED.version
           RETURNING id"#,
    )
    .bind(&domain)
    .execute(&pool)
    .await
    .expect("seed remote instance");

    let banned_domain = format!("banned-{}.example.org", unique("t2fb"));
    let _ = sqlx::query("DELETE FROM banned_instances WHERE domain = $1")
        .bind(&banned_domain)
        .execute(&pool)
        .await;
    sqlx::query("INSERT INTO banned_instances (domain, reason) VALUES ($1, 'spam')")
        .bind(&banned_domain)
        .execute(&pool)
        .await
        .expect("seed banned instance");
    pool.close().await;

    let resp = client
        .get(&format!("{}/api/v3/federated_instances", base_url()))
        .send()
        .await
        .expect("GET federated_instances failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.expect("non-JSON response");

    let fi = &body["federated_instances"];
    assert!(fi["linked"].is_array());
    assert!(fi["allowed"].is_array());
    assert!(fi["blocked"].is_array());

    // The seeded remote instance appears in linked with software/version
    let linked = fi["linked"].as_array().unwrap();
    let entry = linked
        .iter()
        .find(|i| i["domain"].as_str() == Some(domain.as_str()))
        .expect("seeded instance must be in linked");
    assert_eq!(entry["software"], "lemmy");
    assert_eq!(entry["version"], "0.19.7");

    // The banned instance appears in blocked and NOT in linked
    let blocked = fi["blocked"].as_array().unwrap();
    assert!(
        blocked
            .iter()
            .any(|b| b["domain"].as_str() == Some(banned_domain.as_str())),
        "seeded banned instance must be in blocked"
    );
    assert!(
        !linked
            .iter()
            .any(|i| i["domain"].as_str() == Some(banned_domain.as_str())),
        "banned instance must NOT be in linked"
    );

    // Every blocked entry has id/domain/published/updated
    for b in blocked {
        assert!(b["id"].is_number());
        assert!(b["domain"].is_string());
        assert!(b["published"].is_string());
        assert!(b["updated"].is_string());
    }

    // Cleanup
    let pool = sqlx::PgPool::connect(
        &std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed@localhost/piefed".to_string()),
    )
    .await
    .expect("reconnect to dev DB");
    let _ = sqlx::query("DELETE FROM instance WHERE domain = $1")
        .bind(&domain)
        .execute(&pool)
        .await;
    let _ = sqlx::query("DELETE FROM banned_instances WHERE domain = $1")
        .bind(&banned_domain)
        .execute(&pool)
        .await;
    pool.close().await;
}

// ══════════════════════════════════════════════════════════════
// POST /api/is_ip_banned
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_is_ip_banned_true_and_false() {
    let client = reqwest::Client::new();
    let ip = format!("203.0.113.{}", std::process::id() % 200 + 1);

    let pool = sqlx::PgPool::connect(
        &std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed@localhost/piefed".to_string()),
    )
    .await
    .expect("connect to dev DB");
    let _ = sqlx::query("DELETE FROM ip_ban WHERE ip_address = $1")
        .bind(&ip)
        .execute(&pool)
        .await;
    sqlx::query("INSERT INTO ip_ban (ip_address, reason) VALUES ($1, 'test')")
        .bind(&ip)
        .execute(&pool)
        .await
        .expect("seed ip ban");
    pool.close().await;

    // banned IP -> true
    let resp = client
        .post(&format!("{}/api/is_ip_banned", base_url()))
        .form(&[("ip_addresses", ip.as_str())])
        .send()
        .await
        .expect("POST is_ip_banned failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.expect("non-JSON response");
    assert_eq!(body, json!([true]), "banned IP must return [true]");

    // unbanned IP -> false
    let resp = client
        .post(&format!("{}/api/is_ip_banned", base_url()))
        .form(&[("ip_addresses", "198.51.100.77")])
        .send()
        .await
        .expect("POST is_ip_banned failed");
    let body: Value = resp.json().await.expect("non-JSON response");
    assert_eq!(body, json!([false]), "unbanned IP must return [false]");

    // csv of several, capped at 10 (pyfedi: counter >= 10 breaks)
    let csv = format!("{},1.2.3.4,5.6.7.8", ip);
    let resp = client
        .post(&format!("{}/api/is_ip_banned", base_url()))
        .form(&[("ip_addresses", csv.as_str())])
        .send()
        .await
        .expect("POST is_ip_banned failed");
    let body: Value = resp.json().await.expect("non-JSON response");
    let arr = body.as_array().unwrap();
    assert_eq!(arr.len(), 3);
    assert_eq!(arr[0], true);
    assert_eq!(arr[1], false);
    assert_eq!(arr[2], false);

    // Cleanup
    let pool = sqlx::PgPool::connect(
        &std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed@localhost/piefed".to_string()),
    )
    .await
    .expect("reconnect to dev DB");
    let _ = sqlx::query("DELETE FROM ip_ban WHERE ip_address = $1")
        .bind(&ip)
        .execute(&pool)
        .await;
    pool.close().await;
}

// ══════════════════════════════════════════════════════════════
// POST /api/is_email_banned
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_is_email_banned_true_and_false() {
    let client = reqwest::Client::new();
    let email = format!("banned-{}@test.com", unique("t2eb"));

    // Register a user, then ban them directly in the DB (pyfedi: banned local
    // users with a matching email => true).
    let (username, _token) = register_and_get_token(&client, "t2ebuser").await;
    let _ = &email;

    let pool = sqlx::PgPool::connect(
        &std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed@localhost/piefed".to_string()),
    )
    .await
    .expect("connect to dev DB");
    sqlx::query("UPDATE \"user\" SET banned = TRUE WHERE user_name = $1")
        .bind(&username)
        .execute(&pool)
        .await
        .expect("ban user");
    pool.close().await;

    // Get the user's registered email
    let pool = sqlx::PgPool::connect(
        &std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed@localhost/piefed".to_string()),
    )
    .await
    .expect("reconnect to dev DB");
    let user_email: Option<String> =
        sqlx::query_scalar("SELECT email FROM \"user\" WHERE user_name = $1")
            .bind(&username)
            .fetch_optional(&pool)
            .await
            .expect("fetch user email");
    pool.close().await;
    let user_email = user_email.expect("user must have an email");

    // Banned user's email -> true
    let resp = client
        .post(&format!("{}/api/is_email_banned", base_url()))
        .form(&[("emails", user_email.as_str())])
        .send()
        .await
        .expect("POST is_email_banned failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.expect("non-JSON response");
    assert_eq!(body, json!([true]), "banned email must return [true]");

    // Unbanned email -> false
    let resp = client
        .post(&format!("{}/api/is_email_banned", base_url()))
        .form(&[("emails", "nobody@example.com")])
        .send()
        .await
        .expect("POST is_email_banned failed");
    let body: Value = resp.json().await.expect("non-JSON response");
    assert_eq!(body, json!([false]), "unbanned email must return [false]");

    // Cleanup: delete the test user
    let pool = sqlx::PgPool::connect(
        &std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed@localhost/piefed".to_string()),
    )
    .await
    .expect("reconnect to dev DB");
    let _ = sqlx::query("DELETE FROM \"user\" WHERE user_name = $1")
        .bind(&username)
        .execute(&pool)
        .await;
    pool.close().await;
}
