//! pyfedi v1.9.8 parity — the delta from daaaff92 (v1.9.0 baseline) to
//! origin/main 15a20f87 (v1.9.8 tag c8559de5).
//!
//! | test | proves |
//! |---|---|
//! | `non_toggling_post_votes_keep_the_same_direction` | repeating /post/upvote or /post/downvote leaves the vote in place (unlike /post/like), flipping changes the vote and the tally exactly, emoji is stored |
//! | `non_toggling_comment_votes_keep_the_same_direction` | same rule on /comment/upvote|downvote, and post_reply counters move |
//! | `downvote_refused_by_community_mode_is_a_noop` | the community's `downvote_accept_mode = -1` blocks the new downvote route without an error response (upstream returns the post view) |
//!
//! Run: PIEFED_TEST_URL=http://localhost:8099 DATABASE_URL=... \
//!   cargo test --package ferrisfeed-tests --test v198_tests -- --test-threads=1

use serde_json::{json, Value};
use sqlx::PgPool;

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect("PIEFED_TEST_URL must point at a running backend")
}

fn unique(suffix: &str) -> String {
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

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database");
    PgPool::connect(&url).await.expect("connect to test database")
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("http client")
}

async fn register(client: &reqwest::Client, db: &PgPool, suffix: &str) -> (i64, String) {
    let username = unique(suffix);
    let password = "piefed-test-pw-1";
    let resp = client
        .post(format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@example.org", username),
            "password": password
        }))
        .send()
        .await
        .expect("register failed");
    assert!(resp.status().is_success(), "register: {}", resp.status());
    let resp = client
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": username, "password": password}))
        .send()
        .await
        .expect("login failed");
    let body: Value = resp.json().await.expect("login json");
    let token = body["token"].as_str().expect("token").to_string();
    let id: i64 = sqlx::query_scalar(r#"SELECT id FROM "user" WHERE user_name = $1"#)
        .bind(&username)
        .fetch_one(db)
        .await
        .expect("user id");
    (id, token)
}

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "name": unique("v198c"),
            "title": "v1.9.8 parity",
            "description": "delta tests"
        }))
        .send()
        .await
        .expect("create community");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "community ({status}): {body}");
    body["id"]
        .as_i64()
        .or_else(|| body["community"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id in {body}"))
}

async fn create_post(client: &reqwest::Client, token: &str, community_id: i64) -> i64 {
    let resp = client
        .post(format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "title": unique("v198p"),
            "community_id": community_id,
            "body": "vote target"
        }))
        .send()
        .await
        .expect("create post");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "post ({status}): {body}");
    body["id"]
        .as_i64()
        .unwrap_or_else(|| panic!("no post id in {body}"))
}

async fn create_reply(client: &reqwest::Client, token: &str, post_id: i64) -> i64 {
    let resp = client
        .post(format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "body": unique("v198r")}))
        .send()
        .await
        .expect("create reply");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "reply ({status}): {body}");
    body["id"]
        .as_i64()
        .or_else(|| body["comment"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no reply id in {body}"))
}

async fn vote(
    client: &reqwest::Client,
    token: &str,
    path: &str,
    body: Value,
) -> Value {
    let resp = client
        .post(format!("{}/api/alpha/{path}", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&body)
        .send()
        .await
        .expect("vote request");
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    assert!(
        status.is_success(),
        "POST /api/alpha/{path} -> {status}: {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

#[tokio::test]
async fn non_toggling_post_votes_keep_the_same_direction() {
    let db = pool().await;
    let client = client();
    let (author_id, author_token) = register(&client, &db, "v198pa").await;
    let (voter_id, voter_token) = register(&client, &db, "v198pv").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;
    let _ = author_id;

    vote(&client, &voter_token, "post/upvote", json!({"post_id": post_id})).await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, p.score, p.up_votes, p.down_votes FROM post_vote v \
         JOIN post p ON p.id = v.post_id WHERE v.user_id = $1 AND v.post_id = $2",
    )
    .bind(voter_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("vote row after first upvote");
    assert_eq!((value, score, up, down), (1, 1, 1, 0));

    // Repeating the same direction must NOT remove the vote.
    vote(&client, &voter_token, "post/upvote", json!({"post_id": post_id})).await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, p.score, p.up_votes, p.down_votes FROM post_vote v \
         JOIN post p ON p.id = v.post_id WHERE v.user_id = $1 AND v.post_id = $2",
    )
    .bind(voter_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("vote row after repeated upvote");
    assert_eq!((value, score, up, down), (1, 1, 1, 0));

    // Downvote flips it; the tally moves by 2 with both counters kept exact.
    vote(&client, &voter_token, "post/downvote", json!({"post_id": post_id})).await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, p.score, p.up_votes, p.down_votes FROM post_vote v \
         JOIN post p ON p.id = v.post_id WHERE v.user_id = $1 AND v.post_id = $2",
    )
    .bind(voter_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("vote row after flip");
    assert_eq!((value, score, up, down), (-1, -1, 0, 1));

    // Repeating the downvote leaves it.
    vote(&client, &voter_token, "post/downvote", json!({"post_id": post_id})).await;
    let (value, score): (i32, i32) = sqlx::query_as(
        "SELECT v.value, p.score FROM post_vote v JOIN post p ON p.id = v.post_id \
         WHERE v.user_id = $1 AND v.post_id = $2",
    )
    .bind(voter_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("vote row after repeated downvote");
    assert_eq!((value, score), (-1, -1));

    // Emoji is accepted on the vote body and stored; upvote returns to +1.
    vote(
        &client,
        &voter_token,
        "post/upvote",
        json!({"post_id": post_id, "emoji": "🚀", "private": true}),
    )
    .await;
    let (value, emoji): (i32, Option<String>) =
        sqlx::query_as("SELECT value, emoji FROM post_vote WHERE user_id = $1 AND post_id = $2")
            .bind(voter_id)
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("vote row with emoji");
    assert_eq!((value, emoji.as_deref()), (1, Some("🚀")));
}

#[tokio::test]
async fn non_toggling_comment_votes_keep_the_same_direction() {
    let db = pool().await;
    let client = client();
    let (_author_id, author_token) = register(&client, &db, "v198ca").await;
    let (voter_id, voter_token) = register(&client, &db, "v198cv").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;
    let reply_id = create_reply(&client, &author_token, post_id).await;

    vote(
        &client,
        &voter_token,
        "comment/upvote",
        json!({"comment_id": reply_id}),
    )
    .await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, r.score, r.up_votes, r.down_votes FROM post_reply_vote v \
         JOIN post_reply r ON r.id = v.post_reply_id WHERE v.user_id = $1 AND v.post_reply_id = $2",
    )
    .bind(voter_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .expect("reply vote row");
    assert_eq!((value, score, up, down), (1, 1, 1, 0));

    vote(
        &client,
        &voter_token,
        "comment/upvote",
        json!({"comment_id": reply_id}),
    )
    .await;
    let (value, score): (i32, i32) = sqlx::query_as(
        "SELECT v.value, r.score FROM post_reply_vote v \
         JOIN post_reply r ON r.id = v.post_reply_id WHERE v.user_id = $1 AND v.post_reply_id = $2",
    )
    .bind(voter_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .expect("reply vote row repeated");
    assert_eq!((value, score), (1, 1));

    vote(
        &client,
        &voter_token,
        "comment/downvote",
        json!({"comment_id": reply_id}),
    )
    .await;
    let (value, score, up, down): (i32, i32, i32, i32) = sqlx::query_as(
        "SELECT v.value, r.score, r.up_votes, r.down_votes FROM post_reply_vote v \
         JOIN post_reply r ON r.id = v.post_reply_id WHERE v.user_id = $1 AND v.post_reply_id = $2",
    )
    .bind(voter_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .expect("reply vote row flipped");
    assert_eq!((value, score, up, down), (-1, -1, 0, 1));
}

#[tokio::test]
async fn downvote_refused_by_community_mode_is_a_noop() {
    let db = pool().await;
    let client = client();
    let (_author_id, author_token) = register(&client, &db, "v198da").await;
    let (voter_id, voter_token) = register(&client, &db, "v198dv").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;

    sqlx::query("UPDATE community SET downvote_accept_mode = -1 WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .expect("disable downvotes");
    let _ = vote(
        &client,
        &voter_token,
        "post/downvote",
        json!({"post_id": post_id}),
    )
    .await;
    let votes: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM post_vote WHERE user_id = $1 AND post_id = $2")
            .bind(voter_id)
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("count votes");
    assert_eq!(votes, 0, "mode -1 must refuse the downvote");
    let score: i32 = sqlx::query_scalar("SELECT score FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&db)
        .await
        .expect("post score");
    assert_eq!(score, 0);
}

#[tokio::test]
async fn keyword_filters_crud_and_ownership() {
    let db = pool().await;
    let client = client();
    let (_a, owner_token) = register(&client, &db, "v198fa").await;
    let (_b, other_token) = register(&client, &db, "v198fb").await;
    let base = format!("{}/api/alpha", base_url());

    let resp = client
        .post(format!("{base}/user/filter"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .json(&json!({
            "title": "spoilers",
            "filter_home": true,
            "filter_posts": true,
            "filter_replies": false,
            "hide_type": "Hide",
            "expire_after": "2030-01-02",
            "keywords": "spoiler\nleak"
        }))
        .send()
        .await
        .expect("create filter");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "create filter ({status}): {body}");
    let filter_id = body["id"].as_i64().expect("filter id");
    assert_eq!(body["hide_type"], "Hide");
    assert_eq!(body["expire_after"], "2030-01-02");
    assert_eq!(body["filter_replies"], false);

    // List is ordered by title and carries the same shape.
    let list: Value = client
        .get(format!("{base}/user/filter/list"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .send()
        .await
        .expect("list filters")
        .json()
        .await
        .expect("list json");
    assert!(
        list["filters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"].as_i64() == Some(filter_id)),
        "created filter missing from list: {list}"
    );
    assert_eq!(list["next_page"], Value::Null);

    // A different user may not read, edit or delete it.
    for (method, path, payload) in [
        (reqwest::Method::GET, format!("{base}/user/filter?filter_id={filter_id}"), None),
        (reqwest::Method::PUT, format!("{base}/user/filter"), Some(json!({"filter_id": filter_id, "title": "stolen"}))),
        (reqwest::Method::POST, format!("{base}/user/filter/delete"), Some(json!({"filter_id": filter_id}))),
    ] {
        let mut req = client
            .request(method, path)
            .header("Authorization", format!("Bearer {other_token}"));
        if let Some(p) = payload {
            req = req.json(&p);
        }
        let resp = req.send().await.expect("ownership request");
        assert_eq!(resp.status().as_u16(), 400, "other user must be refused with upstream's API envelope");
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        assert_eq!(body["message"], "incorrect_login");
    }

    // Edit: partial fields keep the rest; explicit null clears expire_after.
    let updated: Value = client
        .put(format!("{base}/user/filter"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .json(&json!({"filter_id": filter_id, "hide_type": "Transparent", "expire_after": null}))
        .send()
        .await
        .expect("update filter")
        .json()
        .await
        .expect("update json");
    assert_eq!(updated["hide_type"], "Transparent");
    assert_eq!(updated["expire_after"], Value::Null);
    assert_eq!(updated["title"], "spoilers");

    // Delete then GET is a 404 ("filter does not exist").
    let resp = client
        .post(format!("{base}/user/filter/delete"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .json(&json!({"filter_id": filter_id}))
        .send()
        .await
        .expect("delete filter");
    assert!(resp.status().is_success());
    let resp = client
        .get(format!("{base}/user/filter?filter_id={filter_id}"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .send()
        .await
        .expect("get deleted filter");
    assert_eq!(resp.status().as_u16(), 400);
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        body["message"].as_str() == Some("filter does not exist"),
        "missing-filter error must carry upstream's message: {body}"
    );
}

#[tokio::test]
async fn block_list_all_groups_and_flair_block() {
    let db = pool().await;
    let client = client();
    let (_a, owner_token) = register(&client, &db, "v198ba").await;
    let (other_id, other_token) = register(&client, &db, "v198bb").await;
    let community_id = create_community(&client, &owner_token).await;
    let base = format!("{}/api/alpha", base_url());

    // Block the other user, the community, a domain, an instance.
    let resp = client
        .post(format!("{base}/user/block"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .json(&json!({"person_id": other_id, "block": true}))
        .send()
        .await
        .expect("block user");
    assert!(resp.status().is_success());
    let resp = client
        .post(format!("{base}/community/block"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .json(&json!({"community_id": community_id, "block": true}))
        .send()
        .await
        .expect("block community");
    assert!(resp.status().is_success());

    let domain_name = unique("domain") + ".example";
    sqlx::query("INSERT INTO domain (name) VALUES ($1)")
        .bind(&domain_name)
        .execute(&db)
        .await
        .expect("insert domain");
    let resp = client
        .post(format!("{base}/domain/block"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .json(&json!({"domain": domain_name, "block": true}))
        .send()
        .await
        .expect("block domain");
    assert!(resp.status().is_success());

    // Flair: create one via alpha, block it, then list_all must include it.
    let resp = client
        .post(format!("{base}/community/flair"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .json(&json!({"community_id": community_id, "flair_title": "v198 flair"}))
        .send()
        .await
        .expect("create flair");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "create flair ({status}): {body}");
    let flair_id: i64 = sqlx::query_scalar(
        "SELECT id FROM community_flair WHERE community_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(community_id)
    .fetch_one(&db)
    .await
    .expect("flair id");

    let resp = client
        .post(format!("{base}/community/flair/block"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .json(&json!({"flair_id": flair_id, "block": true}))
        .send()
        .await
        .expect("block flair");
    let status = resp.status();
    let blocked_view: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "flair block ({status}): {blocked_view}");
    assert_eq!(blocked_view["blocked"], true);
    let row_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM community_flair_block WHERE user_id = \
         (SELECT id FROM \"user\" WHERE user_name LIKE 'v198ba%' ORDER BY id DESC LIMIT 1) \
         AND community_flair_id = $1",
    )
    .bind(flair_id)
    .fetch_one(&db)
    .await
    .expect("count flair blocks");
    assert_eq!(row_count, 1);

    // Viewing the community as the owner marks the blocked flair.
    let community: Value = client
        .get(format!("{base}/community?id={community_id}"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .send()
        .await
        .expect("get community")
        .json()
        .await
        .expect("community json");
    let flairs = community["community_view"]["flair_list"]
        .as_array()
        .expect("flair_list array");
    let blocked = flairs
        .iter()
        .find(|f| f["id"].as_i64() == Some(flair_id))
        .expect("flair in community view");
    assert_eq!(blocked["blocked"], true);

    let list: Value = client
        .get(format!("{base}/user/block/list_all"))
        .header("Authorization", format!("Bearer {owner_token}"))
        .send()
        .await
        .expect("list blocks")
        .json()
        .await
        .expect("list json");
    assert_eq!(list["users"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["users"][0]["id"].as_i64(), Some(other_id));
    assert_eq!(
        list["communities"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["community"]["id"].as_i64() == Some(community_id))
            .count(),
        1,
        "{list}"
    );
    assert!(
        list["domains"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"].as_str() == Some(domain_name.as_str()) && d["blocked"] == true),
        "{list}"
    );
    assert!(
        list["flair"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"].as_i64() == Some(flair_id) && f["blocked"] == true),
        "{list}"
    );
    assert_eq!(list["next_page"], Value::Null);
    let _ = other_token;
}

#[tokio::test]
async fn community_and_site_expose_v198_fields() {
    let db = pool().await;
    let client = client();
    let (_a, token) = register(&client, &db, "v198sa").await;
    let base = format!("{}/api/alpha", base_url());
    let community_name = unique("v198site");

    let resp = client
        .post(format!("{base}/community"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "name": community_name,
            "title": "v198 site fields",
            "description": "fields",
            "ai_generated": true,
            "downvote_accept_mode": 2
        }))
        .send()
        .await
        .expect("create community");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "create community ({status}): {body}");
    let community_id = body["community_view"]["community"]["id"]
        .as_i64()
        .expect("community id");
    let cv = &body["community_view"]["community"];
    assert_eq!(cv["ai_generated"], true);
    assert_eq!(cv["downvote_accept_mode"], 2);

    // Edit through alpha keeps/replaces both fields.
    let resp = client
        .put(format!("{base}/community"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "community_id": community_id,
            "ai_generated": false,
            "downvote_accept_mode": -1
        }))
        .send()
        .await
        .expect("edit community");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "edit community ({status}): {body}");
    assert_eq!(body["community_view"]["community"]["ai_generated"], false);
    assert_eq!(body["community_view"]["community"]["downvote_accept_mode"], -1);

    // Site view carries the five v1.9.8 booleans.
    let site: Value = client
        .get(format!("{base}/site"))
        .send()
        .await
        .expect("get site")
        .json()
        .await
        .expect("site json");
    for key in [
        "captcha_enabled",
        "require_email_verification",
        "new_account_posts_need_approval",
        "allow_local_image_posts",
    ] {
        assert!(
            site["site"].get(key).map(|v| v.is_boolean()).unwrap_or(false),
            "site missing boolean {key}: {site}"
        );
    }
    let chooser: Value = client
        .get(format!("{base}/site/instance_chooser"))
        .send()
        .await
        .expect("get chooser")
        .json()
        .await
        .expect("chooser json");
    assert!(chooser.get("new_account_posts_need_approval").map(|v| v.is_boolean()).unwrap_or(false), "{chooser}");
    assert!(chooser.get("allow_local_image_posts").map(|v| v.is_boolean()).unwrap_or(false), "{chooser}");
}

async fn grant_admin(db: &PgPool, user_id: i64) {
    sqlx::query("INSERT INTO role (name) SELECT 'Admin' WHERE NOT EXISTS (SELECT 1 FROM role WHERE lower(name) = 'admin')")
        .execute(db)
        .await
        .expect("ensure admin role");
    sqlx::query(
        "INSERT INTO user_role (user_id, role_id) \
         SELECT $1, id FROM role WHERE lower(name) = 'admin' AND NOT EXISTS \
         (SELECT 1 FROM user_role WHERE user_id = $1 AND role_id = role.id) LIMIT 1",
    )
    .bind(user_id)
    .execute(db)
    .await
    .expect("grant admin role");
}

#[tokio::test]
async fn site_ban_expiry_moderator_guard_and_modlog_remove_data() {
    let db = pool().await;
    let client = client();
    let (actor_id, actor_token) = register(&client, &db, "v198admin").await;
    grant_admin(&db, actor_id).await;
    let (target_id, _t) = register(&client, &db, "v198target").await;
    let (plain_id, _p) = register(&client, &db, "v198plain").await;
    let (exp_id, _e) = register(&client, &db, "v198exp").await;
    let base = format!("{}/api/alpha", base_url());

    // A ban in the past is refused.
    let resp = client
        .post(format!("{base}/user/ban"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .json(&json!({"person_id": exp_id, "expires_at": "2020-01-01T00:00:00.000000Z"}))
        .send()
        .await
        .expect("past ban");
    assert_eq!(resp.status().as_u16(), 400);
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(body["message"].as_str().unwrap_or("").starts_with("expires_at must be a time in the future"), "{body}");

    // Ban with purge_content=true logs remove_data=true.
    let resp = client
        .post(format!("{base}/user/ban"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .json(&json!({"person_id": target_id, "purge_content": true, "reason": "spam"}))
        .send()
        .await
        .expect("purge ban");
    assert!(resp.status().is_success());
    let banned: bool = sqlx::query_scalar("SELECT banned FROM \"user\" WHERE id = $1")
        .bind(target_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(banned);

    // Plain ban logs remove_data=false.
    let resp = client
        .post(format!("{base}/user/ban"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .json(&json!({"person_id": plain_id, "purge_content": false, "reason": "plain"}))
        .send()
        .await
        .expect("plain ban");
    assert!(resp.status().is_success());

    // Future expires_at is stored on banned_until.
    let resp = client
        .post(format!("{base}/user/ban"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .json(&json!({"person_id": exp_id, "expires_at": "2099-01-01T00:00:00.000000Z"}))
        .send()
        .await
        .expect("future ban");
    assert!(resp.status().is_success(), "{:?}", resp.status());
    let until: bool = sqlx::query_scalar("SELECT banned_until IS NOT NULL FROM \"user\" WHERE id = $1")
        .bind(exp_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(until, "banned_until must be persisted");

    // Alpha modlog exposes ModBan with remove_data and banned_person.
    let modlog: Value = client
        .get(format!("{base}/modlog?limit=50"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .send()
        .await
        .expect("modlog")
        .json()
        .await
        .expect("modlog json");
    let ban_entries = modlog["banned"].as_array().expect("banned array");
    let purge_entry = ban_entries
        .iter()
        .find(|e| e["banned_person"]["id"].as_i64() == Some(target_id))
        .unwrap_or_else(|| panic!("purge ban missing from modlog: {modlog}"));
    assert_eq!(purge_entry["mod_ban"]["banned"], true);
    assert_eq!(purge_entry["mod_ban"]["remove_data"], true);
    let plain_entry = ban_entries
        .iter()
        .find(|e| e["banned_person"]["id"].as_i64() == Some(plain_id))
        .expect("plain ban in modlog");
    assert_eq!(plain_entry["mod_ban"]["remove_data"], false);

    // Unban clears banned_until and logs a banned=false ModBan entry.
    let resp = client
        .post(format!("{base}/user/unban"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .json(&json!({"person_id": exp_id}))
        .send()
        .await
        .expect("unban");
    assert!(resp.status().is_success());
    let until_after: bool =
        sqlx::query_scalar("SELECT banned_until IS NULL FROM \"user\" WHERE id = $1")
            .bind(exp_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(until_after);
    let modlog: Value = client
        .get(format!("{base}/modlog?limit=50"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .send()
        .await
        .expect("modlog after unban")
        .json()
        .await
        .unwrap_or(Value::Null);
    assert!(
        modlog["banned"]
            .as_array()
            .map(|a| a.iter().any(|e| {
                e["banned_person"]["id"].as_i64() == Some(exp_id)
                    && e["mod_ban"]["banned"] == false
            }))
            .unwrap_or(false),
        "{modlog}"
    );
    let unbanned_row: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM mod_log WHERE action = 'unban_user' AND target_user_id = $1)",
    )
    .bind(exp_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(unbanned_row);

    // Banning a community moderator is refused with upstream's message.
    let community_id = create_community(&client, &actor_token).await;
    sqlx::query(
        "INSERT INTO community_member (user_id, community_id, role, joined) VALUES ($1, $2, 2, NOW()) \
         ON CONFLICT (user_id, community_id) DO UPDATE SET role = 2",
    )
    .bind(target_id)
    .bind(community_id)
    .execute(&db)
    .await
    .expect("make target a moderator");
    let resp = client
        .post(format!("{base}/community/moderate/ban"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .json(&json!({"community_id": community_id, "person_id": target_id}))
        .send()
        .await
        .expect("ban moderator");
    assert_eq!(resp.status().as_u16(), 400);
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert_eq!(body["message"], "Cannot ban a moderator", "{body}");

    // A normal member ban logs a ModBanFromCommunity entry.
    let resp = client
        .post(format!("{base}/community/moderate/ban"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .json(&json!({"community_id": community_id, "person_id": plain_id, "reason": "rule 1"}))
        .send()
        .await
        .expect("ban member");
    assert!(resp.status().is_success(), "{:?}", resp.status());
    let modlog: Value = client
        .get(format!("{base}/modlog?limit=50"))
        .header("Authorization", format!("Bearer {actor_token}"))
        .send()
        .await
        .expect("modlog after community ban")
        .json()
        .await
        .expect("modlog json");
    let entries = modlog["banned_from_community"]
        .as_array()
        .expect("banned_from_community array");
    assert!(
        entries.iter().any(|e| {
            e["banned_person"]["id"].as_i64() == Some(plain_id)
                && e["mod_ban_from_community"]["banned"] == true
                && e["mod_ban_from_community"]["community_id"].as_i64() == Some(community_id)
        }),
        "{modlog}"
    );
}

async fn post_register(client: &reqwest::Client, body: Value) -> (u16, Value) {
    let resp = client
        .post(format!("{}/api/alpha/user/register", base_url()))
        .json(&body)
        .send()
        .await
        .expect("register request");
    let status = resp.status().as_u16();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    (status, body)
}

async fn set_registration_settings(
    db: &PgPool,
    mode: &str,
    question: Option<&str>,
    captcha: bool,
    email_verification: bool,
) {
    sqlx::query(
        "UPDATE settings SET registration_mode = $1, application_question = $2, \
         captcha_enabled = $3, email_verification = $4",
    )
    .bind(mode)
    .bind(question)
    .bind(captcha)
    .bind(email_verification)
    .execute(db)
    .await
    .expect("update settings");
}

#[tokio::test]
async fn alpha_registration_validation_and_outcomes() {
    let db = pool().await;
    let client = client();
    set_registration_settings(&db, "Open", None, false, false).await;

    let username = unique("v198reg");
    let email = format!("{}@example.org", unique("regmail"));

    // Mismatched password.
    let (status, body) = post_register(
        &client,
        json!({"username": unique("bad"), "email": format!("{}@x.org", unique("m")),
               "password": "correct-horse-9", "password_verify": "other-horse-9"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "passwords don't match", "{body}");
    assert_eq!(body["code"], 400);

    // Simple passwords: dictionary, sequential, all one character.
    for pw in ["password", "PASSWORD", "aaaaaaaa", "11111111"] {
        let (status, body) = post_register(
            &client,
            json!({"username": unique("simple"), "email": format!("{}@x.org", unique("s")),
                   "password": pw, "password_verify": pw}),
        )
        .await;
        assert_eq!(status, 400, "pw {pw}: {body}");
        assert_eq!(body["message"], "password is too simple", "pw {pw}: {body}");
    }

    // Length check.
    let (status, body) = post_register(
        &client,
        json!({"username": unique("short"), "email": format!("{}@x.org", unique("l")),
               "password": "abc1234", "password_verify": "abc1234"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "password must be between 8 and 128 characters");

    // Upstream's username message is the typo'd "password contains invalid characters".
    let (status, body) = post_register(
        &client,
        json!({"username": "bad name!", "email": format!("{}@x.org", unique("u")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "password contains invalid characters");

    let (status, body) = post_register(
        &client,
        json!({"username": "Admin", "email": format!("{}@x.org", unique("a")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "invalid username");

    // Honeypot is refused on presence alone, even as an empty string.
    let (status, body) = post_register(
        &client,
        json!({"username": unique("honey"), "email": format!("{}@x.org", unique("h")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9",
               "honeypot": ""}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "registration declined");

    // Successful registration with email verification off: jwt issued at once.
    let (status, body) = post_register(
        &client,
        json!({"username": username, "email": email,
               "password": "correct-horse-9", "password_verify": "correct-horse-9",
               "show_nsfw": true}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body["jwt"].as_str().map(|s| !s.is_empty()).unwrap_or(false), "{body}");
    assert_eq!(body["registration_created"], false);
    assert_eq!(body["verify_email_sent"], false);
    let (verified, hide_nsfw_zero, token_set): (bool, bool, bool) = sqlx::query_as(
        "SELECT verified, hide_nsfw = 0, verification_token IS NOT NULL FROM \"user\" WHERE user_name = $1",
    )
    .bind(&username)
    .fetch_one(&db)
    .await
    .expect("registered user row");
    assert!(verified);
    assert!(hide_nsfw_zero, "show_nsfw=true must store hide_nsfw=0");
    assert!(token_set);

    // Duplicate username (case-insensitive) and duplicate email.
    let (status, body) = post_register(
        &client,
        json!({"username": username.to_uppercase(), "email": format!("{}@x.org", unique("dup")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "username already in use elsewhere", "{body}");
    let (status, body) = post_register(
        &client,
        json!({"username": unique("dupemail"), "email": email.to_uppercase(),
               "password": "correct-horse-9", "password_verify": "correct-horse-9"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "email already in use", "{body}");

    // RequireApplication + question: answer required, then creates the application.
    set_registration_settings(&db, "RequireApplication", Some("why join?"), false, false).await;
    let (status, body) = post_register(
        &client,
        json!({"username": unique("app"), "email": format!("{}@x.org", unique("appm")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "answer field is required with registration", "{body}");

    let too_long_answer = "x".repeat(512);
    let (status, body) = post_register(
        &client,
        json!({"username": unique("app"), "email": format!("{}@x.org", unique("appm")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9",
               "answer": too_long_answer}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "answer field is too long", "{body}");

    let app_username = unique("applied");
    let (status, body) = post_register(
        &client,
        json!({"username": app_username, "email": format!("{}@x.org", unique("appm")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9",
               "answer": "I like federated forums"}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["jwt"], Value::Null, "application must not issue a JWT");
    assert_eq!(body["registration_created"], true);
    let app_row: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_registration WHERE user_name = $1 \
         AND registration_reason = 'I like federated forums' AND approved = FALSE)",
    )
    .bind(&app_username)
    .fetch_one(&db)
    .await
    .expect("application row");
    assert!(app_row);

    // Closed registration.
    set_registration_settings(&db, "Closed", None, false, false).await;
    let (status, body) = post_register(
        &client,
        json!({"username": unique("closed"), "email": format!("{}@x.org", unique("cm")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "registration is closed");

    // Email verification on: no JWT yet, token stored and verify_email_sent true.
    set_registration_settings(&db, "Open", None, false, true).await;
    let verify_username = unique("verify");
    let (status, body) = post_register(
        &client,
        json!({"username": verify_username, "email": format!("{}@x.org", unique("vm")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9"}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["jwt"], Value::Null);
    assert_eq!(body["verify_email_sent"], true);
    assert_eq!(body["registration_created"], false);
    let verified: bool = sqlx::query_scalar(
        "SELECT verified FROM \"user\" WHERE user_name = $1",
    )
    .bind(&verify_username)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(!verified);

    // Captcha on: missing fields -> required; any presented pair cannot verify
    // because this tree has no captcha generator yet.
    set_registration_settings(&db, "Open", None, true, false).await;
    let (status, body) = post_register(
        &client,
        json!({"username": unique("cap"), "email": format!("{}@x.org", unique("capm")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "captcha information required");
    let (status, body) = post_register(
        &client,
        json!({"username": unique("cap"), "email": format!("{}@x.org", unique("capm")),
               "password": "correct-horse-9", "password_verify": "correct-horse-9",
               "captcha_uuid": "u", "captcha_answer": "a"}),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body["message"], "captcha incorrect");

    // Leave the shared lane settings as the seed had them.
    set_registration_settings(&db, "open", None, false, false).await;
}

#[tokio::test]
async fn alpha_auth_errors_use_upstream_api_auth_envelope() {
    let db = pool().await;
    let client = client();
    let (user_id, token) = register(&client, &db, "v198auth").await;
    let base = format!("{}/api/alpha", base_url());
    let endpoint = format!("{base}/user/filter/list");

    // Missing token.
    let resp = client.get(&endpoint).send().await.expect("no token");
    assert_eq!(resp.status().as_u16(), 401);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["code"], 401, "{body}");
    assert_eq!(body["message"], "incorrect_login", "{body}");
    assert_eq!(body["status"], "Unauthorized", "{body}");

    // Undecodable token.
    let resp = client
        .get(&endpoint)
        .header("Authorization", "Bearer not-a-jwt")
        .send()
        .await
        .expect("bad token");
    assert_eq!(resp.status().as_u16(), 401);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["message"], "incorrect_login - problem decoding bearer token", "{body}");

    async fn state_call(
        client: &reqwest::Client,
        endpoint: &str,
        token: &str,
    ) -> (u16, Value) {
        let resp = client
            .get(endpoint)
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .expect("state call");
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    // Verified user can reach the endpoint.
    let (status, body) = state_call(&client, &endpoint, &token).await;
    assert_eq!(status, 200, "{body}");

    for (sql, message) in [
        ("UPDATE \"user\" SET verified = FALSE WHERE id = $1", "email_not_verified"),
        ("UPDATE \"user\" SET banned = TRUE WHERE id = $1", "site_ban"),
        ("UPDATE \"user\" SET deleted = TRUE WHERE id = $1", "deleted"),
        ("UPDATE \"user\" SET ap_id = 'https://remote.example/u/x' WHERE id = $1", "incorrect_login"),
    ] {
        sqlx::query(sql).bind(user_id).execute(&db).await.unwrap();
        let (status, body) = state_call(&client, &endpoint, &token).await;
        assert_eq!(status, 401, "{message}: {body}");
        assert_eq!(body["code"], 401, "{message}: {body}");
        assert_eq!(body["message"], message, "{body}");
        assert_eq!(body["status"], "Unauthorized", "{body}");
        sqlx::query(
            "UPDATE \"user\" SET verified = TRUE, banned = FALSE, deleted = FALSE, ap_id = NULL WHERE id = $1",
        )
        .bind(user_id)
        .execute(&db)
        .await
        .unwrap();
    }

    // A pending registration application blocks an otherwise valid account.
    sqlx::query(
        "INSERT INTO user_registration (user_name, email, approved) \
         SELECT user_name, COALESCE(email, 'pending@example.org'), FALSE FROM \"user\" WHERE id = $1",
    )
    .bind(user_id)
    .execute(&db)
    .await
    .unwrap();
    let (status, body) = state_call(&client, &endpoint, &token).await;
    assert_eq!(status, 401, "{body}");
    assert_eq!(body["message"], "registration_application_is_pending", "{body}");
    sqlx::query("DELETE FROM user_registration WHERE user_name = (SELECT user_name FROM \"user\" WHERE id = $1)")
        .bind(user_id)
        .execute(&db)
        .await
        .unwrap();
}

#[tokio::test]
async fn deleted_posts_and_comments_are_served_as_tombstones() {
    let db = pool().await;
    let client = client();
    let (_a, token) = register(&client, &db, "v198tomb").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let reply_id = create_reply(&client, &token, post_id).await;

    for (path, id) in [("/api/posts", post_id), ("/api/comments", reply_id)] {
        let resp = client
            .delete(format!("{}{}/{}", base_url(), path, id))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .expect("delete content");
        assert!(resp.status().is_success(), "delete {path}/{id}: {}", resp.status());
    }

    for (kind, id) in [("post", post_id), ("comment", reply_id)] {
        let resp = client
            .get(format!("{}/{}/{}", base_url(), kind, id))
            .header("Accept", "application/activity+json")
            .send()
            .await
            .expect("get tombstone");
        assert_eq!(resp.status().as_u16(), 200, "{kind} {id}");
        assert!(
            resp.headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.contains("application/activity+json"))
                .unwrap_or(false),
            "content type for {kind}: {:?}",
            resp.headers().get("content-type")
        );
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        assert_eq!(body["type"], "Tombstone", "{kind}: {body}");
        assert!(
            body["id"].as_str().map(|s| s.ends_with(&format!("/{kind}/{id}"))).unwrap_or(false),
            "{kind} tombstone id: {body}"
        );
        assert!(body["@context"].is_array(), "{body}");
    }
}

#[tokio::test]
async fn private_message_conversation_person_id_is_optional() {
    let db = pool().await;
    let client = client();
    let (sender_id, sender_token) = register(&client, &db, "v198pms").await;
    let (recipient_id, recipient_token) = register(&client, &db, "v198pmr").await;
    let (_other_id, other_token) = register(&client, &db, "v198pmo").await;

    let content = unique("pm-body");
    let resp = client
        .post(format!("{}/api/alpha/private_message", base_url()))
        .header("Authorization", format!("Bearer {sender_token}"))
        .json(&json!({"recipient_id": recipient_id, "content": content}))
        .send()
        .await
        .expect("send pm");
    assert_eq!(resp.status().as_u16(), 200, "{}", resp.text().await.unwrap_or_default());

    // No person_id/conversation_id: upstream returns an empty page, not 400.
    let resp = client
        .get(format!("{}/api/alpha/private_message/conversation", base_url()))
        .header("Authorization", format!("Bearer {sender_token}"))
        .send()
        .await
        .expect("conversation no params");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["private_messages"], json!([]), "{body}");
    assert_eq!(body["next_page"], Value::Null, "{body}");

    // person_id alone returns their shared conversation, from both sides.
    for (token, person_id) in [
        (&sender_token, recipient_id),
        (&recipient_token, sender_id),
    ] {
        let resp = client
            .get(format!(
                "{}/api/alpha/private_message/conversation?person_id={}",
                base_url(),
                person_id
            ))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
            .expect("conversation by person");
        assert_eq!(resp.status().as_u16(), 200);
        let body: Value = resp.json().await.unwrap();
        let items = body["private_messages"].as_array().cloned().unwrap_or_default();
        assert_eq!(items.len(), 1, "{body}");
        assert_eq!(items[0]["private_message"]["content"], content, "{body}");
    }

    // A person with no shared conversation yields an empty list.
    let resp = client
        .get(format!(
            "{}/api/alpha/private_message/conversation?person_id={}",
            base_url(),
            sender_id
        ))
        .header("Authorization", format!("Bearer {other_token}"))
        .send()
        .await
        .expect("conversation unrelated");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["private_messages"], json!([]), "{body}");
}
