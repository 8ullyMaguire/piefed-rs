//! Tier 2 alpha Post+PrivateMessage+Upload+Admin integration tests.
//!
//! Requires a running server at PIEFED_TEST_URL (no default) (see tests/integration/api_tests.rs).
//! Each test is independent: it creates its own data with unique names.
//!
//!   cargo test --package ferrisfeed-tests --test t2_alpha_post_pm_tests -- --test-threads=1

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

// ────────────────────────── Helpers ──────────────────────────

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
    assert_eq!(
        reg_resp.status(),
        200,
        "register failed: {}",
        reg_resp.text().await.unwrap_or_default()
    );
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
        .or_else(|| login_body["jwt"].as_str())
        .expect("no token in login response")
        .to_string();

    (username, user_id, token)
}

async fn create_community(client: &reqwest::Client, token: &str, suffix: &str) -> i64 {
    let name = unique(suffix);
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": &name,
            "description": "test community",
        }))
        .send()
        .await
        .expect("create community failed");
    let body: Value = resp.json().await.expect("create community non-JSON");
    // create_community returns flat {id,...}
    body["id"]
        .as_i64()
        .or_else(|| body["community"]["id"].as_i64())
        .expect("no community id")
}

async fn create_post(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
    suffix: &str,
) -> i64 {
    let title = unique(suffix);
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "community_id": community_id,
            "title": &title,
            "body": "test body content",
        }))
        .send()
        .await
        .expect("create post failed");
    let body: Value = resp.json().await.expect("create post non-JSON");
    // create_post returns flat {id,...}
    body["id"].as_i64().expect("no post id")
}

// ────────────────────────── Tests ──────────────────────────

#[tokio::test]
async fn post_crud_lifecycle() {
    let client = reqwest::Client::new();
    let (_, _, token) = register_login(&client, "postcrud").await;
    let comm = create_community(&client, &token, "postcrudcomm").await;

    // create
    let post_id = create_post(&client, &token, comm, "postcrudpost").await;

    // get
    let get_resp = client
        .get(&format!("{}/api/alpha/post", base_url()))
        .query(&[("id", post_id)])
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .expect("get post failed");
    assert_eq!(
        get_resp.status(),
        200,
        "get post: {}",
        get_resp.text().await.unwrap_or_default()
    );
    let get_body: Value = get_resp.json().await.expect("get post non-JSON");
    assert!(
        get_body["post_view"]["id"].is_number(),
        "post_view.id missing: {}",
        get_body
    );

    // list
    let list_resp = client
        .get(&format!("{}/api/alpha/post/list", base_url()))
        .query(&[("community_id", comm), ("max", 10)])
        .send()
        .await
        .expect("list posts failed");
    assert_eq!(list_resp.status(), 200);
    let list_body: Value = list_resp.json().await.expect("list posts non-JSON");
    assert!(
        list_body["posts"].is_array(),
        "posts missing: {}",
        list_body
    );
    assert!(
        list_body["posts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"].as_i64() == Some(post_id)),
        "created post not in list"
    );

    // like
    let like_resp = client
        .post(&format!("{}/api/alpha/post/like", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "score": 1}))
        .send()
        .await
        .expect("like post failed");
    assert_eq!(
        like_resp.status(),
        200,
        "like post: {}",
        like_resp.text().await.unwrap_or_default()
    );

    // save
    let save_resp = client
        .put(&format!("{}/api/alpha/post/save", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "save": true}))
        .send()
        .await
        .expect("save post failed");
    assert_eq!(
        save_resp.status(),
        200,
        "save post: {}",
        save_resp.text().await.unwrap_or_default()
    );

    // report
    let report_resp = client
        .post(&format!("{}/api/alpha/post/report", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "reason": "test report"}))
        .send()
        .await
        .expect("report post failed");
    assert_eq!(
        report_resp.status(),
        200,
        "report post: {}",
        report_resp.text().await.unwrap_or_default()
    );

    // delete
    let del_resp = client
        .post(&format!("{}/api/alpha/post/delete", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id}))
        .send()
        .await
        .expect("delete post failed");
    assert_eq!(
        del_resp.status(),
        200,
        "delete post: {}",
        del_resp.text().await.unwrap_or_default()
    );
}

#[tokio::test]
async fn post_report_list_and_resolve() {
    let client = reqwest::Client::new();
    let (_, _, token) = register_login(&client, "postrep").await;
    let comm = create_community(&client, &token, "postrepcomm").await;
    let post_id = create_post(&client, &token, comm, "postreppost").await;

    // report the post
    let report_resp = client
        .post(&format!("{}/api/alpha/post/report", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "reason": "spam"}))
        .send()
        .await
        .expect("report post failed");
    assert_eq!(report_resp.status(), 200);

    // list reports
    let list_resp = client
        .get(&format!("{}/api/alpha/post/report/list", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .expect("report list failed");
    assert_eq!(
        list_resp.status(),
        200,
        "report list: {}",
        list_resp.text().await.unwrap_or_default()
    );
    let list_body: Value = list_resp.json().await.expect("report list non-JSON");
    assert!(
        list_body["reports"].is_array(),
        "reports missing: {}",
        list_body
    );
    assert!(
        list_body["reports"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["post_report"]["post_id"].as_i64() == Some(post_id)),
        "report not in list: {}",
        list_body
    );
    let report_id = list_body["reports"][0]["post_report"]["id"]
        .as_i64()
        .unwrap();

    // resolve
    let resolve_resp = client
        .put(&format!("{}/api/alpha/post/report/resolve", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"report_id": report_id, "resolved": true}))
        .send()
        .await
        .expect("resolve report failed");
    assert_eq!(
        resolve_resp.status(),
        200,
        "resolve report: {}",
        resolve_resp.text().await.unwrap_or_default()
    );
}

#[tokio::test]
async fn private_message_flow() {
    let client = reqwest::Client::new();
    let (_, sender_id, sender_token) = register_login(&client, "pmsender").await;
    let (_, recipient_id, recipient_token) = register_login(&client, "pmrecip").await;

    // send
    let send_resp = client
        .post(&format!("{}/api/alpha/private_message", base_url()))
        .header("Authorization", format!("Bearer {}", sender_token))
        .json(&json!({
            "recipient_id": recipient_id.parse::<i64>().unwrap(),
            "content": "hello pm test",
        }))
        .send()
        .await
        .expect("send PM failed");
    assert_eq!(
        send_resp.status(),
        200,
        "send PM: {}",
        send_resp.text().await.unwrap_or_default()
    );

    // recipient list
    let list_resp = client
        .get(&format!("{}/api/alpha/private_message/list", base_url()))
        .header("Authorization", format!("Bearer {}", recipient_token))
        .send()
        .await
        .expect("PM list failed");
    assert_eq!(
        list_resp.status(),
        200,
        "PM list: {}",
        list_resp.text().await.unwrap_or_default()
    );
    let list_body: Value = list_resp.json().await.expect("PM list non-JSON");
    assert!(
        list_body["private_messages"].is_array(),
        "private_messages missing: {}",
        list_body
    );
    assert!(
        list_body["private_messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["private_message"]["content"] == "hello pm test"),
        "PM not in recipient list: {}",
        list_body
    );

    // mark_as_read
    let msg_id = list_body["private_messages"][0]["private_message"]["id"]
        .as_i64()
        .unwrap();
    let read_resp = client
        .post(&format!(
            "{}/api/alpha/private_message/mark_as_read",
            base_url()
        ))
        .header("Authorization", format!("Bearer {}", recipient_token))
        .json(&json!({"private_message_id": msg_id, "read": true}))
        .send()
        .await
        .expect("mark PM read failed");
    assert_eq!(
        read_resp.status(),
        200,
        "mark PM read: {}",
        read_resp.text().await.unwrap_or_default()
    );

    // delete (sender can delete their own message)
    let del_resp = client
        .post(&format!("{}/api/alpha/private_message/delete", base_url()))
        .header("Authorization", format!("Bearer {}", sender_token))
        .json(&json!({"private_message_id": msg_id, "deleted": true}))
        .send()
        .await
        .expect("delete PM failed");
    assert_eq!(
        del_resp.status(),
        200,
        "delete PM: {}",
        del_resp.text().await.unwrap_or_default()
    );
}

#[tokio::test]
async fn upload_image_and_delete() {
    let client = reqwest::Client::new();
    let (_, _, token) = register_login(&client, "uploader").await;

    // multipart upload
    let part = reqwest::multipart::Part::bytes(b"fake-image-bytes".to_vec())
        .file_name("test.png")
        .mime_str("image/png")
        .expect("mime");
    let form = reqwest::multipart::Form::new().part("file", part);
    let up_resp = client
        .post(&format!("{}/api/alpha/upload/image", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .multipart(form)
        .send()
        .await
        .expect("upload failed");
    assert_eq!(
        up_resp.status(),
        200,
        "upload: {}",
        up_resp.text().await.unwrap_or_default()
    );
    let up_body: Value = up_resp.json().await.expect("upload non-JSON");
    assert!(
        up_body["file_id"].is_number(),
        "file_id missing: {}",
        up_body
    );
    let file_id = up_body["file_id"].as_i64().unwrap();

    // delete
    let del_resp = client
        .post(&format!("{}/api/alpha/image/delete", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"file_id": file_id}))
        .send()
        .await
        .expect("delete image failed");
    assert_eq!(
        del_resp.status(),
        200,
        "delete image: {}",
        del_resp.text().await.unwrap_or_default()
    );
}

#[tokio::test]
async fn admin_registration_applications() {
    let client = reqwest::Client::new();
    let (_, _, admin_token) = register_login(&client, "adminreg").await;

    // list applications — a normal registered user is NOT admin, so this must 403
    let list_resp = client
        .get(&format!(
            "{}/api/alpha/admin/registration_application/list",
            base_url()
        ))
        .header("Authorization", format!("Bearer {}", admin_token))
        .send()
        .await
        .expect("admin list failed");
    assert_eq!(
        list_resp.status(),
        403,
        "admin list should 403 for non-admin: {}",
        list_resp.text().await.unwrap_or_default()
    );
}
