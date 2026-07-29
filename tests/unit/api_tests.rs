use reqwest;
use serde_json::json;

#[tokio::test]
async fn test_health_endpoint() {
    let client = reqwest::Client::new();
    let resp = client
        .get("http://localhost:8080/api/health")
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], "0.1.0");
}

#[tokio::test]
async fn test_hello_endpoint() {
    let client = reqwest::Client::new();
    let resp = client
        .get("http://localhost:8080/")
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body = resp.text().await.unwrap();
    assert_eq!(body, "Hello from FerrisFeed!");
}
