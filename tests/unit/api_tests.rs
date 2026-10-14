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

/// Fetch the served SPA shell.
async fn index_html() -> String {
    let resp = reqwest::Client::new()
        .get(&format!("{}/", base_url()))
        .send()
        .await
        .expect("Failed to send request");
    assert_eq!(resp.status(), 200);
    resp.text().await.unwrap()
}

/// The URL the shell points at for the asset ending in `suffix`.
///
/// Only **quoted attribute values** count. A naive "the first `.js` in the file"
/// finds `pyfedi.js` in the shell's *prose* — the comment that explains the
/// initialiser mentions it — and then walks back to a quote inside that comment,
/// producing a URL that 404s and a failure that looks like a broken asset.
/// Splitting on the quote character and taking the odd parts is what a parser
/// does anyway, and it cannot be fooled by text.
fn asset_path(html: &str, suffix: &str) -> String {
    for quote in ['"', '\''] {
        for part in html.split(quote).skip(1).step_by(2) {
            if part.starts_with('/') && part.ends_with(suffix) {
                return part.to_string();
            }
        }
    }
    panic!("no quoted attribute value ending in {suffix} in the served HTML:\n{html}");
}

async fn asset(suffix: &str) -> (String, reqwest::StatusCode, String, Vec<u8>) {
    let html = index_html().await;
    let path = asset_path(&html, suffix);
    let resp = reqwest::Client::new()
        .get(format!("{}{}", base_url(), path))
        .send()
        .await
        .expect("Failed to send request");
    let status = resp.status();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = resp.bytes().await.unwrap().to_vec();
    (path, status, content_type, body)
}

#[tokio::test]
async fn test_frontend_serves_index_html() {
    let html = index_html().await;
    assert!(html.contains("PieFed-RS"), "Expected PieFed-RS in response");
    assert!(html.contains("<!DOCTYPE html>"), "Expected HTML document");
}

/// These three used to fetch `/` and assert that the *HTML text* mentioned
/// ".wasm" / ".js". They passed for the entire time every request for the wasm
/// was answered 404, and they pass against a frontend/dist with no built assets
/// at all — a reference in the shell is not the asset. They now fetch the URL
/// the shell points at, which is what the browser does.
#[tokio::test]
async fn test_frontend_wasm_accessible() {
    let (path, status, content_type, body) = asset(".wasm").await;
    assert_eq!(status, 200, "{path} must be served, not just referenced");
    assert_eq!(content_type, "application/wasm");
    assert!(
        body.len() > 10_000,
        "{path} is {} bytes — an index.html fallback or an empty module",
        body.len()
    );
    assert_eq!(&body[..4], b"\0asm", "{path} must be a wasm module");
}

#[tokio::test]
async fn test_frontend_js_accessible() {
    let (path, status, content_type, body) = asset(".js").await;
    assert_eq!(status, 200, "{path} must be served, not just referenced");
    assert_eq!(content_type, "application/javascript");
    let text = String::from_utf8_lossy(&body);
    assert!(
        text.contains("export") || text.contains("import"),
        "{path} must be a JS module, not an HTML fallback"
    );
}

#[tokio::test]
async fn test_frontend_css_accessible() {
    let (path, status, content_type, body) = asset(".css").await;
    assert_eq!(status, 200, "{path} must be served, not just referenced");
    assert_eq!(content_type, "text/css");
    assert!(
        !body.is_empty(),
        "{path} is empty — the Tailwind build did not produce a stylesheet"
    );
}

/// A wasm-bindgen `--target web` module **exports** its initialiser and never
/// calls it: `export { initSync, __wbg_init as default }`. A shell that only
/// does `<script type="module" src="/pkg/pyfedi.js">` loads the glue, instantiates
/// nothing, never runs main(), and renders a blank white page — while every asset
/// still returns 200 with the right content type. That is exactly what shipped
/// until the owner opened the URL. So assert the *call*, not the reference: this
/// is the one property no amount of asset checking can see.
#[tokio::test]
async fn test_frontend_shell_starts_the_app() {
    let html = index_html().await;
    assert!(
        html.contains("import init"),
        "the shell must import the wasm initialiser:\n{html}"
    );
    assert!(
        html.contains("await init()"),
        "the shell must await the initialiser, or the app never mounts:\n{html}"
    );
    assert!(
        !html.contains(r#"<script type="module" src="/pkg/pyfedi.js">"#),
        "a bare <script src> only fetches the glue and never starts the wasm"
    );
}
