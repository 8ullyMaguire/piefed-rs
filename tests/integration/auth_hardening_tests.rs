//! Auth hardening integration tests for PieFed-RS API.
//!
//! Covers:
//!  - unauthenticated mutation -> 401 (representative handlers)
//!  - logout revokes the JWT (subsequent requests rejected)
//!  - password reset round-trip
//!  - email verification round-trip
//!
//! Requires a running server at PIEFED_TEST_URL (no default) (PORT env supported).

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

/// Register a user, returning (username, email, token).
async fn register_user(client: &reqwest::Client, suffix: &str) -> (String, String, String) {
    let username = unique(suffix);
    let email = format!("{}@test.com", username);
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": &email,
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
    (username, email, token)
}

// ══════════════════════════════════════════════════════════════
// Unauthenticated mutations -> 401
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_post_requires_auth() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .json(&json!({
            "title": "No auth post",
            "community_id": 1,
            "body": "should be rejected"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "create_post without auth must be 401");
}

#[tokio::test]
async fn test_delete_post_requires_auth() {
    let client = reqwest::Client::new();
    let resp = client
        .delete(&format!("{}/api/posts/1", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "delete_post without auth must be 401");
}

#[tokio::test]
async fn test_create_comment_requires_auth() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/comments", base_url()))
        .json(&json!({
            "post_id": 1,
            "body": "no auth comment"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        401,
        "create_comment without auth must be 401"
    );
}

#[tokio::test]
async fn test_join_community_requires_auth() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/communities/1/join", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        401,
        "join community without auth must be 401"
    );
}

#[tokio::test]
async fn test_upload_avatar_requires_auth() {
    let client = reqwest::Client::new();
    // Auth is checked before the multipart body is parsed, so a plain POST
    // (even without a file part) must be rejected with 401.
    let resp = client
        .post(&format!("{}/api/users/me/avatar", base_url()))
        .header("content-type", "multipart/form-data; boundary=xyz")
        .body("--xyz\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\n\r\nfake\r\n--xyz--\r\n")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "upload_avatar without auth must be 401");
}
#[tokio::test]
async fn test_bookmark_requires_auth() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/posts/1/bookmark", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "bookmark without auth must be 401");
}

// ══════════════════════════════════════════════════════════════
// Logout / revocation
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_logout_revokes_token() {
    let client = reqwest::Client::new();
    let (_username, _email, token) = register_user(&client, "logout").await;

    // Token works before logout
    let resp = client
        .get(&format!("{}/api/auth/me", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "token should work before logout");

    // Logout
    let resp = client
        .post(&format!("{}/api/auth/logout", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "logout should succeed");

    // Old token now rejected
    let resp = client
        .get(&format!("{}/api/auth/me", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "revoked token must be rejected");

    // A fresh login still works
    let resp = client
        .post(&format!("{}/api/auth/login", base_url()))
        .json(&json!({
            "username": &_username,
            "password": "pass123456"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "fresh login after logout should work");
}

#[tokio::test]
async fn test_logout_requires_auth() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/auth/logout", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "logout without auth must be 401");
}

// ══════════════════════════════════════════════════════════════
// Password reset
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_password_reset_round_trip() {
    let client = reqwest::Client::new();
    let (username, email, _token) = register_user(&client, "pwreset").await;

    // Request reset -> get token back (dev port returns it)
    let resp = client
        .post(&format!("{}/api/auth/reset-password-request", base_url()))
        .json(&json!({ "email": &email }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "reset request should succeed");
    let body: Value = resp.json().await.unwrap();
    let reset_token = body["token"]
        .as_str()
        .expect("reset request should return a token")
        .to_string();

    // Reset with new password
    let resp = client
        .post(&format!("{}/api/auth/reset-password", base_url()))
        .json(&json!({
            "token": &reset_token,
            "new_password": "newpass98765"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "reset password should succeed");

    // Login with new password works
    let resp = client
        .post(&format!("{}/api/auth/login", base_url()))
        .json(&json!({
            "username": &username,
            "password": "newpass98765"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "login with new password should work");

    // Old password no longer works
    let resp = client
        .post(&format!("{}/api/auth/login", base_url()))
        .json(&json!({
            "username": &username,
            "password": "pass123456"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401, "old password should be rejected");
}

#[tokio::test]
async fn test_password_reset_bad_token() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/auth/reset-password", base_url()))
        .json(&json!({
            "token": "not-a-valid-token",
            "new_password": "newpass98765"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400, "bad reset token must be rejected");
}

#[tokio::test]
async fn test_password_reset_unknown_email_no_token() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/auth/reset-password-request", base_url()))
        .json(&json!({ "email": "nobody@nowhere.invalid" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "reset request must not leak user existence"
    );
    let body: Value = resp.json().await.unwrap();
    assert!(
        body["token"].is_null(),
        "unknown email must not return a reset token"
    );
}

// ══════════════════════════════════════════════════════════════
// Email verification
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_email_verification_round_trip() {
    let client = reqwest::Client::new();
    let (username, email, _token) = register_user(&client, "emailver").await;

    // Request verification -> get token back
    let resp = client
        .post(&format!("{}/api/auth/verify-email-request", base_url()))
        .json(&json!({ "email": &email }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "verify request should succeed");
    let body: Value = resp.json().await.unwrap();
    let verify_token = body["token"]
        .as_str()
        .expect("verify request should return a token")
        .to_string();

    // Verify
    let resp = client
        .post(&format!("{}/api/auth/verify-email", base_url()))
        .json(&json!({ "token": &verify_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "verify email should succeed");

    // Login still works
    let resp = client
        .post(&format!("{}/api/auth/login", base_url()))
        .json(&json!({
            "username": &username,
            "password": "pass123456"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "login after verification should work");
}

#[tokio::test]
async fn test_email_verification_bad_token() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/auth/verify-email", base_url()))
        .json(&json!({ "token": "definitely-not-real" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        400,
        "bad verification token must be rejected"
    );
}
