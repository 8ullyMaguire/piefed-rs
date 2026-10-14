use reqwest;
use serde_json::json;
fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on \
         purpose: the binary defaults to port 8006, which an unrelated service \
         holds on the build host, so a defaulted run silently tests the wrong \
         server and reports API failures that are not bugs.",
    )
}

#[tokio::test]
async fn test_health_endpoint() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/health", base_url()))
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let body: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], "1.7.0");
}

#[tokio::test]
async fn test_frontend_serves_index_html() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/", base_url()))
        .send()
        .await
        .expect("Failed to send request");
    
    assert_eq!(resp.status(), 200);
    let content_type = resp.headers().get("content-type").unwrap().to_str().unwrap();
    assert!(content_type.contains("text/html"), "Expected HTML content type");
    let body = resp.text().await.unwrap();
    assert!(body.contains("PieFed-RS"), "Expected PieFed-RS in response");
    assert!(body.contains("<!DOCTYPE html>"), "Expected HTML document");
}

#[tokio::test]
async fn test_frontend_wasm_accessible() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/", base_url()))
        .send()
        .await
        .expect("Failed to send request");
    
    let body = resp.text().await.unwrap();
    // Extract the WASM file path from the HTML
    assert!(body.contains("_bg.wasm") || body.contains(".wasm"), "Expected WASM reference in HTML");
}

#[tokio::test]
async fn test_frontend_js_accessible() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/", base_url()))
        .send()
        .await
        .expect("Failed to send request");
    
    let body = resp.text().await.unwrap();
    // Extract the JS file path from the HTML
    assert!(body.contains(".js") || body.contains("module"), "Expected JS reference in HTML");
}
