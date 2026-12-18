//! pyfedi v1.9.8 parity — the delta from daaaff92 (v1.9.0 baseline) to
//! origin/main 15a20f87 (v1.9.8 tag c8559de5).
//!
//! | test | proves |
//! |---|---|
//! | `non_toggling_post_votes_keep_the_same_direction` | repeating /post/upvote or /post/downvote leaves the vote in place (unlike /post/like), flipping changes the vote and the tally exactly, emoji is stored |
//! | `non_toggling_comment_votes_keep_the_same_direction` | same rule on /comment/upvote|downvote, and post_reply counters move |
//! | `downvote_refused_by_community_mode_is_a_noop` | the community's `downvote_accept_mode = -1` blocks the new downvote route without an error response (upstream returns the post view) |
//!
//! Run: PIEFED_TEST_URL=http://localhost:8099 DATABASE_URL=... \
//!   cargo test --package ferrisfeed-tests --test v198_tests -- --test-threads=1

use serde_json::{json, Value};
use sqlx::PgPool;

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect("PIEFED_TEST_URL must point at a running backend")
}

fn unique(suffix: &str) -> String {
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
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database");
    PgPool::connect(&url).await.expect("connect to test database")
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("http client")
}

async fn register(client: &reqwest::Client, db: &PgPool, suffix: &str) -> (i64, String) {
    let username = unique(suffix);
    let password = "piefed-test-pw-1";
    let resp = client
        .post(format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@example.org", username),
            "password": password
        }))
        .send()
        .await
        .expect("register failed");
    assert!(resp.status().is_success(), "register: {}", resp.status());
    let resp = client
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": username, "password": password}))
        .send()
        .await
        .expect("login failed");
    let body: Value = resp.json().await.expect("login json");
    let token = body["token"].as_str().expect("token").to_string();
    let id: i64 = sqlx::query_scalar(r#"SELECT id FROM "user" WHERE user_name = $1"#)
        .bind(&username)
        .fetch_one(db)
        .await
        .expect("user id");
    (id, token)
}

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "name": unique("v198c"),
            "title": "v1.9.8 parity",
            "description": "delta tests"
        }))
        .send()
        .await
        .expect("create community");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "community ({status}): {body}");
    body["id"]
        .as_i64()
        .or_else(|| body["community"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id in {body}"))
}

async fn create_post(client: &reqwest::Client, token: &str, community_id: i64) -> i64 {
    let resp = client
        .post(format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "title": unique("v198p"),
            "community_id": community_id,
            "body": "vote target"
        }))
        .send()
        .await
        .expect("create post");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "post ({status}): {body}");
    body["id"]
        .as_i64()
        .unwrap_or_else(|| panic!("no post id in {body}"))
}

async fn create_reply(client: &reqwest::Client, token: &str, post_id: i64) -> i64 {
    let resp = client
        .post(format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "body": unique("v198r")}))
        .send()
        .await
        .expect("create reply");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "reply ({status}): {body}");
    body["id"]
        .as_i64()
        .or_else(|| body["comment"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no reply id in {body}"))
}

async fn vote(
    client: &reqwest::Client,
    token: &str,
    path: &str,
    body: Value,
) -> Value {
    let resp = client
        .post(format!("{}/api/alpha/{path}", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&body)
        .send()
        .await
        .expect("vote request");
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    assert!(
        status.is_success(),
        "POST /api/alpha/{path} -> {status}: {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

#[tokio::test]
async fn non_toggling_post_votes_keep_the_same_direction() {
    let db = pool().await;
    let client = client();
    let (author_id, author_token) = register(&client, &db, "v198pa").await;
    let (voter_id, voter_token) = register(&client, &db, "v198pv").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;
    let _ = author_id;

    vote(&client, &voter_token, "post/upvote", json!({"post_id": post_id})).await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, p.score, p.up_votes, p.down_votes FROM post_vote v \
         JOIN post p ON p.id = v.post_id WHERE v.user_id = $1 AND v.post_id = $2",
    )
    .bind(voter_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("vote row after first upvote");
    assert_eq!((value, score, up, down), (1, 1, 1, 0));

    // Repeating the same direction must NOT remove the vote.
    vote(&client, &voter_token, "post/upvote", json!({"post_id": post_id})).await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, p.score, p.up_votes, p.down_votes FROM post_vote v \
         JOIN post p ON p.id = v.post_id WHERE v.user_id = $1 AND v.post_id = $2",
    )
    .bind(voter_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("vote row after repeated upvote");
    assert_eq!((value, score, up, down), (1, 1, 1, 0));

    // Downvote flips it; the tally moves by 2 with both counters kept exact.
    vote(&client, &voter_token, "post/downvote", json!({"post_id": post_id})).await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, p.score, p.up_votes, p.down_votes FROM post_vote v \
         JOIN post p ON p.id = v.post_id WHERE v.user_id = $1 AND v.post_id = $2",
    )
    .bind(voter_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("vote row after flip");
    assert_eq!((value, score, up, down), (-1, -1, 0, 1));

    // Repeating the downvote leaves it.
    vote(&client, &voter_token, "post/downvote", json!({"post_id": post_id})).await;
    let (value, score): (i32, i32) = sqlx::query_as(
        "SELECT v.value, p.score FROM post_vote v JOIN post p ON p.id = v.post_id \
         WHERE v.user_id = $1 AND v.post_id = $2",
    )
    .bind(voter_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("vote row after repeated downvote");
    assert_eq!((value, score), (-1, -1));

    // Emoji is accepted on the vote body and stored; upvote returns to +1.
    vote(
        &client,
        &voter_token,
        "post/upvote",
        json!({"post_id": post_id, "emoji": "🚀", "private": true}),
    )
    .await;
    let (value, emoji): (i32, Option<String>) =
        sqlx::query_as("SELECT value, emoji FROM post_vote WHERE user_id = $1 AND post_id = $2")
            .bind(voter_id)
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("vote row with emoji");
    assert_eq!((value, emoji.as_deref()), (1, Some("🚀")));
}

#[tokio::test]
async fn non_toggling_comment_votes_keep_the_same_direction() {
    let db = pool().await;
    let client = client();
    let (_author_id, author_token) = register(&client, &db, "v198ca").await;
    let (voter_id, voter_token) = register(&client, &db, "v198cv").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;
    let reply_id = create_reply(&client, &author_token, post_id).await;

    vote(
        &client,
        &voter_token,
        "comment/upvote",
        json!({"comment_id": reply_id}),
    )
    .await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, r.score, r.up_votes, r.down_votes FROM post_reply_vote v \
         JOIN post_reply r ON r.id = v.post_reply_id WHERE v.user_id = $1 AND v.post_reply_id = $2",
    )
    .bind(voter_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .expect("reply vote row");
    assert_eq!((value, score, up, down), (1, 1, 1, 0));

    vote(
        &client,
        &voter_token,
        "comment/upvote",
        json!({"comment_id": reply_id}),
    )
    .await;
    let (value, score): (i32, i32) = sqlx::query_as(
        "SELECT v.value, r.score FROM post_reply_vote v \
         JOIN post_reply r ON r.id = v.post_reply_id WHERE v.user_id = $1 AND v.post_reply_id = $2",
    )
    .bind(voter_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .expect("reply vote row repeated");
    assert_eq!((value, score), (1, 1));

    vote(
        &client,
        &voter_token,
        "comment/downvote",
        json!({"comment_id": reply_id}),
    )
    .await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, r.score, r.up_votes, r.down_votes FROM post_reply_vote v \
         JOIN post_reply r ON r.id = v.post_reply_id WHERE v.user_id = $1 AND v.post_reply_id = $2",
    )
    .bind(voter_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .expect("reply vote row flipped");
    assert_eq!((value, score, up, down), (-1, -1, 0, 1));
}

#[tokio::test]
async fn downvote_refused_by_community_mode_is_a_noop() {
    let db = pool().await;
    let client = client();
    let (_author_id, author_token) = register(&client, &db, "v198da").await;
    let (voter_id, voter_token) = register(&client, &db, "v198dv").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    sqlx::query("UPDATE community SET downvote_accept_mode = -1 WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .expect("disable downvotes");
    let _ = vote(
        &client,
        &voter_token,
        "post/downvote",
        json!({"post_id": post_id}),
    )
    .await;
    let votes: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM post_vote WHERE user_id = $1 AND post_id = $2")
            .bind(voter_id)
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("count votes");
    assert_eq!(votes, 0, "mode -1 must refuse the downvote");
    let score: i32 = sqlx::query_scalar("SELECT score FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&db)
        .await
        .expect("post score");
    assert_eq!(score, 0);
}
