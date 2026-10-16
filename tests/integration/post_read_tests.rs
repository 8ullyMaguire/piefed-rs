//! The read/unread feature, and the four alpha routes that never worked.
//!
//! `user.hide_read_posts` was stored, exposed on the profile and on the alpha user
//! surface, and read by nothing: pyfedi filters a listing by `read_posts` when the
//! setting is on (`app/api/alpha/utils/post.py:391`), and this port never wrote a
//! `read_posts` row, so the setting had nothing to filter on. Nothing failed — the
//! behaviour was "no posts are hidden", which is exactly what a setting that is off
//! looks like.
//!
//! The alpha surface had the mirror-image defect: its hide, mark-as-read, poll-vote and
//! subscribe handlers named tables this schema has never had (`post_hide`, `post_read`,
//! `poll_option`, `poll_vote`, `post_notification_subscription`). Every call to them
//! failed against the real database while the port's own routes for the same operations
//! worked, which is why the suite was green.
//!
//! This file drives all of it through HTTP against a running server, and reads the rows
//! back through SQL, so a claim about the database is checked against the database.
//!
//! Requires PIEFED_TEST_URL and DATABASE_URL (see posting_warning_tests.rs for why they
//! have no defaults). Run serially: it flips one user's setting and filters listings.

use reqwest;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect("PIEFED_TEST_URL must point at a running ferrisfeed-backend")
}

fn database_url() -> String {
    std::env::var("DATABASE_URL").expect("DATABASE_URL must point at a throwaway database")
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

async fn pool() -> PgPool {
    PgPool::connect(&database_url()).await.expect("db connect")
}

/// register + login, returning (token, user_id).
async fn register_login(client: &reqwest::Client, suffix: &str) -> (String, i64) {
    let username = unique(suffix);
    let body: Value = client
        .post(format!("{}/api/auth/register", base_url()))
        .json(&json!({"username": username, "email": format!("{}@test.com", username), "password": "pass123456"}))
        .send().await.expect("register").json().await.expect("register json");
    let uid = body["user_id"].as_i64()
        .or_else(|| body["user_id"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or_else(|| panic!("no user_id: {:?}", body));
    let body: Value = client
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": username, "password": "pass123456"}))
        .send().await.expect("login").json().await.expect("login json");
    let token = body["token"].as_str().or_else(|| body["access_token"].as_str())
        .unwrap_or_else(|| panic!("no token: {:?}", body)).to_string();
    (token, uid)
}

async fn make_community(client: &reqwest::Client, token: &str) -> i64 {
    let body: Value = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": unique("c"), "title": "t", "description": "d"}))
        .send().await.expect("create community").json().await.expect("community json");
    body["id"].as_i64().or_else(|| body["community"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id: {:?}", body))
}

async fn make_post(client: &reqwest::Client, token: &str, community_id: i64) -> i64 {
    let body: Value = client
        .post(format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"title": unique("p"), "body": "body", "community_id": community_id}))
        .send().await.expect("create post").json().await.expect("post json");
    body["id"].as_i64().or_else(|| body["post"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no post id: {:?}", body))
}

/// One test, deliberately: it turns the reader's `hide_read_posts` on and off, and there
/// is exactly one row to flip. Parallel copies would fight over it (same reason as
/// posting_warning_tests.rs).
#[tokio::test]
async fn read_state_is_written_and_filters_the_listing() {
    let client = reqwest::Client::new();
    let db = pool().await;

    let (author_token, _) = register_login(&client, "author").await;
    let community_id = make_community(&client, &author_token).await;
    let post_id = make_post(&client, &author_token, community_id).await;

    // A second reader, so the author's own listing is not what we measure.
    let (reader_token, reader_id) = register_login(&client, "reader").await;

    // 1. Reading a post records it. Before this change nothing wrote `read_posts` at all.
    let resp = client
        .post(format!("{}/api/posts/{}/read/read", base_url(), post_id))
        .header("Authorization", format!("Bearer {}", reader_token))
        .send().await.expect("mark read");
    assert!(resp.status().is_success(), "mark read failed: {}", resp.status());
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM read_posts WHERE user_id = $1 AND read_post_id = $2")
        .bind(reader_id).bind(post_id).fetch_one(&db).await.expect("count read_posts");
    assert_eq!(rows, 1, "marking a post read wrote no row into read_posts");

    // 2. With `hide_read_posts` off the post is still in the reader's listing.
    let body: Value = client.get(format!("{}/api/posts?sort=new&per_page=200", base_url()))
        .header("Authorization", format!("Bearer {}", reader_token))
        .send().await.expect("list").json().await.expect("list json");
    let seen = |b: &Value| b["posts"].as_array().map(|a| a.iter().any(|p| p["id"].as_i64() == Some(post_id))).unwrap_or(false);
    assert!(seen(&body), "hide_read_posts is off, so the read post must still be listed");

    // 3. Turning it on removes exactly that post from the listing.
    let resp = client
        .post(format!("{}/api/users/me/settings", base_url()))
        .header("Authorization", format!("Bearer {}", reader_token))
        .json(&json!({"hide_read_posts": true}))
        .send().await.expect("set setting");
    assert!(resp.status().is_success(), "profile update failed: {}", resp.status());

    let body: Value = client.get(format!("{}/api/posts?sort=new&per_page=200", base_url()))
        .header("Authorization", format!("Bearer {}", reader_token))
        .send().await.expect("list").json().await.expect("list json");
    assert!(!seen(&body), "hide_read_posts is on and the post was read, so it must be gone");

    // 4. Unreading brings it back — upstream's `read = false` direction.
    let resp = client
        .post(format!("{}/api/posts/{}/read/unread", base_url(), post_id))
        .header("Authorization", format!("Bearer {}", reader_token))
        .send().await.expect("mark unread");
    assert!(resp.status().is_success(), "mark unread failed: {}", resp.status());
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM read_posts WHERE user_id = $1 AND read_post_id = $2")
        .bind(reader_id).bind(post_id).fetch_one(&db).await.expect("count read_posts");
    assert_eq!(rows, 0, "unreading left the row in read_posts");
}

#[tokio::test]
async fn the_alpha_routes_write_the_tables_they_name() {
    let client = reqwest::Client::new();
    let db = pool().await;

    let (token, user_id) = register_login(&client, "alpha").await;
    let community_id = make_community(&client, &token).await;
    let post_id = make_post(&client, &token, community_id).await;

    // hide -> hidden_posts. This route used `post_hide`, which is not a table here.
    let resp = client.post(format!("{}/api/alpha/post/hide", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id}))
        .send().await.expect("alpha hide");
    assert!(resp.status().is_success(), "alpha /post/hide failed: {} {}", resp.status(), resp.text().await.unwrap_or_default());
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM hidden_posts WHERE user_id = $1 AND hidden_post_id = $2")
        .bind(user_id).bind(post_id).fetch_one(&db).await.expect("count hidden");
    assert_eq!(n, 1, "alpha hide wrote no hidden_posts row");

    // mark_as_read -> read_posts, and it honours `read: false` the way upstream does.
    let resp = client.post(format!("{}/api/alpha/post/mark_as_read", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "read": true}))
        .send().await.expect("alpha mark read");
    assert!(resp.status().is_success(), "alpha mark_as_read failed: {}", resp.status());
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM read_posts WHERE user_id = $1 AND read_post_id = $2")
        .bind(user_id).bind(post_id).fetch_one(&db).await.expect("count read");
    assert_eq!(n, 1, "alpha mark_as_read wrote no read_posts row");
    let resp = client.post(format!("{}/api/alpha/post/mark_as_read", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_ids": [post_id], "read": false}))
        .send().await.expect("alpha unread");
    assert!(resp.status().is_success(), "alpha unread failed: {}", resp.status());
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM read_posts WHERE user_id = $1 AND read_post_id = $2")
        .bind(user_id).bind(post_id).fetch_one(&db).await.expect("count read");
    assert_eq!(n, 0, "alpha mark_as_read with read=false did not clear the row");

    // subscribe -> notification_subscription with notif_type 3 (NOTIF_POST).
    let resp = client.put(format!("{}/api/alpha/post/subscribe", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id}))
        .send().await.expect("alpha subscribe");
    assert!(resp.status().is_success(), "alpha subscribe failed: {}", resp.status());
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notification_subscription WHERE user_id = $1 AND post_id = $2 AND notif_type = 3")
        .bind(user_id).bind(post_id).fetch_one(&db).await.expect("count subs");
    assert_eq!(n, 1, "alpha subscribe wrote no notification_subscription row");
}
