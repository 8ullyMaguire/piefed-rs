//! Tier 2 integration tests for /api/alpha — Site + Misc + Community + Feed + Topic.
//!
//! Requires a running server at PIEFED_TEST_URL (no default) (PORT env supported) with the
//! alpha_site_comm router wired in by the main agent under /api/alpha.
//! Each test is independent (unique names).
//!
//! Run with:
//!   cargo test -p ferrisfeed-tests --test t2_alpha_site_comm_tests -- --test-threads=1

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

/// Register a user and return (username, token).
async fn register_and_get_token(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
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
    (username, token)
}

// ────────────────────────────── Site ──────────────────────────────

/// The alpha edit wrote four columns and answered 200 to a request carrying a
/// dozen fields, so a client editing through this surface lost most of its edit
/// without an error. The fields asserted here are exactly the ones it dropped —
/// ones the core API already accepted, `content_warning`, `default_hashtag` and
/// `posting_warning` among them.
///
/// The assertion is deliberately against the *core* view: the row is what must
/// have changed. A fix that answered 200 while writing nothing would satisfy the
/// alpha view if the alpha view had been built from the request.
#[tokio::test]
async fn alpha_community_edit_applies_fields_the_core_accepts() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "alphaedit").await;
    let name = unique("alphaedit");

    let created: Value = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": name, "title": "before", "description": "before"}))
        .send()
        .await
        .expect("create community failed")
        .json()
        .await
        .expect("create returned no json");
    let id = created["community"]["id"]
        .as_i64()
        .or_else(|| created["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id in {created}"));

    let resp = client
        .put(format!("{}/api/alpha/community", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "community_id": id,
            "title": "after",
            "content_warning": "spoilers ahead",
            "default_hashtag": "photography",
            "posting_warning": "photographs only",
        }))
        .send()
        .await
        .expect("alpha edit failed");
    let status = resp.status();
    let edited: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        status.is_success(),
        "alpha edit failed ({status}): {edited}"
    );

    let core: Value = client
        .get(format!("{}/api/communities/by-name/{}", base_url(), name))
        .send()
        .await
        .expect("community read failed")
        .json()
        .await
        .expect("community read returned no json");
    let c = core.get("community").unwrap_or(&core);
    assert_eq!(
        c["title"], "after",
        "the field the old handler did write: {core}"
    );
    assert_eq!(
        c["content_warning"], "spoilers ahead",
        "content_warning was in the request and dropped: {core}"
    );
    assert_eq!(
        c["default_hashtag"], "photography",
        "default_hashtag was in the request and dropped: {core}"
    );
    // Membership, not an exact list: pyfedi's order appends the hosting
    // instance's own site-wide warning after the community's, and a sibling test
    // in this same run sets one on the row a community's warnings resolve
    // through. An exact-list assertion here passes or fails on scheduling — which
    // is worse than failing, because it is believed.
    let warnings = c["posting_warnings"]
        .as_array()
        .unwrap_or_else(|| panic!("no posting_warnings in {core}"));
    assert!(
        warnings.iter().any(|w| w == "photographs only"),
        "the posting warning was in the request and dropped: {core}"
    );
    assert!(
        !warnings.iter().any(|w| w == "before"),
        "and nothing else from the request was mistaken for it: {core}"
    );

    let alpha: Value = client
        .get(format!("{}/api/alpha/community?id={}", base_url(), id))
        .send()
        .await
        .expect("alpha community read failed")
        .json()
        .await
        .expect("alpha community read returned no json");
    let ac = &alpha["community_view"]["community"];
    assert_eq!(
        ac["content_warning"], "spoilers ahead",
        "and the surface that took the edit must show it: {alpha}"
    );

    // The rule, checked structurally: the alpha view exposes every field the
    // alpha edit accepts. Two of these were selected by the view's own query and
    // dropped on the floor, and the rest were never selected at all — so an edit
    // could be stored correctly and still be unreadable on the surface that took
    // it. Aliases are the names pyfedi's alpha API uses for the same column
    // (`private` is published as `hidden`) or fields the view carries in its
    // sibling `counts`/`subscribed` objects rather than on the community.
    let editable = [
        "title",
        "description",
        "rules",
        "nsfw",
        "nsfl",
        "content_warning",
        "theme",
        "local_only",
        "restricted_to_mods",
        "question_answer",
        "ai_generated",
        "new_mods_wanted",
        "searchable",
        "default_hashtag",
        "posting_warning",
        "posting_warning_override",
        "icon_id",
        "image_id",
        "topic_id",
    ];
    for field in editable {
        assert!(
            ac.get(field).is_some(),
            "the alpha community view must expose `{field}`, which the alpha edit \
             accepts — otherwise the edit round-trips through storage no client can \
             read: {alpha}"
        );
    }

    assert_eq!(
        ac["hidden"], false,
        "`private` is published as `hidden` here"
    );
}

#[tokio::test]
async fn alpha_site_version() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/alpha/site/version", base_url()))
        .send()
        .await
        .expect("GET site/version failed");
    assert_eq!(resp.status(), 200, "site/version not 200");
    let body: Value = resp.json().await.expect("non-JSON");
    assert!(body["version"].as_str().is_some(), "no version field");
}

#[tokio::test]
async fn alpha_site_get() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/alpha/site", base_url()))
        .send()
        .await
        .expect("GET site failed");
    assert_eq!(resp.status(), 200, "site not 200");
    let body: Value = resp.json().await.expect("non-JSON");
    // site has registration_mode and a name
    assert!(
        body["site"]["registration_mode"].is_string(),
        "no registration_mode in site"
    );
    assert!(
        body["site"]["name"].is_string() || body["site"]["name"].is_null(),
        "no name in site"
    );
}

#[tokio::test]
async fn alpha_site_instance_chooser() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/alpha/site/instance_chooser", base_url()))
        .send()
        .await
        .expect("GET instance_chooser failed");
    assert_eq!(resp.status(), 200, "instance_chooser not 200");
    let body: Value = resp.json().await.expect("non-JSON");
    assert!(
        body["name"].is_string() || body["name"].is_null(),
        "no name in chooser"
    );
    assert!(
        body["registration_mode"].is_string(),
        "no registration_mode"
    );
}

// ────────────────────────────── Misc ──────────────────────────────

#[tokio::test]
async fn alpha_search() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/alpha/search?q=test", base_url()))
        .send()
        .await
        .expect("GET search failed");
    assert_eq!(resp.status(), 200, "search not 200");
    let body: Value = resp.json().await.expect("non-JSON");
    assert!(body["posts"].is_array(), "no posts array");
    assert!(body["communities"].is_array(), "no communities array");
    assert!(body["comments"].is_array(), "no comments array");
    assert!(body["users"].is_array(), "no users array");
}

#[tokio::test]
async fn alpha_suggest_completion() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!(
            "{}/api/alpha/suggest_completion?q=test",
            base_url()
        ))
        .send()
        .await
        .expect("GET suggest failed");
    assert_eq!(resp.status(), 200, "suggest not 200");
    let body: Value = resp.json().await.expect("non-JSON");
    assert!(body["result"].is_array(), "no result array");
}

#[tokio::test]
async fn alpha_federated_instances() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/alpha/federated_instances", base_url()))
        .send()
        .await
        .expect("GET federated_instances failed");
    assert_eq!(resp.status(), 200, "federated_instances not 200");
    let body: Value = resp.json().await.expect("non-JSON");
    let fi = &body["federated_instances"];
    assert!(fi["linked"].is_array(), "no linked array");
    assert!(fi["allowed"].is_array(), "no allowed array");
    assert!(fi["blocked"].is_array(), "no blocked array");
}

#[tokio::test]
async fn alpha_modlog() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/alpha/modlog", base_url()))
        .send()
        .await
        .expect("GET modlog failed");
    assert_eq!(resp.status(), 200, "modlog not 200");
    let body: Value = resp.json().await.expect("non-JSON");
    assert!(body["removed_posts"].is_array(), "no removed_posts");
    assert!(
        body["hidden_communities"].is_array(),
        "no hidden_communities"
    );
}

// ────────────────────────────── Community ──────────────────────────────

#[tokio::test]
async fn alpha_community_create_get_list() {
    let client = reqwest::Client::new();
    let (_, token) = register_and_get_token(&client, "alpha_comm").await;

    // create via alpha
    let name = unique("alphacomm");
    let resp = client
        .post(&format!("{}/api/alpha/community", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": format!("Alpha Community {}", name),
            "description": format!("Description for {}", name)
        }))
        .send()
        .await
        .expect("create community failed");
    assert!(
        resp.status().is_success(),
        "create community failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let created: Value = resp.json().await.expect("non-JSON");
    let cv = &created["community_view"];
    let id = cv["community"]["id"].as_i64().expect("no community id");
    assert_eq!(cv["community"]["name"], name, "name mismatch");
    assert_eq!(cv["subscribed"], "NotSubscribed", "fresh comm subscribed?");

    // get via alpha
    let resp = client
        .get(&format!("{}/api/alpha/community?name={}", base_url(), name))
        .send()
        .await
        .expect("get community failed");
    assert_eq!(resp.status(), 200, "get community not 200");
    let body: Value = resp.json().await.expect("non-JSON");
    assert_eq!(body["community_view"]["community"]["id"], id);

    // list via alpha
    let resp = client
        .get(&format!("{}/api/alpha/community/list?limit=10", base_url()))
        .send()
        .await
        .expect("list communities failed");
    assert_eq!(resp.status(), 200, "list not 200");
    let list: Value = resp.json().await.expect("non-JSON");
    assert!(list["communities"].is_array(), "no communities array");
}

#[tokio::test]
async fn alpha_community_follow_unfollow() {
    let client = reqwest::Client::new();
    let (_, token) = register_and_get_token(&client, "alpha_follow").await;

    // create community via port API
    let name = unique("followcomm");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": format!("Follow Community {}", name)
        }))
        .send()
        .await
        .expect("create community failed");
    assert!(resp.status().is_success());
    let body: Value = resp.json().await.expect("non-JSON");
    let id = body["id"].as_i64().expect("no id");

    // follow via alpha
    let resp = client
        .post(&format!("{}/api/alpha/community/follow", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"community_id": id, "follow": true}))
        .send()
        .await
        .expect("follow failed");
    assert!(
        resp.status().is_success(),
        "follow failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("non-JSON");
    assert_eq!(body["community_view"]["subscribed"], "Subscribed");

    // get with auth should show Subscribed
    let resp = client
        .get(&format!("{}/api/alpha/community?name={}", base_url(), name))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .expect("get community failed");
    let body: Value = resp.json().await.expect("non-JSON");
    assert_eq!(body["community_view"]["subscribed"], "Subscribed");

    // unfollow via alpha
    let resp = client
        .post(&format!("{}/api/alpha/community/follow", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"community_id": id, "follow": false}))
        .send()
        .await
        .expect("unfollow failed");
    assert!(resp.status().is_success());
    let body: Value = resp.json().await.expect("non-JSON");
    assert_eq!(body["community_view"]["subscribed"], "NotSubscribed");
}

#[tokio::test]
async fn alpha_community_block() {
    let client = reqwest::Client::new();
    let (_, token) = register_and_get_token(&client, "alpha_block").await;

    // create community via port API
    let name = unique("blockcomm");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": format!("Block Community {}", name)
        }))
        .send()
        .await
        .expect("create community failed");
    assert!(resp.status().is_success());
    let body: Value = resp.json().await.expect("non-JSON");
    let id = body["id"].as_i64().expect("no id");

    // block via alpha
    let resp = client
        .post(&format!("{}/api/alpha/community/block", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"community_id": id, "block": true}))
        .send()
        .await
        .expect("block failed");
    assert!(
        resp.status().is_success(),
        "block failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("non-JSON");
    assert_eq!(body["community_view"]["blocked"], true);
}

#[tokio::test]
async fn alpha_community_flair_crud() {
    let client = reqwest::Client::new();
    let (_, token) = register_and_get_token(&client, "alpha_flair").await;

    // create community via port API
    let name = unique("flaircomm");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": format!("Flair Community {}", name)
        }))
        .send()
        .await
        .expect("create community failed");
    assert!(resp.status().is_success());
    let body: Value = resp.json().await.expect("non-JSON");
    let id = body["id"].as_i64().expect("no id");

    // create flair
    let resp = client
        .post(&format!("{}/api/alpha/community/flair", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "community_id": id,
            "flair_title": "Alpha Flair",
            "text_color": "#ffffff",
            "background_color": "#000000"
        }))
        .send()
        .await
        .expect("create flair failed");
    assert!(
        resp.status().is_success(),
        "create flair failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("non-JSON");
    let flair_id = body["community_view"]["flair_list"][0]["id"]
        .as_i64()
        .expect("no flair id");

    // edit flair
    let resp = client
        .put(&format!("{}/api/alpha/community/flair", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "community_id": id,
            "flair_id": flair_id,
            "flair_title": "Alpha Flair 2",
            "text_color": "#ffffff",
            "background_color": "#111111"
        }))
        .send()
        .await
        .expect("edit flair failed");
    assert!(
        resp.status().is_success(),
        "edit flair failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    // delete flair
    let resp = client
        .post(&format!("{}/api/alpha/community/flair/delete", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"community_id": id, "flair_id": flair_id}))
        .send()
        .await
        .expect("delete flair failed");
    assert!(
        resp.status().is_success(),
        "delete flair failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
}

// ────────────────────────────── Feed ──────────────────────────────

#[tokio::test]
async fn alpha_feed_create_list_follow() {
    let client = reqwest::Client::new();
    let (_, token) = register_and_get_token(&client, "alpha_feed").await;

    // create feed via alpha (requires both name + title)
    let name = unique("alphafeed");
    let resp = client
        .post(&format!("{}/api/alpha/feed", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": format!("Alpha Feed {}", name),
            "public": true
        }))
        .send()
        .await
        .expect("create feed failed");
    assert!(
        resp.status().is_success(),
        "create feed failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("non-JSON");
    let feed_id = body["feed_view"]["id"].as_i64().expect("no feed id");
    assert_eq!(body["feed_view"]["name"], name, "feed name mismatch");

    // list feeds (tree)
    let resp = client
        .get(&format!("{}/api/alpha/feed/list", base_url()))
        .send()
        .await
        .expect("list feeds failed");
    assert_eq!(resp.status(), 200, "feed/list not 200");
    let list: Value = resp.json().await.expect("non-JSON");
    assert!(list.is_array(), "feed list not array");

    // follow feed
    let resp = client
        .post(&format!("{}/api/alpha/feed/follow", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"feed_id": feed_id, "follow": true}))
        .send()
        .await
        .expect("follow feed failed");
    assert!(
        resp.status().is_success(),
        "follow feed failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
}

// ────────────────────────────── Topic ──────────────────────────────

#[tokio::test]
async fn alpha_topic_list() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/api/alpha/topic/list", base_url()))
        .send()
        .await
        .expect("GET topic/list failed");
    assert_eq!(resp.status(), 200, "topic/list not 200");
    let body: Value = resp.json().await.expect("non-JSON");
    assert!(
        body.is_array() || body["children"].is_array(),
        "no topic tree"
    );
}
