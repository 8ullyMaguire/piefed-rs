//! Admin community deletion.
//!
//! `DELETE /api/admin/communities/:id` wrote a `community.deleted` column that
//! exists in neither pyfedi's model nor this schema, so it failed with a 500 on
//! every call. A column-existence audit of every UPDATE/INSERT in the backend
//! found it; these tests keep it fixed.
//!
//! pyfedi's admin delete first bans the community and touches `last_active`
//! (so it leaves the UI at once) and only then, in a celery task, unsubscribes
//! everyone and removes the row. The port has no task queue, so it does the
//! synchronous half — which is what these tests assert.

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

async fn pool() -> sqlx::PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    sqlx::PgPool::connect(&url).await.expect("db connect")
}

async fn register_login(client: &reqwest::Client, suffix: &str) -> (i64, String) {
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
    let status = resp.status();
    let body: Value = resp.json().await.expect("register non-JSON");
    assert_eq!(status, 200, "register failed: {}", body);
    let user_id = body["user_id"]
        .as_i64()
        .or_else(|| body["user_id"].as_str().and_then(|s| s.parse::<i64>().ok()))
        .unwrap_or_else(|| panic!("no user_id: {:?}", body));

    let resp = client
        .post(&format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": &username, "password": "pass123456"}))
        .send()
        .await
        .expect("login failed");
    let body: Value = resp.json().await.expect("login non-JSON");
    let token = body["token"]
        .as_str()
        .or_else(|| body["jwt"].as_str())
        .expect("no token")
        .to_string();

    (user_id, token)
}

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let name = unique("admindelc");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": &name, "title": &name, "description": "admin delete test"}))
        .send()
        .await
        .expect("create community failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("create community non-JSON");
    assert_eq!(status, 200, "create community failed: {}", body);
    body["id"].as_i64().expect("no community id")
}

/// Grant the `admin` role directly — there is no self-service path to it.
async fn make_admin(pool: &sqlx::PgPool, user_id: i64) {
    sqlx::query(
        "INSERT INTO role (name) SELECT 'admin' WHERE NOT EXISTS (SELECT 1 FROM role WHERE name = 'admin')",
    )
    .execute(pool)
    .await
    .expect("ensure admin role");
    sqlx::query(
        "INSERT INTO user_role (user_id, role_id) SELECT $1, id FROM role WHERE name = 'admin' ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .execute(pool)
    .await
    .expect("grant admin role");
}

async fn delete_community(client: &reqwest::Client, token: &str, cid: i64) -> u16 {
    client
        .delete(&format!("{}/api/admin/communities/{}", base_url(), cid))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .expect("delete failed")
        .status()
        .as_u16()
}

async fn is_banned(pool: &sqlx::PgPool, cid: i64) -> bool {
    sqlx::query_scalar::<_, bool>("SELECT COALESCE(banned, FALSE) FROM community WHERE id = $1")
        .bind(cid)
        .fetch_one(pool)
        .await
        .expect("read banned")
}

#[tokio::test]
async fn a_non_admin_cannot_delete_a_community() {
    let client = reqwest::Client::new();
    let (_uid, token) = register_login(&client, "notadmin").await;
    let cid = create_community(&client, &token).await;

    assert_eq!(
        delete_community(&client, &token, cid).await,
        403,
        "deleting a community must require admin"
    );

    let pool = pool().await;
    assert!(
        !is_banned(&pool, cid).await,
        "a refused delete must not have banned the community"
    );
}

#[tokio::test]
async fn an_admin_delete_bans_the_community_and_is_not_repeatable() {
    let client = reqwest::Client::new();
    let (_owner_uid, owner_token) = register_login(&client, "commowner").await;
    let cid = create_community(&client, &owner_token).await;

    let (admin_uid, admin_token) = register_login(&client, "commadmin").await;
    let pool = pool().await;
    make_admin(&pool, admin_uid).await;

    assert_eq!(
        delete_community(&client, &admin_token, cid).await,
        200,
        "an admin delete must succeed"
    );
    assert!(
        is_banned(&pool, cid).await,
        "the deleted community must be banned — that is what removes it from \
         the UI, and pyfedi sets it before its async cleanup runs"
    );

    // Second delete: the row is already banned, so there is nothing to do.
    assert_eq!(
        delete_community(&client, &admin_token, cid).await,
        404,
        "deleting twice must report the community as gone"
    );
}
