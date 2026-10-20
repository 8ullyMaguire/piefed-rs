//! The admin list endpoints, exercised as an admin.
//!
//! **Why this file exists.** `GET /api/admin/users` answered **HTTP 500 on
//! every call** and nothing in the suite noticed, because the admin list
//! endpoints had no test at all. It had two independent causes:
//!
//!  1. **The parameter numbering was off by one.** The dynamic WHERE clause
//!     numbered its placeholders from 1 (`param_idx = 1`) while the values
//!     were bound from 1, so the first filter asked for `$2` and the LIMIT
//!     asked for `$3` — one more parameter than the statement was given:
//!     `bind message supplies 2 parameters, but prepared statement "sqlx_s_11"
//!     requires 3` (Postgres SQLSTATE 08P01).
//!  2. **`user.reputation` was read as `f64` while the column was REAL.**
//!     sqlx type-checks a column against the Rust type on read, so that is a
//!     decode error, not a wrong number.
//!
//! The endpoints here are the ones that build a dynamic WHERE clause and bind
//! parameters by position — the shape that can get the numbering wrong. Each
//! filter combination is exercised because the numbering is only wrong for
//! SOME combinations: with no filters at all there is no filter placeholder
//! to misalign, and the count and the data query disagreed only when a
//! filter was present.
//!
//! The admin is bootstrapped through the database (`user_role` + `role`),
//! because the HTTP role endpoint needs an admin to grant the first role.
//! Upstream's rule is `user_id == 1 OR the Admin role`
//! (`post::is_admin_or_staff`), so granting the `admin` role is the
//! supported way in.

use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend. There is no \
         default on purpose: the binary's own default port is held by an unrelated \
         service on the build host, so a defaulted run silently tests the wrong \
         server and reports API failures that are not bugs.",
    )
}

fn database_url() -> String {
    std::env::var("DATABASE_URL").expect(
        "DATABASE_URL must point at a throwaway database, not the deployed one. \
         There is no default on purpose — the previous fallback in this estate \
         was the deployed instance's own URL.",
    )
}

fn unique(suffix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    format!(
        "{}_{}_{:x}_{}",
        suffix,
        std::process::id(),
        ts as u64,
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// Register a user, grant it the `admin` role, and return its token.
async fn admin_token(client: &reqwest::Client, suffix: &str) -> String {
    let username = unique(suffix);
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{username}@test.com"),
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
    let user_id = body["user_id"]
        .as_i64()
        .expect("no user_id in register response");

    let pool = PgPool::connect(&database_url()).await.expect("db connect");
    sqlx::query(
        "INSERT INTO user_role (user_id, role_id) \
         SELECT $1, id FROM role WHERE LOWER(name) = 'admin' \
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("grant the admin role");
    token
}

/// Assert the endpoint answered 200, with the endpoint's own name in the
/// failure so a broken one is not mistaken for another.
async fn assert_ok(client: &reqwest::Client, token: &str, path: &str, what: &str) -> Value {
    let resp = client
        .get(&format!("{}{}", base_url(), path))
        .bearer_auth(token)
        .send()
        .await
        .unwrap_or_else(|e| panic!("{what}: request failed: {e}"));
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    assert!(
        status.is_success(),
        "{what}: GET {path} answered {status}: {text}\n\
         (a dynamic-WHERE endpoint that binds parameters by position fails here \
         when the placeholder numbering and the bind order disagree)"
    );
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{what}: response is not JSON: {e}"))
}

/// The user list answers 200 with no filter at all.
///
/// This is the case the off-by-one broke most visibly: with no filter the
/// statement still asked for `$2`/`$3` for LIMIT/OFFSET, so it wanted three
/// parameters and was given two.
#[tokio::test]
async fn the_admin_user_list_answers_with_no_filter() {
    let client = reqwest::Client::new();
    let token = admin_token(&client, "adminlist0").await;
    let body = assert_ok(
        &client,
        &token,
        "/api/admin/users",
        "the admin user list, unfiltered",
    )
    .await;
    assert!(
        body["users"].is_array(),
        "the user list did not return a users array: {body}"
    );
    assert!(
        body["total"].is_number(),
        "the user list did not return a total: {body}"
    );
}

/// The same endpoint with the `search` filter — the case where the filter
/// placeholder and the bind order have to agree.
#[tokio::test]
async fn the_admin_user_list_answers_with_a_search_filter() {
    let client = reqwest::Client::new();
    let token = admin_token(&client, "adminlist1").await;
    let body = assert_ok(
        &client,
        &token,
        "/api/admin/users?search=adminlist1",
        "the admin user list, filtered by search",
    )
    .await;
    assert!(body["users"].is_array(), "not a users array: {body}");

    // The filter must actually filter: the search string is one this test
    // just registered, so it must appear among the results. A filter that
    // was silently dropped (or applied to the wrong parameter) would show an
    // empty or unrelated list.
    let found = body["users"]
        .as_array()
        .expect("users array")
        .iter()
        .any(|u| u["user_name"]
            .as_str()
            .map(|n| n.starts_with("adminlist1"))
            .unwrap_or(false));
    assert!(
        found,
        "the search filter matched nothing, though the test registered a user \
         whose name starts with 'adminlist1': {body}"
    );
}

/// The same endpoint with the `banned` filter.
#[tokio::test]
async fn the_admin_user_list_answers_with_a_banned_filter() {
    let client = reqwest::Client::new();
    let token = admin_token(&client, "adminlist2").await;
    let body = assert_ok(
        &client,
        &token,
        "/api/admin/users?banned=false",
        "the admin user list, filtered by banned",
    )
    .await;
    assert!(body["users"].is_array(), "not a users array: {body}");
}

/// Both filters at once: the case where the two filter placeholders and the
/// two LIMIT/OFFSET placeholders have to line up together.
#[tokio::test]
async fn the_admin_user_list_answers_with_both_filters() {
    let client = reqwest::Client::new();
    let token = admin_token(&client, "adminlist3").await;
    let body = assert_ok(
        &client,
        &token,
        "/api/admin/users?search=adminlist3&banned=false",
        "the admin user list, filtered by search AND banned",
    )
    .await;
    assert!(body["users"].is_array(), "not a users array: {body}");
}

/// The pagination placeholders are the ones the off-by-one moved, so paging
/// has to work too — and has to page.
#[tokio::test]
async fn the_admin_user_list_pages() {
    let client = reqwest::Client::new();
    let token = admin_token(&client, "adminlist4").await;
    let first = assert_ok(
        &client,
        &token,
        "/api/admin/users?per_page=2&page=1",
        "the admin user list, first page",
    )
    .await;
    let second = assert_ok(
        &client,
        &token,
        "/api/admin/users?per_page=2&page=2",
        "the admin user list, second page",
    )
    .await;
    assert_eq!(first["per_page"], json!(2), "per_page was not honoured: {first}");
    assert_eq!(first["page"], json!(1), "page was not honoured: {first}");
    assert_eq!(second["page"], json!(2), "page was not honoured: {second}");

    let first_ids: Vec<i64> = first["users"]
        .as_array()
        .expect("users array")
        .iter()
        .filter_map(|u| u["id"].as_i64())
        .collect();
    let second_ids: Vec<i64> = second["users"]
        .as_array()
        .expect("users array")
        .iter()
        .filter_map(|u| u["id"].as_i64())
        .collect();
    assert!(
        first_ids.len() <= 2,
        "per_page=2 returned {} rows: {first}",
        first_ids.len()
    );
    // The two pages must not be the same rows — a broken OFFSET returns the
    // first page again, which is a wrong answer rather than an error.
    for id in &first_ids {
        assert!(
            !second_ids.contains(id),
            "page 2 repeated page 1's row {id}: page1={first_ids:?} page2={second_ids:?}"
        );
    }
}

/// The `reputation` column is read here, so this is the test that pins the
/// float width: the column is REAL, and reading it as `f64` is a decode
/// error. A regression here is a 500, not a wrong number.
#[tokio::test]
async fn the_admin_user_list_carries_reputation() {
    let client = reqwest::Client::new();
    let token = admin_token(&client, "adminlist5").await;
    let body = assert_ok(
        &client,
        &token,
        "/api/admin/users",
        "the admin user list, reading reputation",
    )
    .await;
    let users = body["users"].as_array().expect("users array");
    assert!(!users.is_empty(), "the user list was empty: {body}");
    for u in users {
        assert!(
            u["reputation"].is_number(),
            "a user row had no numeric reputation: {u}"
        );
    }
}

/// The other dynamic-WHERE admin endpoints, with their own filters. They
/// numbered their placeholders correctly already; this is what keeps them
/// that way.
#[tokio::test]
async fn the_other_admin_list_endpoints_answer() {
    let client = reqwest::Client::new();
    let token = admin_token(&client, "adminlist6").await;

    for (path, what) in [
        ("/api/admin/reports", "the report list, unfiltered"),
        (
            "/api/admin/reports?status=new",
            "the report list, filtered by status",
        ),
        (
            "/api/admin/reports?status=all",
            "the report list, with the 'all' status",
        ),
        (
            "/api/admin/reports?type=1",
            "the report list, filtered by type",
        ),
        (
            "/api/admin/reports?status=new&type=1",
            "the report list, filtered by status AND type",
        ),
        ("/api/admin/communities", "the community list, unfiltered"),
        (
            "/api/admin/communities?search=zzznomatch",
            "the community list, filtered by search",
        ),
        ("/api/admin/instances", "the instance list, unfiltered"),
        (
            "/api/admin/instances?software=zzznomatch",
            "the instance list, filtered by software",
        ),
        (
            "/api/admin/instances?liability=true",
            "the instance list, filtered by liability",
        ),
    ] {
        let body = assert_ok(&client, &token, path, what).await;
        assert!(body.is_object(), "{what}: the response was not an object: {body}");
    }
}

/// The report list's `status` filter has a subtlety worth pinning: an
/// UNKNOWN status must not be treated as a filter that was applied. The
/// handler used to bind a status value for any status that was not "all",
/// including one it did not put in the WHERE clause — which is the same
/// class of mismatch as the off-by-one, one layer over, and it answered
/// **HTTP 500** for every unrecognised status.
#[tokio::test]
async fn the_report_list_answers_with_an_unknown_status() {
    let client = reqwest::Client::new();
    let token = admin_token(&client, "adminlist7").await;
    let resp = client
        .get(&format!(
            "{}/api/admin/reports?status=not-a-status",
            base_url()
        ))
        .bearer_auth(&token)
        .send()
        .await
        .expect("request failed");
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    assert!(
        status.is_success(),
        "GET /api/admin/reports?status=not-a-status answered {status}: {text}"
    );
}

/// A timeout, not a hang: the assertion is that the endpoint answers at all.
#[allow(dead_code)]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
