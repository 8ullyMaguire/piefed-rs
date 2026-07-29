//! Integration tests for pyfedi-rs API
//! 
//! These tests require a running PostgreSQL database.
//! Set DATABASE_URL environment variable before running.

use reqwest;
use serde_json::json;

const BASE_URL: &str = "http://localhost:8080";

#[tokio::test]
async fn test_health_endpoint() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/health", BASE_URL))
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], "1.0.0");
}

#[tokio::test]
async fn test_register_user() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "testuser",
            "email": "test@example.com",
            "password": "password123"
        }))
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert!(body["user_id"].is_string());
    assert_eq!(body["username"], "testuser");
    assert!(body["token"].is_string());
}

#[tokio::test]
async fn test_login_user() {
    let client = reqwest::Client::new();
    
    // First register
    client
        .post(&format!("{}/api/auth/register", BASE_URL))
        .json(&json!({
            "username": "loginuser",
            "email": "login@example.com",
            "password": "password123"
        }))
        .send()
        .await
        .expect("Failed to register");

    // Then login
    let resp = client
        .post(&format!("{}/api/auth/login", BASE_URL))
        .json(&json!({
            "username": "loginuser",
            "password": "password123"
        }))
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["username"], "loginuser");
}

#[tokio::test]
async fn test_create_community() {
    let client = reqwest::Client::new();
    let resp = client
        .post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({
            "name": "test_community",
            "title": "Test Community",
            "description": "A test community"
        }))
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["name"], "test_community");
    assert_eq!(body["title"], "Test Community");
}

#[tokio::test]
async fn test_list_communities() {
    let client = reqwest::Client::new();
    
    // Create a community first
    client
        .post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({
            "name": "list_community",
            "title": "List Community"
        }))
        .send()
        .await
        .expect("Failed to create community");

    // List communities
    let resp = client
        .get(&format!("{}/api/communities", BASE_URL))
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body: Vec<serde_json::Value> = resp.json().await.unwrap();
    assert!(!body.is_empty());
}

#[tokio::test]
async fn test_create_post() {
    let client = reqwest::Client::new();
    
    // Create a community first
    let community_resp = client
        .post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({
            "name": "post_community",
            "title": "Post Community"
        }))
        .send()
        .await
        .expect("Failed to create community");
    let community: serde_json::Value = community_resp.json().await.unwrap();

    // Create a post
    let resp = client
        .post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({
            "title": "Test Post",
            "body": "This is a test post body",
            "community_id": community["id"]
        }))
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["title"], "Test Post");
    assert_eq!(body["body"], "This is a test post body");
}

#[tokio::test]
async fn test_list_posts() {
    let client = reqwest::Client::new();
    
    // Create a community
    let community_resp = client
        .post(&format!("{}/api/communities", BASE_URL))
        .json(&json!({
            "name": "list_posts_community",
            "title": "List Posts Community"
        }))
        .send()
        .await
        .expect("Failed to create community");
    let community: serde_json::Value = community_resp.json().await.unwrap();

    // Create a post
    client
        .post(&format!("{}/api/posts", BASE_URL))
        .json(&json!({
            "title": "List Test Post",
            "community_id": community["id"]
        }))
        .send()
        .await
        .expect("Failed to create post");

    // List posts
    let resp = client
        .get(&format!("{}/api/posts", BASE_URL))
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body: Vec<serde_json::Value> = resp.json().await.unwrap();
    assert!(!body.is_empty());
}
