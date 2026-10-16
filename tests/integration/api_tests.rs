//! Comprehensive integration tests for PieFed-RS API
//!
//! These tests make real HTTP requests against a running server at PIEFED_TEST_URL (no default).
//! Each test is independent: it creates its own data and does not depend on
//! results from other tests.  Run with:
//!
//!   cargo test --package ferrisfeed-tests --test integration_tests -- --test-threads=1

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

// ══════════════════════════════════════════════════════════════
// Helper functions
// ══════════════════════════════════════════════════════════════

/// Generate a unique string using timestamp + PID for test isolation.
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

/// Register a new user and return (username, user_id).
async fn register_user(client: &reqwest::Client, suffix: &str) -> (String, String) {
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
    let body: Value = resp
        .json()
        .await
        .unwrap_or_else(|_| panic!("register returned non-JSON for user {}", username));
    let user_id = body["user_id"]
        .as_i64()
        .or_else(|| body["user_id"].as_str().and_then(|s| s.parse::<i64>().ok()))
        .unwrap_or_else(|| panic!("no user_id in register response: {:?}", body))
        .to_string();
    (username, user_id)
}

/// Register a user and return the JWT token.
async fn register_and_get_token(client: &reqwest::Client, suffix: &str) -> String {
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
    let body: Value = resp.json().await.expect("register returned non-JSON");
    body["token"]
        .as_str()
        .expect("no token in register response")
        .to_string()
}

/// Register and login a user, returning (username, user_id, token).
async fn register_login(client: &reqwest::Client, suffix: &str) -> (String, String, String) {
    let username = unique(suffix);
    let reg_resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
            "password": "pass123456"
        }))
        .send()
        .await
        .expect("register failed");
    let reg_body: Value = reg_resp.json().await.expect("register non-JSON");
    let user_id = reg_body["user_id"]
        .as_i64()
        .or_else(|| {
            reg_body["user_id"]
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
        })
        .unwrap()
        .to_string();

    let login_resp = client
        .post(&format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": &username, "password": "pass123456"}))
        .send()
        .await
        .expect("login failed");
    let login_body: Value = login_resp.json().await.expect("login non-JSON");
    let token = login_body["token"]
        .as_str()
        .expect("no token in login response")
        .to_string();

    (username, user_id, token)
}

/// Create a community with the given token and return the full response body.
async fn create_community_with_token(client: &reqwest::Client, token: &str, suffix: &str) -> Value {
    let name = unique(suffix);
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": format!("Test Community {}", suffix),
            "description": format!("Description for {}", suffix)
        }))
        .send()
        .await
        .expect("create community failed");
    assert!(
        resp.status().is_success(),
        "create community failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    resp.json().await.unwrap()
}

/// Create a community (no auth needed for legacy endpoints) and return the body.
async fn create_community(client: &reqwest::Client) -> Value {
    let name = unique("comm");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .json(&json!({
            "name": &name,
            "title": "Test Community",
            "description": "A community for testing"
        }))
        .send()
        .await
        .expect("create community failed");
    assert!(
        resp.status().is_success(),
        "create community failed: {}",
        resp.status()
    );
    resp.json().await.unwrap()
}

/// Create a post with a token and return the response body.
async fn create_post_with_token(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
    suffix: &str,
) -> Value {
    let title = unique(suffix);
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": &title,
            "body": format!("Body of post {}", suffix),
            "community_id": community_id
        }))
        .send()
        .await
        .expect("create post failed");
    assert!(
        resp.status().is_success(),
        "create post failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    resp.json().await.unwrap()
}

/// Create a comment with a token and return the response body.
async fn create_comment_with_token(
    client: &reqwest::Client,
    token: &str,
    post_id: i64,
    suffix: &str,
) -> Value {
    let body_text = format!("Comment body {}", suffix);
    let resp = client
        .post(&format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "post_id": post_id,
            "body": &body_text
        }))
        .send()
        .await
        .expect("create comment failed");
    assert!(
        resp.status().is_success(),
        "create comment failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    resp.json().await.unwrap()
}

/// Extract user_id from a register response Value.
fn extract_user_id(body: &Value) -> String {
    body["user_id"]
        .as_i64()
        .or_else(|| body["user_id"].as_str().and_then(|s| s.parse::<i64>().ok()))
        .expect("no user_id")
        .to_string()
}

/// Extract id from a community/post/comment response Value.
fn extract_id(body: &Value, field: &str) -> i64 {
    body[field].as_i64().unwrap_or_else(|| {
        body[field]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or_else(|| panic!("field '{}' not found or not an id: {:?}", field, body))
    })
}

// ══════════════════════════════════════════════════════════════
// Health
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_health_endpoint() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/health", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["status"], "ok");
    assert_eq!(body["name"], "PieFed-RS");
    assert!(body["version"].is_string());
}

// ══════════════════════════════════════════════════════════════
// Auth
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_register_user() {
    let client = reqwest::Client::new();
    let username = unique("regtest");
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
            "password": "pass123456"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(
        !extract_user_id(&body).is_empty(),
        "register should return a user_id"
    );
    assert_eq!(body["username"], username);
    assert!(
        body["token"].is_string(),
        "register should return a JWT token"
    );
}

#[tokio::test]
async fn test_login_user() {
    let client = reqwest::Client::new();
    let username = unique("logintest");
    // Register first
    let reg_resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
            "password": "pass123456"
        }))
        .send()
        .await
        .unwrap();
    assert!(reg_resp.status().is_success());

    // Login
    let resp = client
        .post(&format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": &username, "password": "pass123456"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["username"], username);
    assert!(body["token"].is_string());
    assert!(!body["token"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn test_login_wrong_password() {
    let client = reqwest::Client::new();
    let username = unique("wrongpw");
    // Register
    client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
            "password": "pass123456"
        }))
        .send()
        .await
        .unwrap();

    // Attempt login with wrong password
    let resp = client
        .post(&format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": &username, "password": "wrongpassword"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);
}

#[tokio::test]
async fn test_me_requires_auth() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/auth/me", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);
}

#[tokio::test]
async fn test_me_with_valid_token() {
    let client = reqwest::Client::new();
    let (username, _user_id, token) = register_login(&client, "meuser").await;
    let resp = client
        .get(&format!("{}/api/auth/me", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["username"], username);
    assert!(
        body["user_id"].as_i64().is_some() || body["user_id"].as_str().is_some(),
        "user_id should be present"
    );
}

// ══════════════════════════════════════════════════════════════
// Community
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_community() {
    let client = reqwest::Client::new();
    let (username, _user_id, token) = register_login(&client, "commcreator").await;
    let name = unique("commcreate");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": "My Test Community",
            "description": "A community created for testing"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["name"], name);
    assert_eq!(body["title"], "My Test Community");
    assert_eq!(body["description"], "A community created for testing");
    // Owner should be the creating user
    let owner_id = body["owner_id"].as_i64().unwrap();
    assert_eq!(owner_id, _user_id.parse::<i64>().unwrap());
}

#[tokio::test]
async fn test_list_communities() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "listcomm").await;
    // Create at least one community
    create_community_with_token(&client, &token, "listcomm").await;

    let resp = client
        .get(&format!("{}/api/communities", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    // Response shape: { communities: [...], total: N }
    assert!(
        body["communities"].is_array(),
        "response should have 'communities' array"
    );
    let communities = body["communities"].as_array().unwrap();
    assert!(
        !communities.is_empty(),
        "should have at least one community"
    );
    assert!(body["total"].as_i64().unwrap() >= 1);
    // Each community should have at least id and name
    assert!(communities[0]["id"].is_number());
    assert!(communities[0]["name"].is_string());
}

#[tokio::test]
async fn test_get_community_by_name() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "getcomm").await;
    let comm = create_community_with_token(&client, &token, "getcomm").await;
    let comm_name = comm["name"].as_str().unwrap();

    let resp = client
        .get(&format!(
            "{}/api/communities/by-name/{}",
            base_url(),
            comm_name
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["name"], comm_name);
    assert_eq!(body["title"], comm["title"]);
}

#[tokio::test]
async fn test_join_community() {
    let client = reqwest::Client::new();
    // User A creates community
    let (_a_name, _a_id, token_a) = register_login(&client, "commjoin_a").await;
    let comm = create_community_with_token(&client, &token_a, "commjoin").await;
    let comm_id = extract_id(&comm, "id");

    // User B joins the community
    let (_b_name, _b_id, token_b) = register_login(&client, "commjoin_b").await;
    let resp = client
        .post(&format!("{}/api/communities/{}/join", base_url(), comm_id))
        .header("Authorization", format!("Bearer {}", token_b))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["success"], true);
}

#[tokio::test]
async fn test_leave_community() {
    let client = reqwest::Client::new();
    // User A creates community
    let (_a_name, _a_id, token_a) = register_login(&client, "commleave_a").await;
    let comm = create_community_with_token(&client, &token_a, "commleave").await;
    let comm_id = extract_id(&comm, "id");

    // User B joins
    let (_b_name, _b_id, token_b) = register_login(&client, "commleave_b").await;
    client
        .post(&format!("{}/api/communities/{}/join", base_url(), comm_id))
        .header("Authorization", format!("Bearer {}", token_b))
        .send()
        .await
        .unwrap();

    // User B leaves
    let resp = client
        .post(&format!("{}/api/communities/{}/leave", base_url(), comm_id))
        .header("Authorization", format!("Bearer {}", token_b))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["success"], true);
}

// ══════════════════════════════════════════════════════════════
// Post
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_post() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "postcreator").await;
    let comm = create_community_with_token(&client, &token, "postcomm").await;
    let comm_id = extract_id(&comm, "id");

    let post_title = unique("PostTitle");
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": &post_title,
            "body": "This is the post body",
            "community_id": comm_id
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let post: Value = resp.json().await.unwrap();
    assert_eq!(post["title"], post_title);
    assert_eq!(post["body"], "This is the post body");
    assert_eq!(post["community_id"], comm_id);
    assert!(post["id"].is_number());
}

#[tokio::test]
async fn test_list_posts() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "listposts").await;
    let comm = create_community_with_token(&client, &token, "listpostscomm").await;
    let comm_id = extract_id(&comm, "id");

    // Create a few posts
    for i in 0..3 {
        create_post_with_token(&client, &token, comm_id, &format!("listpost{}", i)).await;
    }

    let resp = client
        .get(&format!("{}/api/posts", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    // Response shape: { posts: [...], total: N, page: N, per_page: N }
    assert!(
        body["posts"].is_array(),
        "response should have 'posts' array"
    );
    let posts = body["posts"].as_array().unwrap();
    assert!(posts.len() >= 3, "should have at least 3 posts");
    assert!(body["total"].as_i64().unwrap() >= 3);
}

#[tokio::test]
async fn test_get_post() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "getpost").await;
    let comm = create_community_with_token(&client, &token, "getpostcomm").await;
    let comm_id = extract_id(&comm, "id");

    let post = create_post_with_token(&client, &token, comm_id, "getpost").await;
    let post_id = extract_id(&post, "id");

    let resp = client
        .get(&format!("{}/api/posts/{}", base_url(), post_id))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["id"], post_id);
    assert_eq!(body["title"], post["title"]);
    assert_eq!(body["community_id"], comm_id);
}

#[tokio::test]
async fn test_edit_post() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "editpost").await;
    let comm = create_community_with_token(&client, &token, "editpostcomm").await;
    let comm_id = extract_id(&comm, "id");

    let post = create_post_with_token(&client, &token, comm_id, "editpost").await;
    let post_id = extract_id(&post, "id");

    let new_title = unique("EditedTitle");
    let resp = client
        .post(&format!("{}/api/posts/{}", base_url(), post_id))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": &new_title,
            "body": "Updated body text"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["title"], new_title);
    assert_eq!(body["body"], "Updated body text");
}

#[tokio::test]
async fn test_delete_post() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "delpost").await;
    let comm = create_community_with_token(&client, &token, "delpostcomm").await;
    let comm_id = extract_id(&comm, "id");

    let post = create_post_with_token(&client, &token, comm_id, "delpost").await;
    let post_id = extract_id(&post, "id");

    let resp = client
        .delete(&format!("{}/api/posts/{}", base_url(), post_id))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["message"], "Post deleted");

    // Verify the post is no longer visible
    let resp = client
        .get(&format!("{}/api/posts/{}", base_url(), post_id))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
}

// ══════════════════════════════════════════════════════════════
// Comment
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_comment() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "commcreator").await;
    let comm = create_community_with_token(&client, &token, "commentcomm").await;
    let comm_id = extract_id(&comm, "id");

    let post = create_post_with_token(&client, &token, comm_id, "commentpost").await;
    let post_id = extract_id(&post, "id");

    let comment_body = unique("Test comment body");
    let resp = client
        .post(&format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "post_id": post_id,
            "body": &comment_body
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["body"], comment_body);
    assert_eq!(body["post_id"], post_id);
    assert!(body["id"].is_number());
}

#[tokio::test]
async fn test_list_comments() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "listcomment").await;
    let comm = create_community_with_token(&client, &token, "listcommentcomm").await;
    let comm_id = extract_id(&comm, "id");

    let post = create_post_with_token(&client, &token, comm_id, "listcommentpost").await;
    let post_id = extract_id(&post, "id");

    // Create a few comments
    for i in 0..3 {
        create_comment_with_token(&client, &token, post_id, &format!("listcmt{}", i)).await;
    }

    let resp = client
        .get(&format!("{}/api/comments?post_id={}", base_url(), post_id))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    // Response shape: { comments: [...], total: N, page: N, per_page: N }
    assert!(
        body["comments"].is_array(),
        "response should have 'comments' array"
    );
    let comments = body["comments"].as_array().unwrap();
    assert!(comments.len() >= 3, "should have at least 3 comments");
    assert!(body["total"].as_i64().unwrap() >= 3);
}

#[tokio::test]
async fn test_edit_comment() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "editcmt").await;
    let comm = create_community_with_token(&client, &token, "editcmtcomm").await;
    let comm_id = extract_id(&comm, "id");

    let post = create_post_with_token(&client, &token, comm_id, "editcmtpost").await;
    let post_id = extract_id(&post, "id");

    let comment = create_comment_with_token(&client, &token, post_id, "editcmt").await;
    let comment_id = extract_id(&comment, "id");

    let new_body = unique("Edited comment body");
    let resp = client
        .post(&format!("{}/api/comments/{}", base_url(), comment_id))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"body": &new_body}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["body"], new_body);
}

#[tokio::test]
async fn test_delete_comment() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "delcmt").await;
    let comm = create_community_with_token(&client, &token, "delcmtcomm").await;
    let comm_id = extract_id(&comm, "id");

    let post = create_post_with_token(&client, &token, comm_id, "delcmtpost").await;
    let post_id = extract_id(&post, "id");

    let comment = create_comment_with_token(&client, &token, post_id, "delcmt").await;
    let comment_id = extract_id(&comment, "id");

    let resp = client
        .delete(&format!("{}/api/comments/{}", base_url(), comment_id))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["success"], true);
}

// ══════════════════════════════════════════════════════════════
// Voting
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_vote_post() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "voteauthor").await;
    let comm = create_community_with_token(&client, &token, "votecomm").await;
    let comm_id = extract_id(&comm, "id");

    let post = create_post_with_token(&client, &token, comm_id, "votepost").await;
    let post_id = extract_id(&post, "id");

    // Upvote
    let resp = client
        .post(&format!("{}/api/votes/post", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "value": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["score"], 1);
    assert_eq!(body["user_vote"], 1);

    // Upvote again (toggle off)
    let resp = client
        .post(&format!("{}/api/votes/post", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "value": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["score"], 0);
    assert_eq!(body["user_vote"], 0);
}

#[tokio::test]
async fn test_vote_comment() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "votecmtauthor").await;
    let comm = create_community_with_token(&client, &token, "votecmtcomm").await;
    let comm_id = extract_id(&comm, "id");

    let post = create_post_with_token(&client, &token, comm_id, "votecmtpost").await;
    let post_id = extract_id(&post, "id");

    let comment = create_comment_with_token(&client, &token, post_id, "votecmt").await;
    let comment_id = extract_id(&comment, "id");

    // Upvote comment
    let resp = client
        .post(&format!("{}/api/votes/comment", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"comment_id": comment_id, "value": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["score"], 1);
    assert_eq!(body["user_vote"], 1);

    // Downvote (switch vote)
    let resp = client
        .post(&format!("{}/api/votes/comment", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"comment_id": comment_id, "value": -1}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["score"], -1);
    assert_eq!(body["user_vote"], -1);
}

// ══════════════════════════════════════════════════════════════
// Notifications
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_notifications_empty() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "notifempty").await;

    let resp = client
        .get(&format!("{}/api/notifications", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    // Response shape: { notifications: [...], total: N, unread_count: N }
    assert!(
        body["notifications"].is_array(),
        "response should have 'notifications' array"
    );
    let notifications = body["notifications"].as_array().unwrap();
    assert!(
        notifications.is_empty(),
        "fresh user should have no notifications"
    );
    assert_eq!(body["total"], 0);
    assert_eq!(body["unread_count"], 0);
}

#[tokio::test]
async fn test_mark_all_read() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "markread").await;

    // Mark all as read (even if empty, should succeed)
    let resp = client
        .post(&format!("{}/api/notifications/read-all", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["success"], true);

    // Verify unread count is 0
    let resp = client
        .get(&format!("{}/api/notifications/unread-count", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["count"], 0);
}

// ══════════════════════════════════════════════════════════════
// Search
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_search_posts() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "searchauthor").await;
    let comm = create_community_with_token(&client, &token, "searchcomm").await;
    let comm_id = extract_id(&comm, "id");

    // Create a post with a unique searchable title
    let unique_title = format!("Rust Programming {}", unique("Guide"));
    client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": &unique_title,
            "body": "Learn Rust step by step",
            "community_id": comm_id
        }))
        .send()
        .await
        .unwrap();

    // Give the search vector a moment (search uses tsvector which may have
    // slight propagation delay, but for same-connection inserts it should
    // be immediate).
    let resp = client
        .get(&format!("{}/api/search?q={}", base_url(), "rust"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    // Response shape: { posts: [...], comments: [...], communities: [...], users: [...], total: {...} }
    assert!(
        body["posts"].is_array(),
        "search response should have 'posts' array"
    );
    assert!(
        body["communities"].is_array(),
        "search response should have 'communities' array"
    );
    assert!(
        body["total"].is_object(),
        "search response should have 'total' object"
    );
    // The post we created should be in the results
    let posts = body["posts"].as_array().unwrap();
    assert!(
        posts.iter().any(|p| {
            p["title"]
                .as_str()
                .map(|t| t.contains("Rust Programming"))
                .unwrap_or(false)
        }),
        "search results should include our 'Rust Programming' post"
    );
}

// ══════════════════════════════════════════════════════════════
// Profile
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_get_profile() {
    let client = reqwest::Client::new();
    let (username, _user_id, token) = register_login(&client, "profileuser").await;

    let resp = client
        .get(&format!("{}/api/users/{}", base_url(), username))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["username"], username);
    assert!(
        body["post_count"].is_number(),
        "profile should include post_count"
    );
    assert!(
        body["reply_count"].is_number(),
        "profile should include reply_count"
    );
    assert!(
        body["reputation"].is_number(),
        "profile should include reputation"
    );
    assert!(
        body["num_followers"].is_number(),
        "profile should include num_followers"
    );
}

#[tokio::test]
async fn test_follow_user() {
    let client = reqwest::Client::new();
    // User A follows User B
    let (_a_name, _a_id, token_a) = register_login(&client, "follow_a").await;
    let (b_name, _b_id, _token_b) = register_login(&client, "follow_b").await;

    let resp = client
        .post(&format!("{}/api/users/{}/follow", base_url(), b_name))
        .header("Authorization", format!("Bearer {}", token_a))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["following"], true);

    // Verify the profile shows the follow relationship
    let resp = client
        .get(&format!("{}/api/users/{}", base_url(), b_name))
        .header("Authorization", format!("Bearer {}", token_a))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let profile: Value = resp.json().await.unwrap();
    assert_eq!(profile["is_following"], true);
}

// ══════════════════════════════════════════════════════════════
// Admin
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_admin_settings_require_admin() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "nonadmin").await;

    // A regular user should NOT be able to access admin settings
    let resp = client
        .get(&format!("{}/api/admin/settings", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        403,
        "non-admin should get 403 for admin/settings"
    );
}

// ══════════════════════════════════════════════════════════════
// Additional coverage: auth edge cases and cross-cutting flows
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_register_duplicate_username() {
    let client = reqwest::Client::new();
    let name = unique("dupuser");
    // First registration succeeds
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &name,
            "email": format!("{}@test.com", name),
            "password": "pass123456"
        }))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success());

    // Second registration with same username should fail
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &name,
            "email": format!("other@test.com{}", name),
            "password": "pass123456"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 409);
}

#[tokio::test]
async fn test_register_short_password() {
    let client = reqwest::Client::new();
    let name = unique("shortpw");
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &name,
            "email": format!("{}@test.com", name),
            "password": "short"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 422);
}

#[tokio::test]
async fn test_community_list_has_structured_response() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/communities", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    // Verify the paginated response shape
    assert!(body.get("communities").is_some());
    assert!(body.get("total").is_some());
    let communities = body["communities"].as_array().unwrap();
    if let Some(first) = communities.first() {
        // Each community should have the key fields
        assert!(first.get("id").is_some());
        assert!(first.get("name").is_some());
        assert!(first.get("title").is_some());
        assert!(first.get("subscriptions_count").is_some());
    }
}

#[tokio::test]
async fn test_post_list_has_paginated_response() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/posts", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body.get("posts").is_some());
    assert!(body.get("total").is_some());
    assert!(body.get("page").is_some());
    assert!(body.get("per_page").is_some());
}

#[tokio::test]
async fn test_notification_list_requires_auth() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/notifications", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "notifications should require auth");
}

#[tokio::test]
async fn test_follow_user_not_found() {
    let client = reqwest::Client::new();
    let (_username, _user_id, token) = register_login(&client, "follownotfound").await;
    let resp = client
        .post(&format!(
            "{}/api/users/{}/follow",
            base_url(),
            "nonexistent_user_xyz999"
        ))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
}

#[tokio::test]
async fn test_get_nonexistent_post() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/posts/999999999", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
}

#[tokio::test]
async fn test_community_join_requires_auth() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/communities/1/join", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "join should require auth");
}

#[tokio::test]
async fn test_full_lifecycle_create_post_comment_vote() {
    let client = reqwest::Client::new();

    // 1. Create user
    let (_username, _user_id, token) = register_login(&client, "lifecycle").await;

    // 2. Create community
    let comm = create_community_with_token(&client, &token, "lifecyclecomm").await;
    let comm_id = extract_id(&comm, "id");

    // 3. Create post
    let post = create_post_with_token(&client, &token, comm_id, "lifecyclepost").await;
    let post_id = extract_id(&post, "id");

    // 4. Create comment
    let comment = create_comment_with_token(&client, &token, post_id, "lifecyclecomment").await;
    let comment_id = extract_id(&comment, "id");

    // 5. Vote on post
    let resp = client
        .post(&format!("{}/api/votes/post", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "value": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let vote_body: Value = resp.json().await.unwrap();
    assert_eq!(vote_body["score"], 1);

    // 6. Vote on comment
    let resp = client
        .post(&format!("{}/api/votes/comment", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"comment_id": comment_id, "value": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let vote_body: Value = resp.json().await.unwrap();
    assert_eq!(vote_body["score"], 1);

    // 7. Verify post shows the comment
    let resp = client
        .get(&format!("{}/api/comments?post_id={}", base_url(), post_id))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let comments_body: Value = resp.json().await.unwrap();
    let comments = comments_body["comments"].as_array().unwrap();
    assert!(
        comments.iter().any(|c| c["id"] == comment_id),
        "comments list should contain our comment"
    );

    // 8. Delete the comment
    let resp = client
        .delete(&format!("{}/api/comments/{}", base_url(), comment_id))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    // 9. Delete the post
    let resp = client
        .delete(&format!("{}/api/posts/{}", base_url(), post_id))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
}
