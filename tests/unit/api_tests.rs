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
            // The URL carries the build stamp (`?v=…`), so match the *path*
            // half and return the whole thing — the stamped URL is the one that
            // is fetched, and therefore the one whose caching matters.
            let path = part.split('?').next().unwrap_or(part);
            if path.starts_with('/') && path.ends_with(suffix) {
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

/// One URL, two audiences.
///
/// `/c/{name}` is a community actor for the fediverse and a page for a person.
/// Before this, a browser asking for `/c/general` got the API's raw 404 JSON as
/// the whole document (`{"error":"Not found: Community 'general' not found"}`) —
/// a JSON body where the SPA should have been, so there was no page to show the
/// message in.
#[tokio::test]
async fn test_community_url_serves_html_to_browsers_and_activitypub_to_clients() {
    let client = reqwest::Client::new();

    let page = client
        .get(format!("{}/c/general", base_url()))
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .send()
        .await
        .expect("Failed to send request");
    assert_eq!(
        page.status(),
        200,
        "a browser navigation must not 404 the route"
    );
    let content_type = page
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    assert!(
        content_type.starts_with("text/html"),
        "a browser navigation to /c/general must get the shell, not {content_type}"
    );
    let body = page.text().await.unwrap();
    assert!(
        body.contains("id=\"root\""),
        "the shell should be the SPA mount point:\n{body}"
    );

    let ap = client
        .get(format!("{}/c/general", base_url()))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .expect("Failed to send request");
    let body = ap.text().await.unwrap();
    assert!(
        !body.contains("id=\"root\""),
        "an ActivityPub client must never be handed the SPA shell:\n{body}"
    );
}

/// A deploy that the browser cannot see is a deploy that looks like it failed.
///
/// These assets have stable names, so the only thing that distinguishes one build
/// from the next is the `?v=` stamp the shell carries. Three ways it goes wrong,
/// all of them silent: the shell is served without a stamp (a literal
/// `__BUILD__`), a stamp is present but the *asset URLs* lack it, or the URL is
/// stamped while the server still lets the edge cache the bare path.
#[tokio::test]
async fn test_frontend_assets_are_versioned_by_build() {
    let html = index_html().await;
    assert!(
        !html.contains("__BUILD__"),
        "the shell was served without a build stamp — an edge cache can then keep \
         serving the previous build for hours:\n{html}"
    );
    for suffix in [".js", ".wasm", ".css"] {
        let url = asset_path(&html, suffix);
        assert!(
            url.contains("?v="),
            "{url} carries no build stamp, so a deploy is invisible until the cache expires"
        );
    }
}

#[tokio::test]
async fn test_frontend_versioned_assets_are_immutable_and_bare_ones_revalidate() {
    let html = index_html().await;
    let stamped = asset_path(&html, ".js");
    let resp = reqwest::Client::new()
        .get(format!("{}{}", base_url(), stamped))
        .send()
        .await
        .expect("Failed to send request");
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .map(|v| v.to_str().unwrap()),
        Some("public, max-age=31536000, immutable"),
        "a stamped asset URL should be cacheable forever"
    );

    let resp = reqwest::Client::new()
        .get(format!("{}/pkg/pyfedi.js", base_url()))
        .send()
        .await
        .expect("Failed to send request");
    assert_eq!(
        resp.headers()
            .get("cache-control")
            .map(|v| v.to_str().unwrap()),
        Some("no-cache"),
        "the bare URL must revalidate: the edge caches .js by extension and would \
         otherwise serve the previous build"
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
    // `await init(...)`, not `await init()`: the shell passes the stamped wasm URL
    // so the 3.9 MB binary is cacheable, and pinning the empty argument list made
    // a correct shell fail. Assert the call and the await, not the signature.
    assert!(
        html.contains("await init(") && html.contains(r#"init("/pkg/pyfedi_bg.wasm"#),
        "the shell must await the initialiser (and pass the wasm URL in), \
         or the app never mounts:\n{html}"
    );
    assert!(
        !html.contains(r#"<script type="module" src="/pkg/pyfedi.js">"#),
        "a bare <script src> only fetches the glue and never starts the wasm"
    );
}
