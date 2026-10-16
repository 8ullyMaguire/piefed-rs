//! The viewer's bot/reposter settings, as an **invariant across every surface
//! that shows posts or replies**.
//!
//! pyfedi applies this filter in more than one place, and a port that applies it
//! in one place looks correct from any single endpoint. This file exists because
//! it did: `/api/posts` and the alpha post list filtered, and the tag listing,
//! the topic listing, the feed listing, the comment listing and the alpha
//! comment listing did not. A viewer who set "hide bots" met bot content on five
//! screens out of seven.
//!
//! Two halves, deliberately:
//!
//!   1. **Behaviour** — each surface is asked for its listing twice by the same
//!      viewer, once with Hide and once with Show, and told nothing about the
//!      fixtures' provenance. Every listing also has to agree with its own
//!      `total`; a page that hides a row while the count still includes it is
//!      how a client ends up rendering "1–2 of 3" forever.
//!   2. **Registry** — a scan of `backend/src` that classifies every
//!      order-and-limit query over `post`/`post_reply` which takes a viewer. A
//!      new listing fails this test until it is either filtered or written down
//!      as exempt *with a reason*. Behaviour tests cannot catch a surface nobody
//!      wrote one for; this can.
//!
//! Surfaces deliberately **not** filtered, checked against upstream rather than
//! assumed: `/api/search` (no viewer at all, and pyfedi's search does not filter
//! either), `/api/domains/:id/posts` (same — upstream's domain route has no
//! ignore_bots branch), and the outbound community/user RSS documents (upstream
//! filters its *tag* RSS feed, `show_tag_rss`, but not the community one; this
//! port has no tag RSS route). Filtering those would be a deviation, not parity,
//! so the deviation would have to be argued for separately.
//!
//! Requires a running server and the database (see tests/integration/api_tests.rs):
//!
//!   cargo test --package ferrisfeed-tests --test t2_viewer_filter_surfaces_tests -- --test-threads=1

use reqwest;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on \
         purpose: the binary defaults to port 8006, which an unrelated service \
         holds on the build host.",
    )
}

async fn pool() -> sqlx::PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    sqlx::PgPool::connect(&url).await.expect("db connect")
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

async fn make_admin(pool: &sqlx::PgPool, user_id: i64) {
    sqlx::query(
        "INSERT INTO role (name) SELECT 'admin' WHERE NOT EXISTS (SELECT 1 FROM role WHERE name = 'admin')",
    )
    .execute(pool)
    .await
    .expect("ensure admin role");
    sqlx::query(
        "INSERT INTO user_role (user_id, role_id) SELECT $1, id FROM role WHERE name = 'admin' ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .execute(pool)
    .await
    .expect("grant admin role");
}

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let name = unique("vfscomm");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": &name, "title": &name, "description": "viewer filter surfaces"}))
        .send()
        .await
        .expect("create community failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("create community non-JSON");
    assert_eq!(status, 200, "create community failed: {}", body);
    body["id"].as_i64().expect("no community id")
}

async fn create_post(client: &reqwest::Client, token: &str, community_id: i64) -> i64 {
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": unique("vfpost"),
            "body": "post body",
            "community_id": community_id,
        }))
        .send()
        .await
        .expect("create post failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("create post non-JSON");
    assert_eq!(status, 200, "create post failed: {}", body);
    body["id"].as_i64().expect("no post id")
}

async fn create_reply(client: &reqwest::Client, token: &str, post_id: i64, body: &str) -> i64 {
    let resp = client
        .post(&format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "body": body}))
        .send()
        .await
        .expect("create reply failed");
    let status = resp.status();
    let value: Value = resp.json().await.expect("create reply non-JSON");
    assert_eq!(status, 200, "create reply failed: {}", value);
    value["id"].as_i64().expect("no reply id")
}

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

/// A user who has declared themselves a bot — the write path stamps the posts
/// and replies this account makes, which is what the filter reads.
async fn a_bot(client: &reqwest::Client) -> String {
    let (_u, _id, token) = register_login(client, "vfsbot").await;
    put_profile(&client, &token, json!({"bot": true})).await;
    token
}

fn get_json(client: &reqwest::Client, url: &str, token: Option<&str>) -> reqwest::RequestBuilder {
    match token {
        Some(t) => client
            .get(url)
            .header("Authorization", format!("Bearer {}", t)),
        None => client.get(url),
    }
}

/// `GET /api/comments?post_id=` — (ids, total).
async fn core_comments(
    client: &reqwest::Client,
    post_id: i64,
    token: Option<&str>,
) -> (Vec<i64>, i64) {
    let url = format!("{}/api/comments?post_id={}", base_url(), post_id);
    let resp = get_json(client, &url, token)
        .send()
        .await
        .expect("core comment list failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("core comment list non-JSON");
    assert_eq!(status, 200, "core comment list failed: {}", body);
    let ids = body["comments"]
        .as_array()
        .unwrap_or_else(|| panic!("no comments array: {}", body))
        .iter()
        .filter_map(|c| c["id"].as_i64())
        .collect();
    (ids, body["total"].as_i64().unwrap_or(-1))
}

/// `GET /api/alpha/comment/list?post_id=` — (ids, next_page).
async fn alpha_comments(client: &reqwest::Client, post_id: i64, token: Option<&str>) -> Vec<i64> {
    let url = format!(
        "{}/api/alpha/comment/list?post_id={}&max=50",
        base_url(),
        post_id
    );
    let resp = get_json(client, &url, token)
        .send()
        .await
        .expect("alpha comment list failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("alpha comment list non-JSON");
    assert_eq!(status, 200, "alpha comment list failed: {}", body);
    body["comments"]
        .as_array()
        .unwrap_or_else(|| panic!("no comments array: {}", body))
        .iter()
        // The alpha listing nests the reply: `{comment: {id: ..}, creator: ..}`,
        // unlike `/api/comments` where the reply is the object itself.
        .filter_map(|c| c["comment"]["id"].as_i64().or_else(|| c["id"].as_i64()))
        .collect()
}

/// `GET /api/tags/:name/posts` — (ids, total).
async fn tag_posts(client: &reqwest::Client, tag: &str, token: Option<&str>) -> (Vec<i64>, i64) {
    let url = format!("{}/api/tags/{}/posts?per_page=50", base_url(), tag);
    let resp = get_json(client, &url, token)
        .send()
        .await
        .expect("tag posts failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("tag posts non-JSON");
    assert_eq!(status, 200, "tag posts failed: {}", body);
    (
        body["posts"]
            .as_array()
            .unwrap_or_else(|| panic!("no posts array: {}", body))
            .iter()
            .filter_map(|p| p["id"].as_i64())
            .collect(),
        body["total"].as_i64().unwrap_or(-1),
    )
}

/// `GET /api/feeds/:id/items` — (ids, total).
async fn feed_items(
    client: &reqwest::Client,
    feed_id: i64,
    token: Option<&str>,
) -> (Vec<i64>, i64) {
    let url = format!("{}/api/feeds/{}/items?per_page=50", base_url(), feed_id);
    let resp = get_json(client, &url, token)
        .send()
        .await
        .expect("feed items failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("feed items non-JSON");
    assert_eq!(status, 200, "feed items failed: {}", body);
    (
        body["posts"]
            .as_array()
            .unwrap_or_else(|| panic!("no posts array: {}", body))
            .iter()
            .filter_map(|p| p["id"].as_i64())
            .collect(),
        body["total"].as_i64().unwrap_or(-1),
    )
}

/// `GET /api/topics/:path/posts` — (ids, total).
async fn topic_posts(
    client: &reqwest::Client,
    machine_name: &str,
    token: Option<&str>,
) -> (Vec<i64>, i64) {
    let url = format!(
        "{}/api/topics/{}/posts?per_page=50",
        base_url(),
        machine_name
    );
    let resp = get_json(client, &url, token)
        .send()
        .await
        .expect("topic posts failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("topic posts non-JSON");
    assert_eq!(status, 200, "topic posts failed: {}", body);
    (
        body["posts"]
            .as_array()
            .unwrap_or_else(|| panic!("no posts array: {}", body))
            .iter()
            .filter_map(|p| p["id"].as_i64())
            .collect(),
        body["total"].as_i64().unwrap_or(-1),
    )
}

fn assert_agrees(total: i64, ids: &[i64], what: &str) {
    assert_eq!(
        total as usize,
        ids.len(),
        "{}: `total` says {} but the page can only show {} — a count that does \
         not take the viewer's filter promises rows that cannot appear",
        what,
        total,
        ids.len()
    );
}

// ══════════════════════════════════════════════════════════════
// Replies: /api/comments and the alpha listing
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn bot_reply_hidden_in_core_comment_listing() {
    let client = reqwest::Client::new();
    let (_u, _id, owner) = register_login(&client, "vfscreplyowner").await;
    let cid = create_community(&client, &owner).await;
    let post_id = create_post(&client, &owner, cid).await;

    let bot = a_bot(&client).await;
    let bot_reply = create_reply(&client, &bot, post_id, "reply from a bot account").await;
    let (_hu, _hid, human) = register_login(&client, "vfscreplyhuman").await;
    let human_reply =
        create_reply(&client, &human, post_id, "reply from an ordinary account").await;

    let (_vu, _vid, viewer) = register_login(&client, "vfscreplyviewer").await;

    // Hide: the bot's reply is gone, the ordinary one is not, and the count says so.
    put_settings(&client, &viewer, json!({"ignore_bots": 1})).await;
    let (ids, total) = core_comments(&client, post_id, Some(&viewer)).await;
    assert!(
        !ids.contains(&bot_reply),
        "a Hide-bots viewer must not receive a bot's reply: {:?}",
        ids
    );
    assert!(
        ids.contains(&human_reply),
        "hiding bots must not hide ordinary replies: {:?}",
        ids
    );
    assert_agrees(total, &ids, "/api/comments with ignore_bots=1");

    // Blur (2) and Transparent (3) are presentation states: they must still
    // receive the reply, or the client has nothing to render differently.
    put_settings(&client, &viewer, json!({"ignore_bots": 2})).await;
    let (ids, _t) = core_comments(&client, post_id, Some(&viewer)).await;
    assert!(
        ids.contains(&bot_reply),
        "ignore_bots=2 (Blur) must still deliver the reply: {:?}",
        ids
    );

    // Show, and no viewer at all.
    put_settings(&client, &viewer, json!({"ignore_bots": 0})).await;
    let (ids, total) = core_comments(&client, post_id, Some(&viewer)).await;
    assert!(
        ids.contains(&bot_reply),
        "ignore_bots=0 must show it: {:?}",
        ids
    );
    assert_agrees(total, &ids, "/api/comments with ignore_bots=0");

    let (ids, _t) = core_comments(&client, post_id, None).await;
    assert!(
        ids.contains(&bot_reply),
        "a logged-out reader has no settings and sees everything: {:?}",
        ids
    );
}

#[tokio::test]
async fn reposter_setting_also_hides_bot_replies() {
    let client = reqwest::Client::new();
    let (_u, _id, owner) = register_login(&client, "vfsrpreplyowner").await;
    let cid = create_community(&client, &owner).await;
    let post_id = create_post(&client, &owner, cid).await;

    let bot = a_bot(&client).await;
    let bot_reply = create_reply(&client, &bot, post_id, "reply from a bot account").await;

    // A reply carries `from_bot` and no reposter flag, so upstream asks the two
    // settings one question (`app/post/util.py`, `post_replies`). Filtering on
    // the two flags separately, as posts do, leaves a reposter-hiding viewer
    // looking at a bot's comment.
    let (_vu, _vid, viewer) = register_login(&client, "vfsrpreplyviewer").await;
    put_settings(&client, &viewer, json!({"ignore_reposters": 1})).await;

    let (ids, total) = core_comments(&client, post_id, Some(&viewer)).await;
    assert!(
        !ids.contains(&bot_reply),
        "ignore_reposters=1 must hide a bot's reply too: {:?}",
        ids
    );
    assert_agrees(total, &ids, "ignore_reposters=1 on a reply listing");
}

#[tokio::test]
async fn bot_reply_hidden_in_alpha_comment_listing() {
    let client = reqwest::Client::new();
    let (_u, _id, owner) = register_login(&client, "vfsalphacowner").await;
    let cid = create_community(&client, &owner).await;
    let post_id = create_post(&client, &owner, cid).await;

    let bot = a_bot(&client).await;
    let bot_reply = create_reply(&client, &bot, post_id, "alpha-visible bot reply").await;

    let (_vu, _vid, viewer) = register_login(&client, "vfsalphacviewer").await;
    put_settings(&client, &viewer, json!({"ignore_bots": 1})).await;

    let ids = alpha_comments(&client, post_id, Some(&viewer)).await;
    assert!(
        !ids.contains(&bot_reply),
        "/api/alpha/comment/list returned the bot's reply to a Hide-bots viewer: {:?}",
        ids
    );

    put_settings(&client, &viewer, json!({"ignore_bots": 0})).await;
    let ids = alpha_comments(&client, post_id, Some(&viewer)).await;
    assert!(
        ids.contains(&bot_reply),
        "ignore_bots=0 must show it: {:?}",
        ids
    );
}

// ══════════════════════════════════════════════════════════════
// Posts: tags, feeds, topics
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn bot_post_hidden_in_tag_listing() {
    let client = reqwest::Client::new();
    let (_u, _id, owner) = register_login(&client, "vfstagowner").await;
    let cid = create_community(&client, &owner).await;

    let bot_id = {
        let (_bu, bid, bot) = register_login(&client, "vfstagbot").await;
        put_profile(&client, &bot, json!({"bot": true})).await;
        let id = create_post(&client, &bot, cid).await;
        (bid, id)
    };
    let bot_post = bot_id.1;
    let human_post = create_post(&client, &owner, cid).await;

    let tag = unique("vftag");
    for post_id in [bot_post, human_post] {
        let resp = client
            .post(&format!("{}/api/tags", base_url()))
            .header("Authorization", format!("Bearer {}", owner))
            .json(&json!({"name": &tag, "post_id": post_id}))
            .send()
            .await
            .expect("create tag failed");
        assert_eq!(resp.status(), 200, "create tag failed");
    }

    let (_vu, _vid, viewer) = register_login(&client, "vfstagviewer").await;
    put_settings(&client, &viewer, json!({"ignore_bots": 1})).await;

    let (ids, total) = tag_posts(&client, &tag, Some(&viewer)).await;
    assert!(
        !ids.contains(&bot_post),
        "/api/tags/:name/posts returned a bot's post to a Hide-bots viewer: {:?}",
        ids
    );
    assert!(
        ids.contains(&human_post),
        "the ordinary post must still be listed: {:?}",
        ids
    );
    assert_agrees(total, &ids, "/api/tags/:name/posts with ignore_bots=1");

    let (ids, _t) = tag_posts(&client, &tag, None).await;
    assert!(
        ids.contains(&bot_post),
        "an anonymous reader sees both tagged posts: {:?}",
        ids
    );
}

#[tokio::test]
async fn bot_post_hidden_in_feed_items() {
    let client = reqwest::Client::new();
    let (_u, _id, owner) = register_login(&client, "vfsfeedowner").await;
    let cid = create_community(&client, &owner).await;

    let name = unique("vfsfeedname");
    let resp = client
        .post(&format!("{}/api/feeds", base_url()))
        .header("Authorization", format!("Bearer {}", owner))
        .json(&json!({
            "title": "Viewer filter feed",
            "name": &name,
            "description": "feed items must respect the viewer",
            "community_ids": [cid]
        }))
        .send()
        .await
        .expect("create feed failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("create feed non-JSON");
    assert_eq!(status, 200, "create feed failed: {}", body);
    let feed_id = body["id"].as_i64().expect("no feed id");

    let (_bu, _bid, bot) = register_login(&client, "vfsfeedbot").await;
    put_profile(&client, &bot, json!({"bot": true})).await;
    let bot_post = create_post(&client, &bot, cid).await;
    let human_post = create_post(&client, &owner, cid).await;

    let (_vu, _vid, viewer) = register_login(&client, "vfsfeedviewer").await;
    put_settings(&client, &viewer, json!({"ignore_bots": 1})).await;

    let (ids, total) = feed_items(&client, feed_id, Some(&viewer)).await;
    assert!(
        !ids.contains(&bot_post),
        "/api/feeds/:id/items returned a bot's post to a Hide-bots viewer: {:?}",
        ids
    );
    assert!(
        ids.contains(&human_post),
        "the ordinary post must remain: {:?}",
        ids
    );
    assert_agrees(total, &ids, "/api/feeds/:id/items with ignore_bots=1");

    let (ids, _t) = feed_items(&client, feed_id, None).await;
    assert!(
        ids.contains(&bot_post),
        "an anonymous reader sees both: {:?}",
        ids
    );
}

#[tokio::test]
async fn bot_post_hidden_in_topic_listing() {
    let client = reqwest::Client::new();
    let db = pool().await;

    let (_u, owner_id, owner) = register_login(&client, "vfstopicowner").await;
    make_admin(&db, owner_id).await;

    let machine_name = unique("vftopic");
    let resp = client
        .post(&format!("{}/api/topics", base_url()))
        .header("Authorization", format!("Bearer {}", owner))
        .json(&json!({
            "name": unique("Viewer Filter Topic"),
            "machine_name": &machine_name,
            "description": "topic listing must respect the viewer"
        }))
        .send()
        .await
        .expect("create topic failed");
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    assert_eq!(status, 200, "create topic failed: {}", text);
    let topic: Value = serde_json::from_str(&text).expect("create topic non-JSON");
    let topic_id = topic["id"].as_i64().expect("no topic id");

    // A community joins the topic, and the topic's listing is that community's
    // posts. Membership is a column (`community.topic_id`), so it is set
    // directly rather than through an endpoint that does not exist.
    let cid = create_community(&client, &owner).await;
    sqlx::query("UPDATE community SET topic_id = $1 WHERE id = $2")
        .bind(topic_id)
        .bind(cid)
        .execute(&db)
        .await
        .expect("attach community to topic");

    let (_bu, _bid, bot) = register_login(&client, "vfstopicbot").await;
    put_profile(&client, &bot, json!({"bot": true})).await;
    let bot_post = create_post(&client, &bot, cid).await;
    let human_post = create_post(&client, &owner, cid).await;

    let (_vu, _vid, viewer) = register_login(&client, "vfstopicviewer").await;
    put_settings(&client, &viewer, json!({"ignore_bots": 1})).await;

    let (ids, total) = topic_posts(&client, &machine_name, Some(&viewer)).await;
    assert!(
        !ids.contains(&bot_post),
        "/api/topics/:path/posts returned a bot's post to a Hide-bots viewer: {:?}",
        ids
    );
    assert!(
        ids.contains(&human_post),
        "the ordinary post must remain: {:?}",
        ids
    );
    assert_agrees(total, &ids, "/api/topics/:path/posts with ignore_bots=1");

    // Anonymous: no settings, so nothing is filtered — and the query has to run
    // with no predicate appended at all, which is the branch a filtered listing
    // can break while every Hide-viewer test still passes.
    let (ids, _t) = topic_posts(&client, &machine_name, None).await;
    assert!(
        ids.contains(&bot_post),
        "an anonymous reader sees both: {:?}",
        ids
    );
}

// ══════════════════════════════════════════════════════════════
// The alpha write path, and the two settings staying separate
// ══════════════════════════════════════════════════════════════

/// A reply posted through the **alpha** endpoint, not `/api/comments`.
///
/// The two have separate INSERTs, and only this one proves the alpha listing's
/// filter has anything to filter: a test that creates its fixture through the
/// other endpoint leaves the alpha write path unexecuted, so a mutation that
/// stops the alpha insert stamping provenance survives a green suite.
async fn create_alpha_reply(
    client: &reqwest::Client,
    token: &str,
    post_id: i64,
    content: &str,
) -> i64 {
    let resp = client
        .post(&format!("{}/api/alpha/comment", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"post_id": post_id, "content": content}))
        .send()
        .await
        .expect("alpha create reply failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("alpha create reply non-JSON");
    assert_eq!(status, 200, "alpha create reply failed: {}", body);
    body["comment_view"]["comment"]["id"]
        .as_i64()
        .unwrap_or_else(|| panic!("no comment id in alpha create response: {}", body))
}

#[tokio::test]
async fn bot_reply_written_through_alpha_is_hidden_from_a_hide_viewer() {
    let client = reqwest::Client::new();
    let (_u, _id, owner) = register_login(&client, "vfsalphawowner").await;
    let cid = create_community(&client, &owner).await;
    let post_id = create_post(&client, &owner, cid).await;

    let (_bu, _bid, bot) = register_login(&client, "vfsalphawbot").await;
    put_profile(&client, &bot, json!({"bot": true})).await;
    let bot_reply = create_alpha_reply(&client, &bot, post_id, "reply written through alpha").await;

    let (_vu, _vid, viewer) = register_login(&client, "vfsalphawviewer").await;

    put_settings(&client, &viewer, json!({"ignore_bots": 0})).await;
    let ids = alpha_comments(&client, post_id, Some(&viewer)).await;
    assert!(
        ids.contains(&bot_reply),
        "ignore_bots=0 must return the reply written through alpha: {:?}",
        ids
    );

    put_settings(&client, &viewer, json!({"ignore_bots": 1})).await;
    let ids = alpha_comments(&client, post_id, Some(&viewer)).await;
    assert!(
        !ids.contains(&bot_reply),
        "a reply written through /api/alpha/comment must be stamped from_bot, \
         or the alpha filter has nothing to filter: {:?}",
        ids
    );
}

/// Hide is a *filter*; Blur and Transparent are *rendering* instructions, and the
/// difference only exists if the payload says which replies are a bot's.
///
/// This is the half of the feature that was missing. The write paths stamp
/// `post_reply.from_bot` (the filter reads it, and it was fixed to do so), but
/// neither reply payload carried the flag: `CommentResponse` had no such field,
/// and the alpha `comment_view` selected the *author's* `bot` flag instead — which
/// is the account's setting today, not the provenance of the reply. A viewer on
/// Blur therefore received a bot's comment looking exactly like an ordinary one,
/// which is indistinguishable from the setting not existing.
///
/// Both listings are asserted, and both directions: a flag that appears on one
/// surface and not the other is the shape this whole file exists to catch, and a
/// "must be false" assertion with no "must be true" beside it passes vacuously the
/// day the field disappears.
#[tokio::test]
async fn reply_payloads_carry_from_bot_so_a_blur_viewer_can_render_it() {
    let client = reqwest::Client::new();
    let (_u, _id, owner) = register_login(&client, "vfsdtoowner").await;
    let cid = create_community(&client, &owner).await;
    let post_id = create_post(&client, &owner, cid).await;

    let human = create_reply(&client, &owner, post_id, "an ordinary reply").await;
    let bot_token = a_bot(&client).await;
    let bot = create_reply(&client, &bot_token, post_id, "a bot's reply").await;
    assert_ne!(human, bot, "the fixtures must be two different replies");

    // ── the flag is on the reply, where the filter and the client read it ──
    let in_db: bool = sqlx::query_scalar("SELECT from_bot FROM post_reply WHERE id = $1")
        .bind(bot)
        .fetch_one(&pool().await)
        .await
        .expect("the bot's reply must exist");
    assert!(
        in_db,
        "the write path must stamp from_bot on the reply itself"
    );

    // ── GET /api/comments ─────────────────────────────────────────────────
    let body: Value = get_json(
        &client,
        &format!("{}/api/comments?post_id={}", base_url(), post_id),
        None,
    )
    .send()
    .await
    .expect("core comment list failed")
    .json()
    .await
    .expect("core comment list non-JSON");
    let rows = body["comments"]
        .as_array()
        .unwrap_or_else(|| panic!("no comments array: {body}"));
    let core_flag = |id: i64| -> Option<bool> {
        rows.iter()
            .find(|c| c["id"].as_i64() == Some(id))
            .and_then(|c| c["from_bot"].as_bool())
    };
    assert_eq!(
        core_flag(bot),
        Some(true),
        "the bot's reply must carry from_bot=true: {body}"
    );
    assert_eq!(
        core_flag(human),
        Some(false),
        "an ordinary reply must carry from_bot=false: {body}"
    );

    // ── GET /api/alpha/comment/list — what the deployed client reads ──────
    let body: Value = get_json(
        &client,
        &format!(
            "{}/api/alpha/comment/list?post_id={}&max=50",
            base_url(),
            post_id
        ),
        None,
    )
    .send()
    .await
    .expect("alpha comment list failed")
    .json()
    .await
    .expect("alpha comment list non-JSON");
    let rows = body["comments"]
        .as_array()
        .unwrap_or_else(|| panic!("no alpha comments array: {body}"));
    let alpha_flag = |id: i64| -> Option<bool> {
        rows.iter()
            .find(|c| c["comment"]["id"].as_i64() == Some(id) || c["id"].as_i64() == Some(id))
            .and_then(|c| {
                c["comment"]
                    .get("from_bot")
                    .and_then(|v| v.as_bool())
                    .or_else(|| c.get("from_bot").and_then(|v| v.as_bool()))
            })
    };
    assert_eq!(
        alpha_flag(bot),
        Some(true),
        "the alpha payload must carry it too, or the client is told nothing: {body}"
    );
    assert_eq!(
        alpha_flag(human),
        Some(false),
        "and must not invent it for an ordinary reply: {body}"
    );
}

#[tokio::test]
async fn bot_and_reposter_settings_act_on_their_own_flag() {
    let client = reqwest::Client::new();
    let (_u, _id, owner) = register_login(&client, "vfssplitowner").await;
    let cid = create_community(&client, &owner).await;

    let name = unique("vfssplitfeed");
    let resp = client
        .post(&format!("{}/api/feeds", base_url()))
        .header("Authorization", format!("Bearer {}", owner))
        .json(&json!({
            "title": "Settings are separate",
            "name": &name,
            "description": "bots and reposters are different flags",
            "community_ids": [cid]
        }))
        .send()
        .await
        .expect("create feed failed");
    let body: Value = resp.json().await.expect("create feed non-JSON");
    let feed_id = body["id"].as_i64().expect("no feed id");

    // A bot, a reposter, and an ordinary account. `reposter` is self-declared;
    // both are stamped by `author_provenance` at post creation.
    let (_bu, _bid, bot) = register_login(&client, "vfssplitbot").await;
    put_profile(&client, &bot, json!({"bot": true})).await;
    let bot_post = create_post(&client, &bot, cid).await;

    let (_ru, _rid, reposter) = register_login(&client, "vfssplitreposter").await;
    put_profile(&client, &reposter, json!({"reposter": true})).await;
    let reposter_post = create_post(&client, &reposter, cid).await;

    // Hiding reposts must not hide bot posts, and hiding bots must not hide
    // reposts: two settings, two columns. Swapping the two predicates inside
    // `post_predicates` passes every bot-only test in this file.
    let (_rviewer, _rvid, hides_reposts) = register_login(&client, "vfssplitrv").await;
    put_settings(&client, &hides_reposts, json!({"ignore_reposters": 1})).await;
    let (ids, _t) = feed_items(&client, feed_id, Some(&hides_reposts)).await;
    assert!(
        !ids.contains(&reposter_post),
        "ignore_reposters=1 must hide the reposter's post: {:?}",
        ids
    );
    assert!(
        ids.contains(&bot_post),
        "hiding reposts must not hide a bot's post: {:?}",
        ids
    );

    let (_bviewer, _bvid, hides_bots) = register_login(&client, "vfssplitbv").await;
    put_settings(&client, &hides_bots, json!({"ignore_bots": 1})).await;
    let (ids, _t) = feed_items(&client, feed_id, Some(&hides_bots)).await;
    assert!(
        !ids.contains(&bot_post),
        "ignore_bots=1 must hide the bot's post: {:?}",
        ids
    );
    assert!(
        ids.contains(&reposter_post),
        "hiding bots must not hide a reposter's post: {:?}",
        ids
    );
}

// ══════════════════════════════════════════════════════════════
// Registry: a new listing cannot quietly skip the filter
// ══════════════════════════════════════════════════════════════

/// Every query in `backend/src` that (a) reads `post` or `post_reply`, (b) has
/// an `ORDER BY` or `LIMIT` — i.e. returns rows to somebody — and (c) takes a
/// viewer, with what it does about that viewer.
///
/// `false` is allowed only with a reason, and the reason has to name upstream
/// behaviour rather than a preference.
const VIEWER_AWARE_LISTINGS: &[(&str, &str, bool, &str)] = &[
    (
        "post.rs",
        "list_posts",
        true,
        "GET /api/posts — the main listing",
    ),
    (
        "alpha_post_pm.rs",
        "post_list",
        true,
        "GET /api/alpha/post/list",
    ),
    ("tag.rs", "get_posts", true, "GET /api/tags/:name/posts"),
    (
        "topic.rs",
        "topic_posts",
        true,
        "GET /api/topics/:path/posts",
    ),
    ("feed.rs", "feed_items", true, "GET /api/feeds/:id/items"),
    ("comment.rs", "list_comments", true, "GET /api/comments"),
    (
        "alpha_user_reply.rs",
        "comment_list",
        true,
        "GET /api/alpha/comment/list",
    ),
    (
        "favorite.rs",
        "list_favorites",
        false,
        "GET /api/favorites — the viewer's own saved posts. Every row is there \
         because they saved it, so hiding one would make the save button look \
         broken; pyfedi's saved-post list (`app/user/routes.py`) has no \
         ignore_bots branch either.",
    ),
];

/// (file, function, body) for every function in `backend/src`.
fn source_functions() -> Vec<(String, String, String)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("backend")
        .join("src");
    let mut out = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {}", dir.display(), e))
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|x| x == "rs").unwrap_or(false))
        .collect();
    entries.sort();

    for path in entries {
        let file = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        let text = std::fs::read_to_string(&path).expect("read source");
        let mut current: Option<(String, String)> = None;
        for line in text.lines() {
            let trimmed = line.trim_start();
            let is_fn = trimmed.starts_with("fn ")
                || trimmed.starts_with("async fn ")
                || trimmed.starts_with("pub fn ")
                || trimmed.starts_with("pub async fn ")
                || trimmed.starts_with("pub(crate) fn ")
                || trimmed.starts_with("pub(crate) async fn ");
            if is_fn {
                if let Some((name, body)) = current.take() {
                    out.push((file.clone(), name, body));
                }
                let name = trimmed
                    .split("fn ")
                    .nth(1)
                    .and_then(|rest| {
                        rest.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                            .next()
                    })
                    .unwrap_or_default()
                    .to_string();
                current = Some((name, String::new()));
                continue;
            }
            if let Some((_, body)) = current.as_mut() {
                body.push_str(line);
                body.push('\n');
            }
        }
        if let Some((name, body)) = current.take() {
            out.push((file.clone(), name, body));
        }
    }
    out
}

/// A reader of posts or replies that takes a viewer and returns ordered rows.
fn is_viewer_aware_listing(body: &str) -> bool {
    let reads_posts = body.contains("FROM post ")
        || body.contains("FROM post\n")
        || body.contains("FROM post_reply");
    let ordered = body.contains("ORDER BY") || body.contains("LIMIT");
    let takes_viewer = body.contains("auth: OptionalAuthUser")
        || body.contains("auth: AuthUser")
        || body.contains("_auth: OptionalAuthUser");
    reads_posts && ordered && takes_viewer
}

#[test]
fn every_viewer_aware_listing_applies_the_filter() {
    let functions = source_functions();
    assert!(
        functions.len() > 200,
        "the scan found only {} functions — the source layout changed and this \
         test is no longer looking where the listings are",
        functions.len()
    );

    let actual: Vec<(String, String, String)> = functions
        .into_iter()
        .filter(|(_, _, body)| is_viewer_aware_listing(body))
        .collect();

    let mut actual_keys: Vec<String> = actual
        .iter()
        .map(|(f, n, _)| format!("{}:{}", f, n))
        .collect();
    actual_keys.sort();

    let mut expected_keys: Vec<String> = VIEWER_AWARE_LISTINGS
        .iter()
        .map(|(f, n, _, _)| format!("{}:{}", f, n))
        .collect();
    expected_keys.sort();

    assert_eq!(
        actual_keys, expected_keys,
        "\nThe set of viewer-aware post/reply listings changed.\n\
         If a listing was added: apply `viewer_visibility` and list it above.\n\
         If a listing was removed: remove it above.\n\
         A listing that reads a viewer and does not filter is the bug this \
         test exists to catch — the surface nobody wrote a behaviour test for."
    );

    for (file, name, body) in &actual {
        let expected = VIEWER_AWARE_LISTINGS
            .iter()
            .find(|(f, n, _, _)| f == file && n == name)
            .unwrap_or_else(|| panic!("{}:{} not in the registry", file, name));
        if !expected.2 {
            continue;
        }
        assert!(
            // A `ThreadView` resolves the viewer's visibility *and* their moderator
            // exemption, so it consults the settings — by the same call this asserts
            // on, one level down. Accepting it keeps the invariant (a registered
            // listing filters for its viewer) while allowing the resolution to move
            // somewhere both halves of the rule can see it.
            body.contains("viewer_visibility(")
                || body.contains("ThreadView::for_post(")
                || body.contains("ThreadView::for_community("),
            "{}:{} is registered as filtered but does not consult the viewer's \
             settings",
            file,
            name
        );
        let applies = body.contains("predicates()")
            || body.contains("post_predicates(")
            || body.contains("comment_predicates(")
            // `reply_predicates` is `comment_predicates` plus the viewer's own
            // low-score hide rule, which is the predicate this assertion is about.
            || body.contains("reply_predicates(");
        assert!(
            applies,
            "{}:{} reads the viewer's settings and then discards them — nothing \
             in the body appends the predicates to a query",
            file, name
        );
    }
}

#[test]
fn the_registry_covers_both_tables() {
    // Replies and posts carry different provenance columns, and the predicate
    // builders differ (`post_predicates` vs `comment_predicates`). A registry
    // that only ever saw posts would let the reply side rot.
    let files: Vec<&str> = VIEWER_AWARE_LISTINGS
        .iter()
        .map(|(f, _, _, _)| *f)
        .collect();
    assert!(
        files.contains(&"comment.rs") || files.contains(&"alpha_user_reply.rs"),
        "no reply listing is registered — the reply filter is untested"
    );
    assert!(files.contains(&"post.rs"), "no post listing is registered");
}
