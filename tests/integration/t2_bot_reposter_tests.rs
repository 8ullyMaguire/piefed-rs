//! Bot / reposter visibility — pyfedi's Reposter feature.
//!
//! Both halves of the feature are covered here: a post is stamped with its
//! author's provenance at creation, and a viewer who set bots/reposters to
//! "Hide" does not receive those posts.
//!
//! These are integers on a 4-state scale for a reason —
//!     0 = Show, 1 = Hide, 2 = Blur, 3 = Transparent
//! — only **Hide** filters server-side. A Blur or Transparent viewer must
//! still receive the post, flagged, so the client can render it differently.
//! That is why `blur_still_receives...` exists: a filter written as `!= 0`
//! instead of `== 1` passes every other test in this file.
//!
//! Requires a running server (see tests/integration/api_tests.rs):
//!
//!   cargo test --package ferrisfeed-tests --test t2_bot_reposter_tests -- --test-threads=1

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

/// Register a user and log in: (username, user_id, token).
async fn register_login(client: &reqwest::Client, suffix: &str) -> (String, i64, String) {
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
    let status = resp.status();
    let body: Value = resp.json().await.expect("register non-JSON");
    assert_eq!(status, 200, "register failed: {}", body);
    let user_id = body["user_id"]
        .as_i64()
        .or_else(|| body["user_id"].as_str().and_then(|s| s.parse::<i64>().ok()))
        .unwrap_or_else(|| panic!("no user_id in register response: {:?}", body));

    let resp = client
        .post(&format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": &username, "password": "pass123456"}))
        .send()
        .await
        .expect("login failed");
    let body: Value = resp.json().await.expect("login non-JSON");
    let token = body["token"]
        .as_str()
        .or_else(|| body["jwt"].as_str())
        .expect("no token in login response")
        .to_string();

    (username, user_id, token)
}

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let name = unique("botrepc");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": &name, "title": &name, "description": "bot/reposter test"}))
        .send()
        .await
        .expect("create community failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("create community non-JSON");
    assert_eq!(status, 200, "create community failed: {}", body);
    body["id"].as_i64().expect("no community id")
}

/// Update a user's settings through `/api/users/me/settings`.
async fn put_settings(client: &reqwest::Client, token: &str, patch: Value) {
    let resp = client
        .post(&format!("{}/api/users/me/settings", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&patch)
        .send()
        .await
        .expect("update settings failed");
    assert_eq!(resp.status(), 200, "update settings failed");
}

/// Update a user's profile through `/api/users/me/profile` — a separate
/// handler with its own SQL, so the settings tests and profile tests must not
/// share a path.
async fn put_profile(client: &reqwest::Client, token: &str, patch: Value) {
    let resp = client
        .post(&format!("{}/api/users/me/profile", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&patch)
        .send()
        .await
        .expect("update profile failed");
    assert_eq!(resp.status(), 200, "update profile failed");
}

async fn create_post(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
    suffix: &str,
) -> Value {
    let title = unique(suffix);
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": &title,
            "body": "post body",
            "community_id": community_id,
        }))
        .send()
        .await
        .expect("create post failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("create post non-JSON");
    assert_eq!(status, 200, "create post failed: {}", body);
    body
}

/// `GET /api/alpha/post/list` — with or without a viewer.
async fn alpha_list(
    client: &reqwest::Client,
    community_id: i64,
    token: Option<&str>,
) -> Vec<Value> {
    let url = format!(
        "{}/api/alpha/post/list?community_id={}&max=50",
        base_url(),
        community_id
    );
    let req = match token {
        Some(t) => client
            .get(&url)
            .header("Authorization", format!("Bearer {}", t)),
        None => client.get(&url),
    };
    let resp = req.send().await.expect("alpha list failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("alpha list non-JSON");
    assert_eq!(status, 200, "alpha list failed: {}", body);
    body["posts"]
        .as_array()
        .unwrap_or_else(|| panic!("no posts array: {}", body))
        .clone()
}

/// `GET /api/posts` — (posts, total).
async fn core_list(
    client: &reqwest::Client,
    community_id: i64,
    token: Option<&str>,
) -> (Vec<Value>, i64) {
    let url = format!(
        "{}/api/posts?community_id={}&per_page=50",
        base_url(),
        community_id
    );
    let req = match token {
        Some(t) => client
            .get(&url)
            .header("Authorization", format!("Bearer {}", t)),
        None => client.get(&url),
    };
    let resp = req.send().await.expect("core list failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("core list non-JSON");
    assert_eq!(status, 200, "core list failed: {}", body);
    (
        body["posts"].as_array().cloned().unwrap_or_default(),
        body["total"].as_i64().unwrap_or(-1),
    )
}

fn titles(posts: &[Value]) -> Vec<String> {
    posts
        .iter()
        .map(|p| p["title"].as_str().unwrap_or("").to_string())
        .collect()
}

// ══════════════════════════════════════════════════════════════
// Write path: the post carries its author's provenance
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn plain_account_post_is_not_flagged() {
    let client = reqwest::Client::new();
    let (_u, _id, token) = register_login(&client, "plainauthor").await;
    let cid = create_community(&client, &token).await;

    let post = create_post(&client, &token, cid, "plainpost").await;
    assert_eq!(post["from_bot"], json!(false), "post: {}", post);
    assert_eq!(post["from_reposter"], json!(false), "post: {}", post);
}

#[tokio::test]
async fn bot_account_post_is_flagged_from_bot() {
    let client = reqwest::Client::new();
    let (_u, _id, token) = register_login(&client, "botauthor").await;
    let cid = create_community(&client, &token).await;

    put_profile(&client, &token, json!({"bot": true})).await;

    let post = create_post(&client, &token, cid, "botpost").await;
    assert_eq!(
        post["from_bot"],
        json!(true),
        "a post by a bot account must be stamped from_bot: {}",
        post
    );
    assert_eq!(post["from_reposter"], json!(false), "post: {}", post);
}

#[tokio::test]
async fn reposter_account_post_is_flagged_from_reposter() {
    let client = reqwest::Client::new();
    let (_u, _id, token) = register_login(&client, "reposterauthor").await;
    let cid = create_community(&client, &token).await;

    // `reposter` is self-declared; `reposter_override` is the moderator flag.
    put_profile(&client, &token, json!({"reposter": true})).await;

    let post = create_post(&client, &token, cid, "reposterpost").await;
    assert_eq!(
        post["from_reposter"],
        json!(true),
        "a post by a reposter must be stamped from_reposter: {}",
        post
    );
    assert_eq!(post["from_bot"], json!(false), "post: {}", post);
}

#[tokio::test]
async fn provenance_is_stamped_at_creation_not_read_time() {
    let client = reqwest::Client::new();
    let (_u, _id, token) = register_login(&client, "lateflag").await;
    let cid = create_community(&client, &token).await;

    let post = create_post(&client, &token, cid, "earlypost").await;
    assert_eq!(post["from_bot"], json!(false));

    // Flag the account *after* posting: the post it already made must keep the
    // provenance it was created with.
    put_profile(&client, &token, json!({"bot": true})).await;

    let resp = client
        .get(&format!("{}/api/posts/{}", base_url(), post["id"]))
        .send()
        .await
        .expect("get post failed");
    let body: Value = resp.json().await.expect("get post non-JSON");
    assert_eq!(
        body["from_bot"],
        json!(false),
        "flagging the account must not retroactively change existing posts: {}",
        body
    );
}

// ══════════════════════════════════════════════════════════════
// Read path: the viewer's setting decides
// ══════════════════════════════════════════════════════════════

/// Build a community holding one bot post and one ordinary post.
/// Returns (community_id, bot_post_title, ordinary_post_title).
async fn community_with_bot_and_plain(client: &reqwest::Client) -> (i64, String, String) {
    let (_u, _id, owner_token) = register_login(client, "mixowner").await;
    let cid = create_community(client, &owner_token).await;

    let (_b, _bi, bot_token) = register_login(client, "mixbot").await;
    put_profile(client, &bot_token, json!({"bot": true})).await;
    let bot_post = create_post(client, &bot_token, cid, "mixedbot").await;

    let (_p, _pi, plain_token) = register_login(client, "mixplain").await;
    let plain_post = create_post(client, &plain_token, cid, "mixedplain").await;

    (
        cid,
        bot_post["title"].as_str().unwrap().to_string(),
        plain_post["title"].as_str().unwrap().to_string(),
    )
}

#[tokio::test]
async fn viewer_on_show_receives_bot_posts() {
    let client = reqwest::Client::new();
    let (cid, bot_title, plain_title) = community_with_bot_and_plain(&client).await;
    let (_v, _vi, viewer) = register_login(&client, "showviewer").await;
    put_settings(&client, &viewer, json!({"ignore_bots": 0})).await;

    let posts = alpha_list(&client, cid, Some(&viewer)).await;
    let t = titles(&posts);
    assert!(
        t.contains(&bot_title),
        "ignore_bots=0 must show bot posts: {:?}",
        t
    );
    assert!(t.contains(&plain_title), "posts: {:?}", t);
}

#[tokio::test]
async fn viewer_on_hide_loses_bot_posts_but_keeps_the_rest() {
    let client = reqwest::Client::new();
    let (cid, bot_title, plain_title) = community_with_bot_and_plain(&client).await;
    let (_v, _vi, viewer) = register_login(&client, "hideviewer").await;
    put_settings(&client, &viewer, json!({"ignore_bots": 1})).await;

    let posts = alpha_list(&client, cid, Some(&viewer)).await;
    let t = titles(&posts);
    assert!(
        !t.contains(&bot_title),
        "ignore_bots=1 must hide bot posts: {:?}",
        t
    );
    assert!(
        t.contains(&plain_title),
        "hiding bots must not hide other authors' posts: {:?}",
        t
    );
}

#[tokio::test]
async fn viewer_on_blur_still_receives_bot_posts_flagged() {
    let client = reqwest::Client::new();
    let (cid, bot_title, _plain_title) = community_with_bot_and_plain(&client).await;
    let (_v, _vi, viewer) = register_login(&client, "blurviewer").await;
    // 2 = Blur. Presentation, not filtering — the client needs the post and
    // the flag to render it blurred.
    put_settings(&client, &viewer, json!({"ignore_bots": 2})).await;

    let posts = alpha_list(&client, cid, Some(&viewer)).await;
    let t = titles(&posts);
    assert!(
        t.contains(&bot_title),
        "ignore_bots=2 (Blur) must still deliver bot posts: {:?}",
        t
    );
    let bot_post = posts
        .iter()
        .find(|p| p["title"].as_str() == Some(bot_title.as_str()))
        .expect("bot post present");
    assert_eq!(
        bot_post["from_bot"],
        json!(true),
        "a blurred bot post must still say it is one — otherwise the client \
         cannot blur it: {}",
        bot_post
    );
}

#[tokio::test]
async fn anonymous_reader_receives_bot_posts() {
    let client = reqwest::Client::new();
    let (cid, bot_title, plain_title) = community_with_bot_and_plain(&client).await;

    let posts = alpha_list(&client, cid, None).await;
    let t = titles(&posts);
    assert!(
        t.contains(&bot_title) && t.contains(&plain_title),
        "a reader with no settings sees everything: {:?}",
        t
    );
}

#[tokio::test]
async fn viewer_on_hide_loses_reposter_posts() {
    let client = reqwest::Client::new();
    let (_o, _oi, owner_token) = register_login(&client, "repowner").await;
    let cid = create_community(&client, &owner_token).await;

    let (_r, _ri, reposter_token) = register_login(&client, "repaccount").await;
    // The setting is written through the *settings* handler this time, which
    // has its own SQL from the profile handler used in the write-path tests.
    put_settings(&client, &reposter_token, json!({"reposter": true})).await;
    let repost = create_post(&client, &reposter_token, cid, "reppost").await;
    assert_eq!(
        repost["from_reposter"],
        json!(true),
        "setting reposter via /settings must also stamp posts: {}",
        repost
    );
    let repost_title = repost["title"].as_str().unwrap().to_string();

    let (_p, _pi, plain_token) = register_login(&client, "repplain").await;
    let plain = create_post(&client, &plain_token, cid, "repplainpost").await;
    let plain_title = plain["title"].as_str().unwrap().to_string();

    let (_v, _vi, viewer) = register_login(&client, "rephideviewer").await;
    put_settings(&client, &viewer, json!({"ignore_reposters": 1})).await;

    let posts = alpha_list(&client, cid, Some(&viewer)).await;
    let t = titles(&posts);
    assert!(
        !t.contains(&repost_title),
        "ignore_reposters=1 must hide reposts: {:?}",
        t
    );
    assert!(
        t.contains(&plain_title),
        "hiding reposts must not hide ordinary posts: {:?}",
        t
    );
}

// ══════════════════════════════════════════════════════════════
// The alpha settings endpoint (pyfedi's own write path)
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn alpha_settings_visibility_word_hides_bot_posts() {
    let client = reqwest::Client::new();
    let (cid, bot_title, plain_title) = community_with_bot_and_plain(&client).await;
    let (_v, _vi, viewer) = register_login(&client, "alphavisviewer").await;

    // pyfedi's alpha API names the 0-3 scale as a word and this endpoint used
    // to write a `hide_bot` column that does not exist, so it failed every call.
    let resp = client
        .put(&format!("{}/api/alpha/user/save_user_settings", base_url()))
        .header("Authorization", format!("Bearer {}", viewer))
        .json(&json!({"bot_visibility": "Hide"}))
        .send()
        .await
        .expect("save_user_settings failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(json!(null));
    assert_eq!(status, 200, "save_user_settings failed: {}", body);

    let posts = alpha_list(&client, cid, Some(&viewer)).await;
    let t = titles(&posts);
    assert!(
        !t.contains(&bot_title),
        "bot_visibility=\"Hide\" must hide bot posts: {:?}",
        t
    );
    assert!(t.contains(&plain_title), "posts: {:?}", t);
}

#[tokio::test]
async fn alpha_settings_boolean_spelling_of_bot_visibility() {
    let client = reqwest::Client::new();
    let (cid, bot_title, plain_title) = community_with_bot_and_plain(&client).await;

    // The same endpoint also accepts the boolean spelling, where *false* means
    // Hide — the inverse of the flag's name. An inverted mapping here would
    // silently do the opposite of what the caller asked for, and nothing else
    // in this file sends this field.
    let (_v, _vi, hide_viewer) = register_login(&client, "boolhideviewer").await;
    let resp = client
        .put(&format!("{}/api/alpha/user/save_user_settings", base_url()))
        .header("Authorization", format!("Bearer {}", hide_viewer))
        .json(&json!({"show_bot_accounts": false}))
        .send()
        .await
        .expect("save_user_settings failed");
    assert_eq!(resp.status(), 200);
    let t = titles(&alpha_list(&client, cid, Some(&hide_viewer)).await);
    assert!(
        !t.contains(&bot_title),
        "show_bot_accounts=false must hide bot posts: {:?}",
        t
    );
    assert!(t.contains(&plain_title), "posts: {:?}", t);

    // ...and true means Show.
    let (_v2, _vi2, show_viewer) = register_login(&client, "boolshowviewer").await;
    let resp = client
        .put(&format!("{}/api/alpha/user/save_user_settings", base_url()))
        .header("Authorization", format!("Bearer {}", show_viewer))
        .json(&json!({"show_bot_accounts": true}))
        .send()
        .await
        .expect("save_user_settings failed");
    assert_eq!(resp.status(), 200);
    let t = titles(&alpha_list(&client, cid, Some(&show_viewer)).await);
    assert!(
        t.contains(&bot_title),
        "show_bot_accounts=true must show bot posts: {:?}",
        t
    );
}

#[tokio::test]
async fn bot_override_flags_posts_too() {
    // `bot_override` is a moderator flag with no self-service path, so it is
    // set directly against the database. The point is that a moderator-flagged
    // account's posts are filtered like a self-declared one — the column pair
    // is an OR, and only testing the self-declared half would leave the other
    // branch unverified.
    let client = reqwest::Client::new();
    let (_u, user_id, token) = register_login(&client, "overridebot").await;
    let cid = create_community(&client, &token).await;

    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    let pool = sqlx::PgPool::connect(&url).await.expect("db connect");
    sqlx::query("UPDATE \"user\" SET bot_override = TRUE WHERE id = $1")
        .bind(user_id)
        .execute(&pool)
        .await
        .expect("set bot_override");

    let post = create_post(&client, &token, cid, "overridepost").await;
    assert_eq!(
        post["from_bot"],
        json!(true),
        "a moderator-flagged account's posts must be stamped too: {}",
        post
    );

    // And the viewer setting filters them.
    let (_v, _vi, viewer) = register_login(&client, "overrideviewer").await;
    put_settings(&client, &viewer, json!({"ignore_bots": 1})).await;
    let t = titles(&alpha_list(&client, cid, Some(&viewer)).await);
    assert!(
        !t.contains(&post["title"].as_str().unwrap().to_string()),
        "a moderator-flagged bot's post must be hidden: {:?}",
        t
    );
}

// ══════════════════════════════════════════════════════════════
// The other listing, and its count
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn core_listing_filters_and_its_total_agrees_with_the_page() {
    let client = reqwest::Client::new();
    let (cid, bot_title, plain_title) = community_with_bot_and_plain(&client).await;
    let (_v, _vi, viewer) = register_login(&client, "coreviewer").await;
    put_settings(&client, &viewer, json!({"ignore_bots": 1})).await;

    let (posts, total) = core_list(&client, cid, Some(&viewer)).await;
    let t = titles(&posts);
    assert!(
        !t.contains(&bot_title),
        "/api/posts must filter like the alpha listing: {:?}",
        t
    );
    assert!(t.contains(&plain_title), "posts: {:?}", t);
    assert_eq!(
        total,
        posts.len() as i64,
        "`total` must count what the viewer is allowed to see, or the \
         paginator promises pages that stay empty"
    );

    // The same community, seen by a viewer who shows bots: the count must be
    // higher, proving the filter is what changed and not the data.
    let (all_posts, all_total) = core_list(&client, cid, None).await;
    assert_eq!(all_total, all_posts.len() as i64);
    assert!(
        all_total > total,
        "an unfiltered reader should see more: {} vs {}",
        all_total,
        total
    );
}
