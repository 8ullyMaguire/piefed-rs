//! Integration tests for ferrisfeed API
//!
//! Run: cargo test --package ferrisfeed-tests --test integration_tests -- --test-threads=1

use reqwest;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

const BASE_URL: &str = "http://localhost:8099";

fn unique(suffix: &str) -> String {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let pid = std::process::id();
    format!("{}_{}_{:x}", suffix, pid, ts as u64)
}

async fn register_user(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let resp = client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
            "password": "pass123456"
        }))
        .send().await.expect("register failed");
    let body: Value = resp.json().await.expect(&format!("register returned non-JSON for user {}", username));
    let user_id = body["user_id"].as_str().unwrap().to_string();
    (username, user_id)
}

async fn create_community(client: &reqwest::Client) -> Value {
    let name = unique("comm");
    let resp = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": &name, "title": "Test Community"}))
        .send().await.expect("create community failed");
    assert!(resp.status().is_success(), "create community failed: {}", resp.status());
    resp.json().await.unwrap()
}

async fn create_post(client: &reqwest::Client, community_id: &str, author_id: &str) -> Value {
    let title = unique("Post");
    let resp = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({
            "title": &title,
            "body": "Post body",
            "community_id": community_id,
            "author_id": author_id
        }))
        .send().await.expect("create post failed");
    let status = resp.status();
    let body = resp.text().await.unwrap();
    assert!(status.is_success(), "create post failed: {}", body);
    serde_json::from_str(&body).unwrap()
}

// ══════════════════════════════════════════════════════════════
// Health
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_health_endpoint() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/health", BASE_URL)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["status"], "ok");
    assert_eq!(body["name"], "FerrisFeed");
    assert!(body["version"].is_string());
}

// ══════════════════════════════════════════════════════════════
// Auth
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_register_user() {
    let client = reqwest::Client::new();
    let (_username, user_id) = register_user(&client, "reguser").await;
    assert!(!user_id.is_empty());
}

#[tokio::test]
async fn test_login_user() {
    let client = reqwest::Client::new();
    let (username, _) = register_user(&client, "loginuser").await;
    let resp = client.post(&format!("{}/api/auth/login", BASE_URL))
        .json(&json!({"username": &username, "password": "pass123456"}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["username"], username);
    assert!(body["token"].is_string());
}

#[tokio::test]
async fn test_login_wrong_password() {
    let client = reqwest::Client::new();
    let (username, _) = register_user(&client, "wrongpw").await;
    let resp = client.post(&format!("{}/api/auth/login", BASE_URL))
        .json(&json!({"username": &username, "password": "wrongpassword"}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 401);
}

// ══════════════════════════════════════════════════════════════
// Communities
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_community() {
    let client = reqwest::Client::new();
    let name = unique("comm");
    let resp = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": &name, "title": "Test Community", "description": "A community for testing"}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["name"], name);
    assert_eq!(body["title"], "Test Community");
}

#[tokio::test]
async fn test_list_communities() {
    let client = reqwest::Client::new();
    create_community(&client).await;
    let resp = client.get(&format!("{}/api/communities", BASE_URL)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let body: Vec<Value> = resp.json().await.unwrap();
    assert!(!body.is_empty());
    assert!(body[0]["id"].is_string());
}

#[tokio::test]
async fn test_community_settings() {
    let client = reqwest::Client::new();
    let community = create_community(&client).await;
    let cid = community["id"].as_str().unwrap();
    let resp = client.get(&format!("{}/api/communities/{}/settings", BASE_URL, cid)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let settings: Value = resp.json().await.unwrap();
    assert_eq!(settings["name"], community["name"]);
}

// ══════════════════════════════════════════════════════════════
// Posts
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_post() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "postauthor").await;
    let community = create_community(&client).await;
    let resp = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({"title": "Test Post Title", "body": "This is the body", "community_id": community["id"], "author_id": &user_id}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let post: Value = resp.json().await.unwrap();
    assert_eq!(post["title"], "Test Post Title");
    assert_eq!(post["author_id"], user_id);
}

#[tokio::test]
async fn test_list_posts() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "listposts").await;
    let community = create_community(&client).await;
    create_post(&client, community["id"].as_str().unwrap(), &user_id).await;
    let resp = client.get(&format!("{}/api/posts", BASE_URL)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let posts: Vec<Value> = resp.json().await.unwrap();
    assert!(!posts.is_empty());
    assert!(posts[0]["title"].is_string());
}

#[tokio::test]
async fn test_move_post() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "moveauthor").await;
    let comm1 = create_community(&client).await;
    let comm2 = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": unique("dest"), "title": "Dest"}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    let post = create_post(&client, comm1["id"].as_str().unwrap(), &user_id).await;
    let resp = client.post(&format!("{}/api/posts/move", BASE_URL))
        .json(&json!({"post_id": post["id"], "to_community_id": comm2["id"], "moderator_id": &user_id}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["moved"], true);
}

// ══════════════════════════════════════════════════════════════
// Voting
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_vote_on_post() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "voteauthor").await;
    let community = create_community(&client).await;
    let post = create_post(&client, community["id"].as_str().unwrap(), &user_id).await;
    let resp = client.post(&format!("{}/api/vote", BASE_URL))
        .json(&json!({"post_id": post["id"], "value": 1, "user_id": &user_id}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["score"], 1);
}

// ══════════════════════════════════════════════════════════════
// Comments
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_comment() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "commentauthor").await;
    let community = create_community(&client).await;
    let post = create_post(&client, community["id"].as_str().unwrap(), &user_id).await;
    let resp = client.post(&format!("{}/api/comments", BASE_URL))
        .json(&json!({"post_id": post["id"], "body": "Great post!", "author_id": &user_id}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let comment: Value = resp.json().await.unwrap();
    assert_eq!(comment["body"], "Great post!");
    assert_eq!(comment["author_id"], user_id);
}

#[tokio::test]
async fn test_list_comments() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "listcomments").await;
    let community = create_community(&client).await;
    let post = create_post(&client, community["id"].as_str().unwrap(), &user_id).await;
    let comment_resp = client.post(&format!("{}/api/comments", BASE_URL))
        .json(&json!({"post_id": post["id"], "body": "Test comment", "author_id": &user_id}))
        .send().await.unwrap();
    assert!(comment_resp.status().is_success(), "create comment failed: {}", comment_resp.status());
    let resp = client.get(&format!("{}/api/comments?post_id={}", BASE_URL, post["id"].as_str().unwrap())).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let comments: Vec<Value> = resp.json().await.unwrap();
    assert!(!comments.is_empty(), "List returned empty array");
    assert_eq!(comments[0]["body"], "Test comment");
}

// ══════════════════════════════════════════════════════════════
// Search
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_search() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "searchauthor").await;
    let community = create_community(&client).await;
    client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({"title": "Rust Programming Guide", "body": "Learn Rust step by step", "community_id": community["id"], "author_id": &user_id}))
        .send().await.unwrap();
    let resp = client.get(&format!("{}/api/search?q=rust", BASE_URL)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert!(result["posts"].is_array());
    assert!(result["communities"].is_array());
}

// ══════════════════════════════════════════════════════════════
// Reactions
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_emoji_reaction() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "reactionauthor").await;
    let community = create_community(&client).await;
    let post = create_post(&client, community["id"].as_str().unwrap(), &user_id).await;
    let resp = client.post(&format!("{}/api/reactions", BASE_URL))
        .json(&json!({"target_type": "post", "target_id": post["id"], "emoji": "👍", "user_id": &user_id}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["count"], 1);
    assert_eq!(result["user_reacted"], true);
    // Toggle off
    let resp = client.post(&format!("{}/api/reactions", BASE_URL))
        .json(&json!({"target_type": "post", "target_id": post["id"], "emoji": "👍", "user_id": &user_id}))
        .send().await.unwrap();
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["count"], 0);
}

// ══════════════════════════════════════════════════════════════
// Polls
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_poll() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "pollauthor").await;
    let community = create_community(&client).await;
    let post = create_post(&client, community["id"].as_str().unwrap(), &user_id).await;
    let resp = client.post(&format!("{}/api/polls", BASE_URL))
        .json(&json!({"post_id": post["id"], "question": "Favorite language?", "options": ["Rust", "Go", "Python"]}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let poll: Value = resp.json().await.unwrap();
    assert_eq!(poll["question"], "Favorite language?");
    assert_eq!(poll["options"].as_array().unwrap().len(), 3);
}

// ══════════════════════════════════════════════════════════════
// Favorites
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_toggle_favorite() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "favauthor").await;
    let community = create_community(&client).await;
    let post = create_post(&client, community["id"].as_str().unwrap(), &user_id).await;
    let resp = client.post(&format!("{}/api/favorites", BASE_URL))
        .json(&json!({"target_type": "post", "target_id": post["id"], "user_id": &user_id}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["favorited"], true);
    let resp = client.post(&format!("{}/api/favorites", BASE_URL))
        .json(&json!({"target_type": "post", "target_id": post["id"], "user_id": &user_id}))
        .send().await.unwrap();
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["favorited"], false);
}

// ══════════════════════════════════════════════════════════════
// Profiles & Following
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_get_profile() {
    let client = reqwest::Client::new();
    let (username, _) = register_user(&client, "profile").await;
    let resp = client.get(&format!("{}/api/user/{}", BASE_URL, username)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let profile: Value = resp.json().await.unwrap();
    assert_eq!(profile["username"], username);
    assert!(profile["post_count"].is_number());
}

#[tokio::test]
async fn test_follow_user() {
    let client = reqwest::Client::new();
    let (_, user1_id) = register_user(&client, "follower").await;
    let (user2, _) = register_user(&client, "followed").await;
    let resp = client.post(&format!("{}/api/user/{}/follow?user_id={}", BASE_URL, user2, user1_id)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["following"], true);
}

// ══════════════════════════════════════════════════════════════
// Notifications
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_list_notifications() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/notifications", BASE_URL)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let n: Vec<Value> = resp.json().await.unwrap();
    assert!(n.is_empty() || n[0].is_object());
}

// ══════════════════════════════════════════════════════════════
// Tags
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_and_list_tags() {
    let client = reqwest::Client::new();
    let tag_name = unique("tag");
    let resp = client.post(&format!("{}/api/tags", BASE_URL))
        .json(&json!({"name": &tag_name}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let tag: Value = resp.json().await.unwrap();
    assert_eq!(tag["name"], tag_name);
    let resp = client.get(&format!("{}/api/tags", BASE_URL)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let tags: Vec<Value> = resp.json().await.unwrap();
    assert!(!tags.is_empty());
}

// ══════════════════════════════════════════════════════════════
// Events
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_event() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "eventauthor").await;
    let community = create_community(&client).await;
    let resp = client.post(&format!("{}/api/events", BASE_URL))
        .json(&json!({
            "title": "Rust Meetup",
            "body": "Monthly Rust meetup",
            "community_id": community["id"],
            "event_start": "2099-12-25T18:00:00Z",
            "location": "Online",
            "author_id": &user_id
        }))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let event: Value = resp.json().await.unwrap();
    assert_eq!(event["title"], "Rust Meetup");
}

// ══════════════════════════════════════════════════════════════
// Modlog
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_modlog() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/modlog", BASE_URL)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let entries: Vec<Value> = resp.json().await.unwrap();
    assert!(entries.is_empty() || entries[0].is_object());
}

// ══════════════════════════════════════════════════════════════
// Instance Blocking
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_instance_blocking() {
    let client = reqwest::Client::new();
    let domain = unique("evil.example");
    let resp = client.post(&format!("{}/api/admin/instance/block", BASE_URL))
        .json(&json!({"domain": &domain, "reason": "Spam"}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["blocked"], true);
    let resp = client.get(&format!("{}/api/admin/instance/blocks", BASE_URL)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let blocks: Vec<Value> = resp.json().await.unwrap();
    assert!(blocks.iter().any(|b| b.as_str() == Some(&domain) || b == &json!(domain)));
}

// ══════════════════════════════════════════════════════════════
// Hashtags
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_trending_hashtags() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/hashtags/trending", BASE_URL)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let h: Vec<Value> = resp.json().await.unwrap();
    assert!(h.is_empty() || h[0].is_object());
}

// ══════════════════════════════════════════════════════════════
// Scheduled Posts
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_schedule_post() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "schedauthor").await;
    let community = create_community(&client).await;
    let resp = client.post(&format!("{}/api/posts/schedule", BASE_URL))
        .json(&json!({
            "title": "Scheduled Post",
            "body": "This will be posted later",
            "community_id": community["id"],
            "scheduled_at": "2099-12-25T10:00:00Z",
            "author_id": &user_id
        }))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let post: Value = resp.json().await.unwrap();
    assert_eq!(post["title"], "Scheduled Post");
    assert_eq!(post["status"], "pending");
}

// ══════════════════════════════════════════════════════════════
// ActivityPub / WebFinger
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_webfinger() {
    let client = reqwest::Client::new();
    let (username, _) = register_user(&client, "wfuser").await;
    let resp = client.get(&format!("{}/.well-known/webfinger?resource=acct:{}@example.com", BASE_URL, username))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let wf: Value = resp.json().await.unwrap();
    assert_eq!(wf["subject"], format!("acct:{}@example.com", username));
    assert!(wf["links"].is_array());
}

#[tokio::test]
async fn test_activitypub_actor() {
    let client = reqwest::Client::new();
    let (username, _) = register_user(&client, "apuser").await;
    let resp = client.get(&format!("{}/user/{}", BASE_URL, username))
        .header("Accept", "application/activity+json")
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let actor: Value = resp.json().await.unwrap();
    assert_eq!(actor["type"], "Person");
    assert!(actor["inbox"].as_str().unwrap().contains("/inbox"));
}

// ══════════════════════════════════════════════════════════════
// RSS Feeds
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_rss_feed() {
    let client = reqwest::Client::new();
    let name = unique("rsscomm");
    client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": &name, "title": "RSS Community"}))
        .send().await.unwrap();
    let resp = client.get(&format!("{}/community/{}/rss", BASE_URL, name)).send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let ct = resp.headers().get("content-type").unwrap().to_str().unwrap();
    assert!(ct.contains("html") || ct.contains("xml") || ct.contains("text"));
    let body = resp.text().await.unwrap();
    assert!(body.contains("<rss"));
}

// ══════════════════════════════════════════════════════════════
// User Settings
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_user_settings() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/settings", BASE_URL)).send().await.unwrap();
    assert!(resp.status().is_success() || resp.status().as_u16() == 404);
}

#[tokio::test]
async fn test_update_profile_with_pronouns() {
    let client = reqwest::Client::new();
    let (_, user_id) = register_user(&client, "pronoun").await;
    let resp = client.post(&format!("{}/api/user/settings/profile", BASE_URL))
        .json(&json!({"display_name": "Test User", "bio": "I love Rust", "pronouns": "they/them", "user_id": &user_id}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let profile: Value = resp.json().await.unwrap();
    assert_eq!(profile["pronouns"], "they/them");
    assert_eq!(profile["display_name"], "Test User");
}

// ══════════════════════════════════════════════════════════════
// Chat
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_conversation() {
    let client = reqwest::Client::new();
    let resp = client.post(&format!("{}/api/chat/conversations", BASE_URL))
        .json(&json!({"participant_ids": ["user-1", "user-2"]}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let conv: Value = resp.json().await.unwrap();
    assert!(conv["id"].is_string());
    assert!(conv["participants"].is_array());
}

#[tokio::test]
async fn test_send_chat_message() {
    let client = reqwest::Client::new();
    let conv = client.post(&format!("{}/api/chat/conversations", BASE_URL))
        .json(&json!({"participant_ids": ["user-1"]}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    let resp = client.post(&format!("{}/api/chat/messages", BASE_URL))
        .json(&json!({"conversation_id": conv["id"], "body": "Hello from the test!"}))
        .send().await.unwrap();
    assert_eq!(resp.status(), 200);
    let msg: Value = resp.json().await.unwrap();
    assert_eq!(msg["body"], "Hello from the test!");
}

// ══════════════════════════════════════════════════════════════
// Video Upload
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_video_upload_endpoint_exists() {
    let client = reqwest::Client::new();
    let resp = client.post(&format!("{}/api/video", BASE_URL)).send().await.unwrap();
    assert_ne!(resp.status().as_u16(), 404);
}
