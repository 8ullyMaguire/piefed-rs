//! Integration tests for pyfedi-rs API
//! 
//! These tests verify the API endpoints work correctly and match
//! the format expected by the Photon frontend (ThreadlightClient adapter).
//!
//! Run: cargo test --package pyfedi-backend -- --test-threads=1

use reqwest;
use serde_json::{json, Value};

const BASE_URL: &str = "http://localhost:8080";

// ══════════════════════════════════════════════════════════════════════════════
// Health & Version
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_health_endpoint() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/health", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["status"], "ok");
    assert_eq!(body["name"], "pyfedi-rs");
    assert!(body["version"].is_string());
}

// ══════════════════════════════════════════════════════════════════════════════
// Auth
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_register_user() {
    let client = reqwest::Client::new();
    let resp = client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "testuser_1",
            "email": "test1@example.com",
            "password": "securepassword123"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["user_id"].is_string());
    assert_eq!(body["username"], "testuser_1");
    assert!(body["token"].is_string());
}

#[tokio::test]
async fn test_login_user() {
    let client = reqwest::Client::new();
    
    // Register first
    client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "loginuser_1",
            "email": "login1@example.com",
            "password": "securepassword123"
        }))
        .send().await.expect("register failed");

    // Login
    let resp = client.post(&format!("{}/api/auth/login", BASE_URL))
        .json(&json!({
            "username": "loginuser_1",
            "password": "securepassword123"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["username"], "loginuser_1");
    assert!(body["token"].is_string());
}

#[tokio::test]
async fn test_login_wrong_password() {
    let client = reqwest::Client::new();
    
    // Register
    client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "wrongpwuser",
            "email": "wrongpw@example.com",
            "password": "securepassword123"
        }))
        .send().await.expect("register failed");

    // Login with wrong password
    let resp = client.post(&format!("{}/api/auth/login", BASE_URL))
        .json(&json!({
            "username": "wrongpwuser",
            "password": "wrongpassword"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 401);
}

// ══════════════════════════════════════════════════════════════════════════════
// Communities
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_community() {
    let client = reqwest::Client::new();
    let resp = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({
            "name": "test_community_1",
            "title": "Test Community",
            "description": "A community for testing"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["name"], "test_community_1");
    assert_eq!(body["title"], "Test Community");
}

#[tokio::test]
async fn test_list_communities() {
    let client = reqwest::Client::new();
    
    // Create a community first
    client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({
            "name": "list_community_1",
            "title": "List Community"
        }))
        .send().await.expect("create failed");

    let resp = client.get(&format!("{}/api/communities", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let body: Vec<Value> = resp.json().await.unwrap();
    assert!(!body.is_empty());
    // Check structure matches Threadlight format
    let first = &body[0];
    assert!(first["id"].is_string());
    assert!(first["name"].is_string());
}

#[tokio::test]
async fn test_community_settings() {
    let client = reqwest::Client::new();
    
    // Create community
    let create_resp = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({
            "name": "settings_community",
            "title": "Settings Community"
        }))
        .send().await.expect("create failed");
    let community: Value = create_resp.json().await.unwrap();
    let community_id = community["id"].as_str().unwrap();

    // Get settings
    let resp = client.get(&format!("{}/api/communities/{}/settings", BASE_URL, community_id))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let settings: Value = resp.json().await.unwrap();
    assert_eq!(settings["name"], "settings_community");
}

// ══════════════════════════════════════════════════════════════════════════════
// Posts
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_post() {
    let client = reqwest::Client::new();
    
    // Create community
    let comm_resp = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "post_community", "title": "Post Community"}))
        .send().await.expect("create community failed");
    let community: Value = comm_resp.json().await.unwrap();

    // Create post
    let resp = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({
            "title": "Test Post Title",
            "body": "This is the post body",
            "community_id": community["id"]
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let post: Value = resp.json().await.unwrap();
    assert_eq!(post["title"], "Test Post Title");
    assert_eq!(post["body"], "This is the post body");
    assert!(post["id"].is_string());
}

#[tokio::test]
async fn test_list_posts() {
    let client = reqwest::Client::new();
    
    // Create community and post
    let comm_resp = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "list_posts_comm", "title": "List Posts"}))
        .send().await.expect("create community failed");
    let community: Value = comm_resp.json().await.unwrap();

    client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({
            "title": "List Test Post",
            "community_id": community["id"]
        }))
        .send().await.expect("create post failed");

    let resp = client.get(&format!("{}/api/posts", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let posts: Vec<Value> = resp.json().await.unwrap();
    assert!(!posts.is_empty());
    // Check Threadlight-compatible structure
    let first = &posts[0];
    assert!(first["id"].is_string());
    assert!(first["title"].is_string());
}

#[tokio::test]
async fn test_move_post() {
    let client = reqwest::Client::new();
    
    // Create two communities
    let comm1 = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "move_comm_1", "title": "Source Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    let comm2 = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "move_comm_2", "title": "Dest Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    // Create post in comm1
    let post = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({
            "title": "Movable Post",
            "community_id": comm1["id"]
        }))
        .send().await.unwrap().json::<Value>().await.unwrap();

    // Move post to comm2
    let resp = client.post(&format!("{}/api/posts/move", BASE_URL))
        .json(&json!({
            "post_id": post["id"],
            "to_community_id": comm2["id"]
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["moved"], true);
    assert_eq!(result["to_community_id"], comm2["id"]);
}

// ══════════════════════════════════════════════════════════════════════════════
// Voting
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_vote_on_post() {
    let client = reqwest::Client::new();
    
    // Create community and post
    let comm = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "vote_community", "title": "Vote Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    let post = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({"title": "Votable Post", "community_id": comm["id"]}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    // Upvote
    let resp = client.post(&format!("{}/api/vote", BASE_URL))
        .json(&json!({"post_id": post["id"], "value": 1}))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["score"], 1);
    assert_eq!(result["user_vote"], 1);

    // Downvote
    let resp = client.post(&format!("{}/api/vote", BASE_URL))
        .json(&json!({"post_id": post["id"], "value": -1}))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["score"], -1);
}

// ══════════════════════════════════════════════════════════════════════════════
// Comments
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_comment() {
    let client = reqwest::Client::new();
    
    // Setup
    let comm = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "comment_community", "title": "Comment Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    let post = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({"title": "Commentable Post", "community_id": comm["id"]}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    // Create comment
    let resp = client.post(&format!("{}/api/comments", BASE_URL))
        .json(&json!({
            "post_id": post["id"],
            "body": "Great post!"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let comment: Value = resp.json().await.unwrap();
    assert_eq!(comment["body"], "Great post!");
    assert!(comment["id"].is_string());
}

#[tokio::test]
async fn test_list_comments() {
    let client = reqwest::Client::new();
    
    // Setup
    let comm = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "list_comments_comm", "title": "List Comments"}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    let post = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({"title": "Comment List Post", "community_id": comm["id"]}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    // Create comment
    client.post(&format!("{}/api/comments", BASE_URL))
        .json(&json!({"post_id": post["id"], "body": "Test comment"}))
        .send().await.expect("create comment failed");

    // List comments
    let resp = client.get(&format!("{}/api/comments?post_id={}", BASE_URL, post["id"]))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let comments: Vec<Value> = resp.json().await.unwrap();
    assert!(!comments.is_empty());
}

// ══════════════════════════════════════════════════════════════════════════════
// Search
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_search() {
    let client = reqwest::Client::new();
    
    // Create test data
    let comm = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "search_community", "title": "Search Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({
            "title": "Rust Programming Guide",
            "body": "Learn Rust step by step",
            "community_id": comm["id"]
        }))
        .send().await.expect("create post failed");

    // Search
    let resp = client.get(&format!("{}/api/search?q=rust", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert!(result["posts"].is_array());
    assert!(result["communities"].is_array());
}

// ══════════════════════════════════════════════════════════════════════════════
// Reactions
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_emoji_reaction() {
    let client = reqwest::Client::new();
    
    let comm = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "reaction_community", "title": "Reaction Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    let post = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({"title": "Reactable Post", "community_id": comm["id"]}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    // React with thumbs up
    let resp = client.post(&format!("{}/api/reactions", BASE_URL))
        .json(&json!({
            "target_type": "post",
            "target_id": post["id"],
            "emoji": "👍"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["emoji"], "👍");
    assert_eq!(result["count"], 1);
    assert_eq!(result["user_reacted"], true);

    // Toggle off
    let resp = client.post(&format!("{}/api/reactions", BASE_URL))
        .json(&json!({
            "target_type": "post",
            "target_id": post["id"],
            "emoji": "👍"
        }))
        .send().await.expect("request failed");
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["count"], 0);
    assert_eq!(result["user_reacted"], false);
}

// ══════════════════════════════════════════════════════════════════════════════
// Polls
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_poll() {
    let client = reqwest::Client::new();
    
    let comm = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "poll_community", "title": "Poll Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    let post = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({"title": "Poll Post", "community_id": comm["id"]}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    let resp = client.post(&format!("{}/api/polls", BASE_URL))
        .json(&json!({
            "post_id": post["id"],
            "question": "What's your favorite language?",
            "options": ["Rust", "Go", "Python"]
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let poll: Value = resp.json().await.unwrap();
    assert_eq!(poll["question"], "What's your favorite language?");
    assert!(poll["options"].is_array());
    assert_eq!(poll["options"].as_array().unwrap().len(), 3);
}

// ══════════════════════════════════════════════════════════════════════════════
// Favorites
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_toggle_favorite() {
    let client = reqwest::Client::new();
    
    let comm = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "fav_community", "title": "Fav Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();
    let post = client.post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({"title": "Favoritable Post", "community_id": comm["id"]}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    // Favorite
    let resp = client.post(&format!("{}/api/favorites", BASE_URL))
        .json(&json!({"target_type": "post", "target_id": post["id"]}))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["favorited"], true);

    // Unfavorite
    let resp = client.post(&format!("{}/api/favorites", BASE_URL))
        .json(&json!({"target_type": "post", "target_id": post["id"]}))
        .send().await.expect("request failed");
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["favorited"], false);
}

// ══════════════════════════════════════════════════════════════════════════════
// Profiles & Following
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_get_profile() {
    let client = reqwest::Client::new();
    
    // Register a user
    client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "profileuser",
            "email": "profile@example.com",
            "password": "securepassword123"
        }))
        .send().await.expect("register failed");

    let resp = client.get(&format!("{}/api/user/profileuser", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let profile: Value = resp.json().await.unwrap();
    assert_eq!(profile["username"], "profileuser");
    assert!(profile["post_count"].is_number());
    assert!(profile["follower_count"].is_number());
}

#[tokio::test]
async fn test_follow_user() {
    let client = reqwest::Client::new();
    
    // Register two users
    client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({"username": "follower_user", "email": "f1@example.com", "password": "pass123456"}))
        .send().await.expect("register failed");
    client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({"username": "followed_user", "email": "f2@example.com", "password": "pass123456"}))
        .send().await.expect("register failed");

    // Follow
    let resp = client.post(&format!("{}/api/user/followed_user/follow", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["following"], true);
}

// ══════════════════════════════════════════════════════════════════════════════
// Notifications
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_list_notifications() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/notifications", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let notifications: Vec<Value> = resp.json().await.unwrap();
    // May be empty but should be a valid array
    assert!(!notifications.is_empty());
}

// ══════════════════════════════════════════════════════════════════════════════
// Tags
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_and_list_tags() {
    let client = reqwest::Client::new();
    
    // Create tag
    let resp = client.post(&format!("{}/api/tags", BASE_URL))
        .json(&json!({"name": "rust"}))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let tag: Value = resp.json().await.unwrap();
    assert_eq!(tag["name"], "rust");

    // List tags
    let resp = client.get(&format!("{}/api/tags", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let tags: Vec<Value> = resp.json().await.unwrap();
    assert!(!tags.is_empty());
}

// ══════════════════════════════════════════════════════════════════════════════
// Events
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_event() {
    let client = reqwest::Client::new();
    
    let comm = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "event_community", "title": "Event Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    let resp = client.post(&format!("{}/api/events", BASE_URL))
        .json(&json!({
            "title": "Rust Meetup",
            "body": "Monthly Rust meetup",
            "community_id": comm["id"],
            "event_start": "2025-12-25T18:00:00Z",
            "location": "Online"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let event: Value = resp.json().await.unwrap();
    assert_eq!(event["title"], "Rust Meetup");
    assert_eq!(event["location"], "Online");
}

// ══════════════════════════════════════════════════════════════════════════════
// Modlog
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_modlog() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/modlog", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let entries: Vec<Value> = resp.json().await.unwrap();
    assert!(!entries.is_empty());
}

// ══════════════════════════════════════════════════════════════════════════════
// Instance Blocking
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_instance_blocking() {
    let client = reqwest::Client::new();
    
    // Block instance
    let resp = client.post(&format!("{}/api/admin/instance/block", BASE_URL))
        .json(&json!({"domain": "evil.example.com", "reason": "Spam"}))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let result: Value = resp.json().await.unwrap();
    assert_eq!(result["blocked"], true);

    // List blocks
    let resp = client.get(&format!("{}/api/admin/instance/blocks", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let blocks: Vec<Value> = resp.json().await.unwrap();
    assert!(blocks.contains(&json!("evil.example.com")));
}

// ══════════════════════════════════════════════════════════════════════════════
// Hashtags
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_trending_hashtags() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/hashtags/trending", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let hashtags: Vec<Value> = resp.json().await.unwrap();
    assert!(!hashtags.is_empty());
}

// ══════════════════════════════════════════════════════════════════════════════
// Scheduled Posts
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_schedule_post() {
    let client = reqwest::Client::new();
    
    let comm = client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "schedule_community", "title": "Schedule Community"}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    let resp = client.post(&format!("{}/api/posts/schedule", BASE_URL))
        .json(&json!({
            "title": "Scheduled Post",
            "body": "This will be posted later",
            "community_id": comm["id"],
            "scheduled_at": "2025-12-25T10:00:00Z"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let post: Value = resp.json().await.unwrap();
    assert_eq!(post["title"], "Scheduled Post");
    assert_eq!(post["status"], "pending");
}

// ══════════════════════════════════════════════════════════════════════════════
// ActivityPub / WebFinger
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_webfinger() {
    let client = reqwest::Client::new();
    
    // Register a user first
    client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({"username": "wfuser", "email": "wf@example.com", "password": "pass123456"}))
        .send().await.expect("register failed");

    let resp = client.get(&format!(
        "{}/.well-known/webfinger?resource=acct:wfuser@example.com", BASE_URL
    ))
    .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let wf: Value = resp.json().await.unwrap();
    assert_eq!(wf["subject"], "acct:wfuser@example.com");
    assert!(wf["links"].is_array());
}

#[tokio::test]
async fn test_activitypub_actor() {
    let client = reqwest::Client::new();
    
    client.post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({"username": "apuser", "email": "ap@example.com", "password": "pass123456"}))
        .send().await.expect("register failed");

    let resp = client.get(&format!("{}/user/apuser", BASE_URL))
        .header("Accept", "application/activity+json")
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let actor: Value = resp.json().await.unwrap();
    assert_eq!(actor["type"], "Person");
    assert!(actor["inbox"].as_str().unwrap().contains("/inbox"));
}

// ══════════════════════════════════════════════════════════════════════════════
// RSS Feeds
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_rss_feed() {
    let client = reqwest::Client::new();
    
    client.post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({"name": "rss_community", "title": "RSS Community"}))
        .send().await.expect("create community failed");

    let resp = client.get(&format!("{}/community/rss_community/rss", BASE_URL))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let content_type = resp.headers().get("content-type").unwrap().to_str().unwrap();
    assert!(content_type.contains("html") || content_type.contains("xml") || content_type.contains("text"));
    let body = resp.text().await.unwrap();
    assert!(body.contains("<rss"));
    assert!(body.contains("</rss>"));
}

// ══════════════════════════════════════════════════════════════════════════════
// User Settings
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_user_settings() {
    let client = reqwest::Client::new();
    let resp = client.get(&format!("{}/api/settings", BASE_URL))
        .send().await.expect("request failed");
    // May 404 if no settings yet, that's ok
    assert!(resp.status().is_success() || resp.status().as_u16() == 404);
}

#[tokio::test]
async fn test_update_profile_with_pronouns() {
    let client = reqwest::Client::new();
    
    let resp = client.post(&format!("{}/api/user/settings/profile", BASE_URL))
        .json(&json!({
            "display_name": "Test User",
            "bio": "I love Rust",
            "pronouns": "they/them"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let profile: Value = resp.json().await.unwrap();
    assert_eq!(profile["pronouns"], "they/them");
    assert_eq!(profile["display_name"], "Test User");
}

// ══════════════════════════════════════════════════════════════════════════════
// Chat
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_create_conversation() {
    let client = reqwest::Client::new();
    let resp = client.post(&format!("{}/api/chat/conversations", BASE_URL))
        .json(&json!({"participant_ids": ["user-1", "user-2"]}))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let conv: Value = resp.json().await.unwrap();
    assert!(conv["id"].is_string());
    assert!(conv["participants"].is_array());
}

#[tokio::test]
async fn test_send_chat_message() {
    let client = reqwest::Client::new();
    
    // Create conversation
    let conv = client.post(&format!("{}/api/chat/conversations", BASE_URL))
        .json(&json!({"participant_ids": ["user-1"]}))
        .send().await.unwrap().json::<Value>().await.unwrap();

    // Send message
    let resp = client.post(&format!("{}/api/chat/messages", BASE_URL))
        .json(&json!({
            "conversation_id": conv["id"],
            "body": "Hello from the test!"
        }))
        .send().await.expect("request failed");
    assert_eq!(resp.status(), 200);
    let msg: Value = resp.json().await.unwrap();
    assert_eq!(msg["body"], "Hello from the test!");
}

// ══════════════════════════════════════════════════════════════════════════════
// Video Upload
// ══════════════════════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_video_upload_endpoint_exists() {
    let client = reqwest::Client::new();
    // Just verify the endpoint exists (won't actually upload without multipart)
    let resp = client.post(&format!("{}/api/video", BASE_URL))
        .send().await.expect("request failed");
    // Should return 400 (no file) or 413, not 404
    assert_ne!(resp.status().as_u16(), 404);
}
