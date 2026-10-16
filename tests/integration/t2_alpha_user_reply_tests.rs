//! Tier 2 integration tests for /api/alpha — User + Comment.
//!
//! Requires a running server at PIEFED_TEST_URL (no default) (PORT env supported) with the
//! alpha_user_reply router wired under /api/alpha.

use serde_json::{json, Value};
use std::env;

fn base_url() -> String {
    // PIEFED_TEST_URL is the canonical way in; PORT is accepted because this
    // file predates it. There is no 8006 fallback: the binary defaults to that
    // port and an unrelated service holds it on the build host, so falling
    // back silently tests the wrong server.
    if let Ok(url) = env::var("PIEFED_TEST_URL") {
        return url;
    }
    match env::var("PORT") {
        Ok(p) => format!("http://localhost:{p}"),
        Err(_) => panic!(
            "Set PIEFED_TEST_URL (e.g. http://localhost:8099) or PORT to a \
             running ferrisfeed-backend. See README."
        ),
    }
}

fn unique(prefix: &str) -> String {
    // Millisecond resolution collides reliably under a parallel run: every test that starts in
    // the same millisecond gets one name. Nanoseconds plus a counter do not.
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{}_{}_{:x}_{}",
        prefix,
        std::process::id(),
        ts as u64,
        N.fetch_add(1, Ordering::Relaxed)
    )
}

async fn register(client: &reqwest::Client, username: &str) -> String {
    let resp = client
        .post(format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": username,
            "email": format!("{username}@example.com"),
            "password": "password123"
        }))
        .send()
        .await
        .expect("register failed");
    assert!(
        resp.status().is_success(),
        "register failed: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.expect("non-JSON register");
    v["token"].as_str().expect("no token").to_string()
}

async fn create_community(client: &reqwest::Client, name: &str, token: &str) -> Value {
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "name": name,
            "title": name,
            "description": "test community"
        }))
        .send()
        .await
        .expect("create community failed");
    assert!(
        resp.status().is_success(),
        "create community failed: {}",
        resp.text().await.unwrap_or_default()
    );
    resp.json().await.expect("non-JSON community")
}

async fn create_post(
    client: &reqwest::Client,
    community_id: i64,
    title: &str,
    token: &str,
) -> Value {
    let resp = client
        .post(format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "community_id": community_id,
            "title": title,
            "body": "post body"
        }))
        .send()
        .await
        .expect("create post failed");
    assert!(
        resp.status().is_success(),
        "create post failed: {}",
        resp.text().await.unwrap_or_default()
    );
    resp.json().await.expect("non-JSON post")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn alpha_user_me_roundtrip() {
    let client = reqwest::Client::new();
    let name = unique("meuser");
    let token = register(&client, &name).await;
    let resp = client
        .get(format!("{}/api/alpha/user/me", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "user/me not 200: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.unwrap();
    assert_eq!(
        v["person_view"]["person"]["user_name"],
        json!(name),
        "wrong username"
    );
}

#[tokio::test]
async fn alpha_user_get_by_name() {
    let client = reqwest::Client::new();
    let name = unique("getuser");
    let _ = register(&client, &name).await;
    let resp = client
        .get(format!("{}/api/alpha/user?name={}", base_url(), name))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "user get not 200: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.unwrap();
    assert_eq!(
        v["person_view"]["person"]["user_name"],
        json!(name),
        "wrong username"
    );
}

#[tokio::test]
async fn alpha_user_login_logout() {
    let client = reqwest::Client::new();
    let name = unique("loginuser");
    let token = register(&client, &name).await;
    // login via alpha
    let resp = client
        .post(format!("{}/api/alpha/user/login", base_url()))
        .json(&json!({"username": name, "password": "password123"}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "login not 200: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.unwrap();
    assert!(v["jwt"].is_string(), "no jwt in login response");
    // logout via alpha
    let resp = client
        .post(format!("{}/api/alpha/user/logout", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .unwrap();
    assert!(
        resp.status().is_success(),
        "logout failed: {}",
        resp.text().await.unwrap_or_default()
    );
}

#[tokio::test]
async fn alpha_user_unread_count() {
    let client = reqwest::Client::new();
    let name = unique("unreaduser");
    let token = register(&client, &name).await;
    let resp = client
        .get(format!("{}/api/alpha/user/unread_count", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "unread_count not 200");
    let v: Value = resp.json().await.unwrap();
    assert!(v["replies"].is_number(), "replies missing");
}

#[tokio::test]
async fn alpha_user_block_unblock() {
    let client = reqwest::Client::new();
    let a = unique("blocker");
    let b = unique("blockee");
    let ta = register(&client, &a).await;
    let tb = register(&client, &b).await;
    // find b's id
    let v: Value = client
        .get(format!("{}/api/alpha/user?name={}", base_url(), b))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let b_id = v["person_view"]["person"]["id"].as_i64().expect("no b id");
    // block
    let resp = client
        .post(format!("{}/api/alpha/user/block", base_url()))
        .header("Authorization", format!("Bearer {ta}"))
        .json(&json!({"block": true, "person_id": b_id}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "block failed: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.unwrap();
    assert_eq!(v["blocked"], json!(true), "blocked not true");
    // unblock
    let resp = client
        .post(format!("{}/api/alpha/user/block", base_url()))
        .header("Authorization", format!("Bearer {ta}"))
        .json(&json!({"block": false, "person_id": b_id}))
        .send()
        .await
        .unwrap();
    assert!(
        resp.status().is_success(),
        "unblock failed: {}",
        resp.text().await.unwrap_or_default()
    );
    let _ = tb;
}

#[tokio::test]
async fn alpha_comment_crud_flow() {
    let client = reqwest::Client::new();
    let u = unique("cmtuser");
    let token = register(&client, &u).await;
    let comm = create_community(&client, &unique("cmtcomm"), &token).await;
    let comm_id = comm["id"].as_i64().expect("no community id");
    let post = create_post(&client, comm_id, &unique("cmtpost"), &token).await;
    let post_id = post["id"].as_i64().expect("no post id");
    // create comment
    let resp = client
        .post(format!("{}/api/alpha/comment", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "content": "first comment"}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "create comment failed: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.unwrap();
    let cid = v["comment_view"]["comment"]["id"]
        .as_i64()
        .expect("no comment id");
    // get
    let resp = client
        .get(format!("{}/api/alpha/comment?id={}", base_url(), cid))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "get comment failed");
    let v: Value = resp.json().await.unwrap();
    assert_eq!(
        v["comment_view"]["comment"]["content"],
        json!("first comment")
    );
    // list
    let resp = client
        .get(format!(
            "{}/api/alpha/comment/list?post_id={}",
            base_url(),
            post_id
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "comment list failed");
    let v: Value = resp.json().await.unwrap();
    assert!(v["comments"].is_array(), "comments not array");
    assert!(!v["comments"].as_array().unwrap().is_empty(), "no comments");
    // edit
    let resp = client
        .put(format!("{}/api/alpha/comment", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"comment_id": cid, "content": "edited comment"}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "edit comment failed: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.unwrap();
    assert_eq!(
        v["comment_view"]["comment"]["content"],
        json!("edited comment")
    );
    // delete
    let resp = client
        .post(format!("{}/api/alpha/comment/delete", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"comment_id": cid}))
        .send()
        .await
        .unwrap();
    assert!(
        resp.status().is_success(),
        "delete comment failed: {}",
        resp.text().await.unwrap_or_default()
    );
}

#[tokio::test]
async fn alpha_comment_like() {
    let client = reqwest::Client::new();
    let u = unique("likeuser");
    let token = register(&client, &u).await;
    let comm = create_community(&client, &unique("likecomm"), &token).await;
    let comm_id = comm["id"].as_i64().unwrap();
    let post = create_post(&client, comm_id, &unique("likepost"), &token).await;
    let post_id = post["id"].as_i64().unwrap();
    let v: Value = client
        .post(format!("{}/api/alpha/comment", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "content": "like me"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cid = v["comment_view"]["comment"]["id"].as_i64().unwrap();
    let resp = client
        .post(format!("{}/api/alpha/comment/like", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"comment_id": cid, "score": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "like failed: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.unwrap();
    assert_eq!(v["comment_view"]["my_vote"], json!(1), "my_vote not 1");
    // revert with score 0
    let resp = client
        .post(format!("{}/api/alpha/comment/like", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"comment_id": cid, "score": 0}))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success(), "revert like failed");
    let v: Value = resp.json().await.unwrap();
    assert!(
        v["comment_view"]["my_vote"].is_null() || v["comment_view"]["my_vote"] == json!(0),
        "vote not reverted"
    );
}

#[tokio::test]
async fn alpha_comment_report() {
    let client = reqwest::Client::new();
    let u = unique("repuser");
    let token = register(&client, &u).await;
    let comm = create_community(&client, &unique("repcomm"), &token).await;
    let comm_id = comm["id"].as_i64().unwrap();
    let post = create_post(&client, comm_id, &unique("reppost"), &token).await;
    let post_id = post["id"].as_i64().unwrap();
    let v: Value = client
        .post(format!("{}/api/alpha/comment", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "content": "bad content"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cid = v["comment_view"]["comment"]["id"].as_i64().unwrap();
    let resp = client
        .post(format!("{}/api/alpha/comment/report", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"comment_id": cid, "reason": "spam"}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        200,
        "report failed: {}",
        resp.text().await.unwrap_or_default()
    );
    // list reports
    let resp = client
        .get(format!("{}/api/alpha/comment/report/list", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "report list failed");
    let v: Value = resp.json().await.unwrap();
    assert!(v["reports"].is_array(), "reports not array");
    assert!(!v["reports"].as_array().unwrap().is_empty(), "no reports");
}

#[tokio::test]
async fn alpha_verify_credentials() {
    let client = reqwest::Client::new();
    let u = unique("verifyuser");
    let token = register(&client, &u).await;
    let resp = client
        .post(format!("{}/api/alpha/user/verify_credentials", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "verify_credentials not 200");
    let v: Value = resp.json().await.unwrap();
    assert_eq!(v["person_view"]["person"]["user_name"], json!(u));
}

#[tokio::test]
async fn alpha_user_follow_unfollow() {
    let client = reqwest::Client::new();
    let a = unique("followa");
    let b = unique("followb");
    let ta = register(&client, &a).await;
    let _tb = register(&client, &b).await;
    let v: Value = client
        .get(format!("{}/api/alpha/user?name={}", base_url(), b))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let b_id = v["person_view"]["person"]["id"].as_i64().unwrap();
    let resp = client
        .post(format!("{}/api/alpha/user/follow", base_url()))
        .header("Authorization", format!("Bearer {ta}"))
        .json(&json!({"person_id": b_id}))
        .send()
        .await
        .unwrap();
    assert!(
        resp.status().is_success(),
        "follow failed: {}",
        resp.text().await.unwrap_or_default()
    );
    let resp = client
        .post(format!("{}/api/alpha/user/unfollow", base_url()))
        .header("Authorization", format!("Bearer {ta}"))
        .json(&json!({"person_id": b_id}))
        .send()
        .await
        .unwrap();
    assert!(
        resp.status().is_success(),
        "unfollow failed: {}",
        resp.text().await.unwrap_or_default()
    );
}

#[tokio::test]
async fn alpha_user_notifications() {
    let client = reqwest::Client::new();
    let u = unique("notifuser");
    let token = register(&client, &u).await;
    let resp = client
        .get(format!("{}/api/alpha/user/notifications", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "notifications not 200");
    let v: Value = resp.json().await.unwrap();
    assert!(v["items"].is_array(), "items not array");
    assert!(v["counts"]["unread"].is_number(), "unread missing");
}

// The moderator's reply-collapse toggle (upstream post_reply_options.html). A moderator
// may undo the author-based stamp a reply got at insert; nobody else may, and the change
// is what a reader then sees.
#[tokio::test]
async fn a_moderator_can_change_a_replys_collapsibility() {
    let client = reqwest::Client::new();
    // The community's creator is its OWNER, which is one of the two halves of the one
    // moderator rule -- so this also pins that the owner branch admits them.
    let owner = register(&client, &unique("modowner")).await;
    let comm = create_community(&client, &unique("modcomm"), &owner).await;
    let comm_id = comm["id"].as_i64().expect("no community id");
    let post = create_post(&client, comm_id, &unique("modpost"), &owner).await;
    let post_id = post["id"].as_i64().expect("no post id");

    // Someone who is not the post's author replies. At insert their reply IS
    // collapsible, which is the fact this route exists to let a moderator change.
    let other = register(&client, &unique("modother")).await;
    let resp = client
        .post(format!("{}/api/alpha/comment", base_url()))
        .header("Authorization", format!("Bearer {other}"))
        .json(&json!({"post_id": post_id, "content": "a reply from someone else"}))
        .send()
        .await
        .expect("reply failed");
    assert_eq!(
        resp.status(),
        200,
        "create reply: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.expect("non-JSON reply");
    let cid = v["comment_view"]["comment"]["id"]
        .as_i64()
        .expect("no comment id");

    // An ordinary user may not change it.
    let resp = client
        .post(format!("{}/api/alpha/comment/collapsible", base_url()))
        .header("Authorization", format!("Bearer {other}"))
        .json(&json!({"comment_id": cid, "collapsible": false}))
        .send()
        .await
        .expect("toggle failed");
    assert_eq!(
        resp.status(),
        403,
        "an ordinary user changed a reply's collapsibility: {}",
        resp.text().await.unwrap_or_default()
    );

    // The moderator may, and the response says what the stored fact now is.
    let resp = client
        .post(format!("{}/api/alpha/comment/collapsible", base_url()))
        .header("Authorization", format!("Bearer {owner}"))
        .json(&json!({"comment_id": cid, "collapsible": false}))
        .send()
        .await
        .expect("moderator toggle failed");
    assert_eq!(
        resp.status(),
        200,
        "moderator toggle: {}",
        resp.text().await.unwrap_or_default()
    );
    let v: Value = resp.json().await.expect("non-JSON toggle response");
    assert_eq!(v["collapsible"], json!(false), "response: {v}");

    // And the change reaches a reader: this is the difference between a working toggle
    // and a row nobody reads. The check is deliberately shape-agnostic (a substring on
    // the body) because this test's business is the FACT changing, not where the field
    // sits in the view -- the collapse suite already pins the reader-facing shape.
    let resp = client
        .get(format!("{}/api/alpha/comment?id={}", base_url(), cid))
        .send()
        .await
        .expect("get comment failed");
    assert_eq!(resp.status(), 200, "get comment failed");
    let body = resp.text().await.expect("body");
    assert!(
        body.contains("\"collapsible\":false"),
        "the moderator's change is not visible to a reader: {body}"
    );
}
