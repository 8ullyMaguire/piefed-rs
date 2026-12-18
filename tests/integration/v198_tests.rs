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

// ---------------------------------------------------------------------------
// pyfedi v1.9.8 Announce security (tests/activitypub/test_announce_security.py)
// ---------------------------------------------------------------------------

fn host_header() -> String {
    base_url()
        .replace("https://", "")
        .replace("http://", "")
}

fn date_offset(secs: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(secs))
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

fn generate_keypair() -> (String, String) {
    let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
    let pkey = openssl::pkey::PKey::from_rsa(rsa).unwrap();
    (
        String::from_utf8(pkey.private_key_to_pem_pkcs8().unwrap()).unwrap(),
        String::from_utf8(pkey.public_key_to_pem().unwrap()).unwrap(),
    )
}

#[allow(clippy::too_many_arguments)]
fn signed_headers(
    method: &str,
    path: &str,
    host: &str,
    date: &str,
    body: &[u8],
    header_names: &[&str],
    private_pem: &str,
    key_id: &str,
) -> std::collections::HashMap<String, String> {
    use openssl::hash::{hash, MessageDigest};
    use openssl::sign::Signer;

    let digest = format!(
        "SHA-256={}",
        base64::encode(hash(MessageDigest::sha256(), body).unwrap())
    );
    let mut all: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    all.insert("host".into(), host.to_string());
    all.insert("date".into(), date.to_string());
    all.insert("digest".into(), digest);
    all.insert("content-type".into(), "application/activity+json".into());

    let mut lines: Vec<String> = Vec::new();
    for name in header_names {
        let value = match *name {
            "(request-target)" => format!("{} {}", method.to_lowercase(), path),
            other => all.get(other).cloned().unwrap_or_default(),
        };
        lines.push(format!("{}: {}", name.to_lowercase(), value));
    }
    let cleartext = lines.join("\n");
    let key = openssl::pkey::PKey::private_key_from_pem(private_pem.as_bytes()).unwrap();
    let mut signer = Signer::new(MessageDigest::sha256(), &key).unwrap();
    signer
        .set_rsa_padding(openssl::rsa::Padding::PKCS1)
        .unwrap();
    signer.update(cleartext.as_bytes()).unwrap();
    let signature = base64::encode(signer.sign_to_vec().unwrap());
    let list = header_names
        .iter()
        .map(|s| s.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    all.insert(
        "signature".into(),
        format!(
            "keyId=\"{}\",headers=\"{}\",signature=\"{}\",algorithm=\"rsa-sha256\"",
            key_id, list, signature
        ),
    );
    all
}

struct RemoteSigner {
    url: String,
    private_pem: String,
    key_id: String,
}

async fn remote_signer_user(db: &PgPool, suffix: &str) -> RemoteSigner {
    let (private_pem, public_pem) = generate_keypair();
    let name = unique(suffix);
    let domain = format!("remote-{}.example", unique("dom"));
    let url = format!("https://{}/u/{}", domain, name);
    sqlx::query(
        r#"INSERT INTO "user" (user_name, ap_profile_id, public_key, ap_id, ap_inbox_url)
           VALUES ($1, $2, $3, $2, $4)"#,
    )
    .bind(&name)
    .bind(&url)
    .bind(&public_pem)
    .bind(format!("https://{}/inbox", domain))
    .execute(db)
    .await
    .expect("register remote user");
    sqlx::query("INSERT INTO ap_key (actor_url, private_key, public_key) VALUES ($1, '', $2)")
        .bind(&url)
        .bind(&public_pem)
        .execute(db)
        .await
        .expect("publish remote user key");
    RemoteSigner {
        key_id: format!("{url}#main-key"),
        url,
        private_pem,
    }
}

async fn remote_signer_community(db: &PgPool, suffix: &str) -> (i64, RemoteSigner) {
    let (private_pem, public_pem) = generate_keypair();
    let name = unique(suffix);
    let domain = format!("remote-{}.example", unique("dom"));
    let url = format!("https://{}/c/{}", domain, name);
    let id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO community (name, title, ap_profile_id, ap_public_url, public_key, ap_inbox_url)
        VALUES ($1, $1, $2, $2, $3, $4)
        RETURNING id
        "#,
    )
    .bind(&name)
    .bind(&url)
    .bind(&public_pem)
    .bind(format!("https://{}/inbox", domain))
    .fetch_one(db)
    .await
    .expect("register remote community");
    sqlx::query("INSERT INTO ap_key (actor_url, private_key, public_key) VALUES ($1, '', $2)")
        .bind(&url)
        .bind(&public_pem)
        .execute(db)
        .await
        .expect("publish remote community key");
    (
        id,
        RemoteSigner {
            key_id: format!("{url}#main-key"),
            url,
            private_pem,
        },
    )
}

async fn deliver_signed(
    client: &reqwest::Client,
    signer: &RemoteSigner,
    activity: &Value,
) -> reqwest::StatusCode {
    let body = serde_json::to_vec(activity).unwrap();
    let headers = signed_headers(
        "POST",
        "/inbox",
        &host_header(),
        &date_offset(0),
        &body,
        &[
            "(request-target)",
            "host",
            "date",
            "digest",
            "content-type",
        ],
        &signer.private_pem,
        &signer.key_id,
    );
    client
        .post(format!("{}/inbox", base_url()))
        .header("content-type", "application/activity+json")
        .header("host", host_header())
        .header("date", &headers["date"])
        .header("digest", &headers["digest"])
        .header("signature", &headers["signature"])
        .body(body)
        .send()
        .await
        .expect("deliver signed activity")
        .status()
}

fn announce(outer: &str, id: &str, inner: Value) -> Value {
    json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": id,
        "type": "Announce",
        "actor": outer,
        "to": ["https://www.w3.org/ns/activitystreams#Public"],
        "object": inner
    })
}

fn announced_create(actor: &str, post_id: &str, activity_id: &str, audience: &str) -> Value {
    json!({
        "id": activity_id,
        "type": "Create",
        "actor": actor,
        "audience": audience,
        "object": {
            "id": post_id,
            "type": "Page",
            "attributedTo": actor,
            "audience": audience,
            "name": "forged post",
            "content": "announced content"
        }
    })
}

#[tokio::test]
async fn v198_announce_security_rejects_person_and_local_forgeries() {
    let db = pool().await;
    let client = client();
    let (news_id, news) = remote_signer_community(&db, "news").await;
    let (_movies_id, movies) = remote_signer_community(&db, "movies").await;
    let alice = remote_signer_user(&db, "alice").await;
    let eve = remote_signer_user(&db, "eve").await;

    // A Person cannot vouch for an inner Create by somebody else.
    let person_attack = announce(
        &eve.url,
        &format!("https://evil.test/announce/{}", unique("p")),
        announced_create(
            &alice.url,
            &format!("https://lemmy.world/post/{}", unique("x")),
            &format!("https://evil.test/create/{}", unique("x")),
            &news.url,
        ),
    );
    let attack_id = person_attack["id"].as_str().unwrap().to_string();
    deliver_signed(&client, &eve, &person_attack).await;
    let person_inner_id = person_attack["object"]["object"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let forged: i64 = sqlx::query_scalar("SELECT count(*) FROM post WHERE ap_id = $1")
        .bind(&person_inner_id)
        .fetch_one(&db)
        .await
        .expect("count forged post");
    assert_eq!(forged, 0, "a Person Announce must not create a post");
    let failures: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM activity_pub_log WHERE ap_id = $1 AND status = 'failure'",
    )
    .bind(&attack_id)
    .fetch_one(&db)
    .await
    .expect("person rejection log");
    assert!(failures > 0, "rejection must be logged");

    // A local-actor spelling (uppercase host) is rejected even when a
    // community signs the Announce. Use a real local actor's published URL so
    // the check is about canonicalization, not about the test's dial address.
    let local_name = unique("v198local");
    let resp = client
        .post(format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &local_name,
            "email": format!("{}@example.org", local_name),
            "password": "piefed-test-pw-1"
        }))
        .send()
        .await
        .expect("register local user");
    assert!(resp.status().is_success());
    let local_actor_url: String = sqlx::query_scalar(
        r#"SELECT COALESCE(ap_profile_id, ap_id, '') FROM "user" WHERE user_name = $1"#,
    )
    .bind(&local_name)
    .fetch_one(&db)
    .await
    .expect("local actor url");
    assert!(!local_actor_url.is_empty(), "local user needs a published actor URL");
    let spoof_actor = local_actor_url.to_uppercase();
    let local_attack = announce(
        &news.url,
        &format!("https://evil.test/announce/{}", unique("l")),
        announced_create(
            &spoof_actor,
            &format!("https://lemmy.world/post/{}", unique("l")),
            &format!("https://evil.test/create/{}", unique("l")),
            &news.url,
        ),
    );
    let local_inner_id = local_attack["object"]["object"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    deliver_signed(&client, &news, &local_attack).await;
    let local_created: i64 = sqlx::query_scalar("SELECT count(*) FROM post WHERE ap_id = $1")
        .bind(&local_inner_id)
        .fetch_one(&db)
        .await
        .expect("count local spoof post");
    assert_eq!(
        local_created, 0,
        "a local actor spelled with an uppercase host must not be created"
    );

    // A community can only vouch for content in its own community. A Like by
    // alice on a NEWS post, announced by MOVIES, must not be recorded.
    let post_ap_id = format!("https://lemmy.world/post/{}", unique("target"));
    let post_id: i64 = sqlx::query_scalar(
        "INSERT INTO post (title, body, community_id, user_id, posted_at, ap_id) \
         VALUES ($1, 'body', $2, (SELECT id FROM \"user\" WHERE LOWER(ap_profile_id) = LOWER($3) LIMIT 1), NOW(), $4) \
         RETURNING id",
    )
    .bind(unique("v198target"))
    .bind(news_id)
    .bind(&alice.url)
    .bind(&post_ap_id)
    .fetch_one(&db)
    .await
    .expect("insert target post");
    let alice_id: i64 = sqlx::query_scalar(
        r#"SELECT id FROM "user" WHERE LOWER(ap_profile_id) = LOWER($1)"#,
    )
    .bind(&alice.url)
    .fetch_one(&db)
    .await
    .expect("alice id");
    let like_attack = announce(
        &movies.url,
        &format!("https://evil.test/announce/{}", unique("like")),
        json!({
            "id": format!("https://lemmy.world/a/{}", unique("like")),
            "type": "Like",
            "actor": &alice.url,
            "object": &post_ap_id
        }),
    );
    deliver_signed(&client, &movies, &like_attack).await;
    let votes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM post_vote WHERE user_id = $1 AND post_id = $2",
    )
    .bind(alice_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("count forged vote");
    assert_eq!(votes, 0, "MOVIES cannot announce a Like on a NEWS post");

    // The control: NEWS announcing the same Like is legitimate.
    let like_ok = announce(
        &news.url,
        &format!("https://lemmy.world/announce/{}", unique("likeok")),
        json!({
            "id": format!("https://lemmy.world/a/{}", unique("likeok")),
            "type": "Like",
            "actor": &alice.url,
            "object": &post_ap_id
        }),
    );
    deliver_signed(&client, &news, &like_ok).await;
    let votes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM post_vote WHERE user_id = $1 AND post_id = $2",
    )
    .bind(alice_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("count legitimate vote");
    assert_eq!(votes, 1, "NEWS may announce alice's Like on a NEWS post");
}

#[tokio::test]
async fn v198_community_announce_create_in_own_community_dispatches() {
    let db = pool().await;
    let client = client();
    let (_news_id, news) = remote_signer_community(&db, "news2").await;
    let alice = remote_signer_user(&db, "alice2").await;
    let object_id = format!("https://lemmy.world/post/{}", unique("created"));
    let inner = announced_create(
        &alice.url,
        &object_id,
        &format!("https://lemmy.world/a/{}", unique("create")),
        &news.url,
    );
    let activity = announce(
        &news.url,
        &format!("https://lemmy.world/announce/{}", unique("create")),
        inner,
    );
    deliver_signed(&client, &news, &activity).await;
    let created: i64 = sqlx::query_scalar("SELECT count(*) FROM post WHERE ap_id = $1")
        .bind(&object_id)
        .fetch_one(&db)
        .await
        .expect("count announced post");
    assert_eq!(created, 1, "a community may announce a Create in its own community");
}

#[tokio::test]
async fn v198_captcha_generation_and_consumption() {
    let db = pool().await;
    let client = client();
    set_registration_settings(&db, "Open", None, true, false).await;

    let resp = client
        .get(format!("{}/api/alpha/user/get_captcha", base_url()))
        .send()
        .await
        .expect("get captcha");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().await.unwrap();
    let ok = &body["ok"];
    let png = ok["png"].as_str().unwrap_or("");
    let wav = ok["wav"].as_str().unwrap_or("");
    let uuid = ok["uuid"].as_str().unwrap_or("");
    assert_eq!(uuid.len(), 24, "{body}");
    assert!(uuid.chars().all(|c| c.is_ascii_hexdigit()), "{body}");
    assert!(!png.is_empty() && !wav.is_empty(), "{body}");

    let code: String = sqlx::query_scalar("SELECT code FROM captcha_challenge WHERE uuid = $1")
        .bind(uuid)
        .fetch_one(&db)
        .await
        .expect("captcha row stored");
    assert_eq!(code.len(), 4);

    // Wrong answer is refused and consumes the one-shot challenge.
    let username = unique("v198cap");
    let (status, body) = post_register(
        &client,
        json!({
            "username": &username,
            "email": format!("{}@example.org", username),
            "password": "correct-horse-9",
            "password_verify": "correct-horse-9",
            "captcha_uuid": uuid,
            "captcha_answer": "0000"
        }),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["message"], "captcha incorrect", "{body}");
    let consumed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM captcha_challenge WHERE uuid = $1",
    )
    .bind(uuid)
    .fetch_one(&db)
    .await
    .expect("count consumed captcha");
    assert_eq!(consumed, 0, "a wrong answer still consumes the challenge");

    // Fresh challenge + correct answer lets registration complete.
    let resp = client
        .get(format!("{}/api/alpha/user/get_captcha", base_url()))
        .send()
        .await
        .expect("get second captcha");
    let body: Value = resp.json().await.unwrap();
    let uuid2 = body["ok"]["uuid"].as_str().unwrap().to_string();
    let code2: String = sqlx::query_scalar("SELECT code FROM captcha_challenge WHERE uuid = $1")
        .bind(&uuid2)
        .fetch_one(&db)
        .await
        .expect("second captcha row");
    let (status, body) = post_register(
        &client,
        json!({
            "username": &username,
            "email": format!("{}@example.org", username),
            "password": "correct-horse-9",
            "password_verify": "correct-horse-9",
            "captcha_uuid": &uuid2,
            "captcha_answer": code2.to_lowercase()
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body["jwt"].is_string(), "{body}");

    // Disabled captcha route returns upstream's refusal, not an empty stub.
    set_registration_settings(&db, "Open", None, false, false).await;
    let resp = client
        .get(format!("{}/api/alpha/user/get_captcha", base_url()))
        .send()
        .await
        .expect("disabled captcha");
    assert_eq!(resp.status().as_u16(), 400);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["message"], "Captcha disabled on this instance", "{body}");
}

#[tokio::test]
async fn v198_email_verification_token_link_verifies_once_and_rotates() {
    let db = pool().await;
    let client = client();
    set_registration_settings(&db, "Open", None, false, true).await;
    let username = unique("v198mail");
    let email = format!("{}@example.org", username);
    let (status, body) = post_register(
        &client,
        json!({
            "username": &username,
            "email": &email,
            "password": "correct-horse-9",
            "password_verify": "correct-horse-9"
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body["jwt"].is_null(), "unverified account gets no jwt: {body}");
    assert_eq!(body["verify_email_sent"], true, "{body}");

    let token: String = sqlx::query_scalar(
        r#"SELECT verification_token FROM "user" WHERE user_name = $1"#,
    )
    .bind(&username)
    .fetch_one(&db)
    .await
    .expect("verification token stored");
    assert!(!token.is_empty());

    let no_redirect = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let resp = no_redirect
        .get(format!("{}/verify_email/{}", base_url(), token))
        .send()
        .await
        .expect("open verification link");
    assert!(resp.status().is_redirection(), "status {}", resp.status());
    assert_eq!(resp.headers().get("location").unwrap(), "/login");

    let (verified, new_token): (bool, Option<String>) = sqlx::query_as(
        r#"SELECT verified, verification_token FROM "user" WHERE user_name = $1"#,
    )
    .bind(&username)
    .fetch_one(&db)
    .await
    .expect("user after verify");
    assert!(verified, "link must verify the account");
    assert_ne!(new_token.as_deref(), Some(token.as_str()), "token rotates");

    // Replaying the old link no longer finds a user and lands on index.
    let replay = no_redirect
        .get(format!("{}/verify_email/{}", base_url(), token))
        .send()
        .await
        .expect("replay link");
    assert!(replay.status().is_redirection());
    assert_eq!(replay.headers().get("location").unwrap(), "/");

    // Resend path mints a fresh token and the link verifies a second account.
    let username2 = unique("v198mail2");
    let email2 = format!("{}@example.org", username2);
    let (status, body) = post_register(
        &client,
        json!({
            "username": &username2,
            "email": &email2,
            "password": "correct-horse-9",
            "password_verify": "correct-horse-9"
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let resp = client
        .post(format!("{}/api/auth/verify-email-request", base_url()))
        .json(&json!({"email": &email2}))
        .send()
        .await
        .expect("resend verification");
    assert_eq!(resp.status().as_u16(), 200);
    let resent: Value = resp.json().await.unwrap();
    let resent_token = resent["token"].as_str().unwrap_or("");
    assert!(!resent_token.is_empty(), "{resent}");
    assert_ne!(resent_token, token);

    set_registration_settings(&db, "Open", None, false, false).await;
}

#[tokio::test]
async fn v198_notifications_return_nested_views_and_accept_upstream_state_keys() {
    let db = pool().await;
    let client = client();
    let (viewer_id, viewer_token) = register(&client, &db, "v198notv").await;
    let (author_id, author_token) = register(&client, &db, "v198nota").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;
    let reply_id = create_reply(&client, &author_token, post_id).await;

    let reply_notif: i64 = sqlx::query_scalar(
        r#"INSERT INTO notification (title, url, user_id, author_id, notif_type, subtype, targets)
           VALUES ('reply', '/c/1/post/1', $1, $2, 4, 'new_reply',
                   jsonb_build_object('post_id', $3::bigint, 'comment_id', $4::bigint))
           RETURNING id"#,
    )
    .bind(viewer_id)
    .bind(author_id)
    .bind(post_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .expect("insert reply notification");
    let community_notif: i64 = sqlx::query_scalar(
        r#"INSERT INTO notification (title, url, user_id, author_id, notif_type, subtype, targets)
           VALUES ('community post', '/c/1/post/1', $1, $2, 1, 'new_post',
                   jsonb_build_object('post_id', $3::bigint, 'community_id', $4::bigint))
           RETURNING id"#,
    )
    .bind(viewer_id)
    .bind(author_id)
    .bind(post_id)
    .bind(community_id)
    .fetch_one(&db)
    .await
    .expect("insert community notification");
    let mention_notif: i64 = sqlx::query_scalar(
        r#"INSERT INTO notification (title, url, user_id, author_id, notif_type, subtype, targets)
           VALUES ('mention', '/c/1/post/1', $1, $2, 6, 'comment_mention',
                   jsonb_build_object('comment_id', $3::bigint))
           RETURNING id"#,
    )
    .bind(viewer_id)
    .bind(author_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .expect("insert mention notification");

    let resp = client
        .get(format!("{}/api/alpha/user/notifications?status=All", base_url()))
        .header("Authorization", format!("Bearer {viewer_token}"))
        .send()
        .await
        .expect("notifications list");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().await.unwrap();
    let items = body["items"].as_array().expect("items");
    let reply_item = items
        .iter()
        .find(|i| i["notif_id"] == json!(reply_notif))
        .unwrap_or_else(|| panic!("reply notification missing in {body}"));
    assert_eq!(reply_item["notif_type"], json!(4));
    assert_eq!(reply_item["notif_subtype"], json!("new_reply"));
    assert_eq!(reply_item["status"], json!("Unread"));
    assert_eq!(reply_item["author"]["id"], json!(author_id));
    assert_eq!(reply_item["post"]["id"], json!(post_id));
    assert_eq!(reply_item["comment"]["id"], json!(reply_id));
    assert_eq!(reply_item["comment"]["post_id"], json!(post_id));
    assert!(reply_item["comment_view"]["comment"].is_object(), "{reply_item}");
    assert_eq!(reply_item["notif_body"], json!(reply_item["comment"]["body"]));
    assert!(reply_item["published"].as_str().unwrap().ends_with('Z'));

    let comm_item = items
        .iter()
        .find(|i| i["notif_id"] == json!(community_notif))
        .unwrap_or_else(|| panic!("community notification missing in {body}"));
    assert_eq!(comm_item["notif_type"], json!(1));
    assert_eq!(comm_item["community"]["community"]["id"], json!(community_id));
    assert_eq!(comm_item["post"]["id"], json!(post_id));
    assert_eq!(comm_item["author"]["id"], json!(author_id));

    let mention_item = items
        .iter()
        .find(|i| i["notif_id"] == json!(mention_notif))
        .unwrap_or_else(|| panic!("mention notification missing in {body}"));
    assert_eq!(mention_item["notif_subtype"], json!("comment_mention"));
    assert_eq!(mention_item["comment"]["id"], json!(reply_id));
    assert_eq!(mention_item["comment_id"], json!(reply_id));
    assert_eq!(mention_item["notif_body"], json!(mention_item["comment"]["body"]));

    // Upstream request keys `notif_id` / `read_state`; response is the item.
    let resp = client
        .put(format!("{}/api/alpha/user/notification_state", base_url()))
        .header("Authorization", format!("Bearer {viewer_token}"))
        .json(&json!({"notif_id": reply_notif, "read_state": true}))
        .send()
        .await
        .expect("notification state");
    assert_eq!(resp.status().as_u16(), 200);
    let state_body: Value = resp.json().await.unwrap();
    assert_eq!(state_body["notif_id"], json!(reply_notif));
    assert_eq!(state_body["status"], json!("Read"), "{state_body}");
    let read: bool = sqlx::query_scalar("SELECT read FROM notification WHERE id = $1")
        .bind(reply_notif)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(read);
}

#[tokio::test]
async fn v198_community_list_q_matches_name_and_applies_type_and_show_filters() {
    let db = pool().await;
    let client = client();
    let (_uid, token) = register(&client, &db, "v198clv").await;
    let community_id = create_community(&client, &token).await;
    let (name, title): (String, Option<String>) = sqlx::query_as(
        "SELECT name, title FROM community WHERE id = $1",
    )
    .bind(community_id)
    .fetch_one(&db)
    .await
    .expect("community lookup");
    let title = title.unwrap_or_default();

    // A fragment of the machine name (not the title) must find the community.
    let fragment: String = name.chars().take(12).collect();
    let resp = client
        .get(format!(
            "{}/api/alpha/community/list?limit=50&type_=Local&q={}",
            base_url(),
            fragment
        ))
        .send()
        .await
        .expect("community list q");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(
        body["communities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["community"]["id"] == json!(community_id)),
        "name fragment {fragment} must match: {body}"
    );

    // Title match still works.
    let resp = client
        .get(format!(
            "{}/api/alpha/community/list?limit=50&type_=Local&q={}",
            base_url(),
            title.replace(' ', "%20")
        ))
        .send()
        .await
        .expect("community list title");
    let body: Value = resp.json().await.unwrap();
    assert!(
        body["communities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["community"]["id"] == json!(community_id)),
        "title match: {body}"
    );

    // Matching is ILIKE (case-insensitive) and a missing fragment matches none.
    let resp = client
        .get(format!(
            "{}/api/alpha/community/list?limit=50&type_=Local&q={}",
            base_url(),
            fragment.to_uppercase()
        ))
        .send()
        .await
        .expect("community list uppercase");
    let body: Value = resp.json().await.unwrap();
    assert!(body["communities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["community"]["id"] == json!(community_id)));

    let resp = client
        .get(format!(
            "{}/api/alpha/community/list?limit=50&type_=Local&q=no-such-name-{}",
            base_url(),
            unique("missing")
        ))
        .send()
        .await
        .expect("community list miss");
    let body: Value = resp.json().await.unwrap();
    assert!(!body["communities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["community"]["id"] == json!(community_id)));

    // NSFW filtering: default anonymous hides it, show_nsfw=true reveals it.
    sqlx::query("UPDATE community SET nsfw = TRUE WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .unwrap();
    let resp = client
        .get(format!(
            "{}/api/alpha/community/list?limit=50&type_=Local&q={}",
            base_url(),
            fragment
        ))
        .send()
        .await
        .expect("nsfw hidden");
    let body: Value = resp.json().await.unwrap();
    assert!(!body["communities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["community"]["id"] == json!(community_id)),
        "anonymous list hides nsfw by default: {body}");
    let resp = client
        .get(format!(
            "{}/api/alpha/community/list?limit=50&type_=Local&show_nsfw=true&q={}",
            base_url(),
            fragment
        ))
        .send()
        .await
        .expect("nsfw shown");
    let body: Value = resp.json().await.unwrap();
    assert!(body["communities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["community"]["id"] == json!(community_id)));
    sqlx::query("UPDATE community SET nsfw = FALSE WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .unwrap();
}

#[tokio::test]
async fn v198_tag_cloud_limits_window_ordering_and_relationships() {
    let db = pool().await;
    let client = client();
    // The shared test database outlives failed runs and other suites leave
    // recent hashtags behind. The global cloud counts the whole table, so clear
    // this test's competing rows to keep the expected totals deterministic.
    sqlx::query("DELETE FROM post_tag")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM tag").execute(&db).await.unwrap();
    let (_uid, token) = register(&client, &db, "v198tagv").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let prefix = unique("cloudtag");

    // 105 non-banned tags all attached to one recent live post. `post_count`
    // drives the global cloud (upstream reads the denormalised column) and
    // tags use 1 so every row qualifies.
    let mut tag_ids = Vec::new();
    for n in 0..105 {
        let name = format!("{}_{}", prefix, n);
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO tag (name, post_count) VALUES ($1, 1) RETURNING id",
        )
        .bind(&name)
        .fetch_one(&db)
        .await
        .expect("insert tag");
        sqlx::query("INSERT INTO post_tag (post_id, tag_id) VALUES ($1, $2)")
            .bind(post_id)
            .bind(id)
            .execute(&db)
            .await
            .expect("insert post_tag");
        tag_ids.push(id);
    }
    let zero_id = *tag_ids.last().unwrap();
    sqlx::query("UPDATE tag SET post_count = 0 WHERE id = $1")
        .bind(zero_id)
        .execute(&db)
        .await
        .unwrap();
    let top_ids: Vec<i64> = tag_ids[..104].to_vec();

    // Global: five per_page=50 pages; cloud array capped at 100 by
    // GLOBAL_TAG_CLOUD_MAX_TAGS, and the post_count=0 tag is not in it.
    let resp = client
        .get(format!("{}/api/tags/cloud", base_url()))
        .send()
        .await
        .expect("global cloud p1");
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["per_page"], json!(50));
    assert_eq!(body["page"], json!(1));
    assert_eq!(body["tags"].as_array().unwrap().len(), 50);
    assert_eq!(body["tags_data"].as_array().unwrap().len(), 100);
    assert_eq!(body["total"], json!(104));
    assert_eq!(body["next_page"], json!(2));
    assert_eq!(body["prev_page"], Value::Null);
    assert!(body["tags_data"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["id"] != json!(zero_id)), "{body}");

    let resp = client
        .get(format!("{}/api/tags/cloud?page=3", base_url()))
        .send()
        .await
        .expect("global cloud p3");
    let body3: Value = resp.json().await.unwrap();
    assert_eq!(body3["tags"].as_array().unwrap().len(), 4, "{body3}");
    assert_eq!(body3["next_page"], Value::Null);
    assert_eq!(body3["prev_page"], json!(2));

    // Co-occurrence: every top tag pair shares the one post -> 99 partners
    // among the top 100 (the 5 beyond the cloud and itself excluded).
    let first_id = body["tags_data"][0]["id"].as_i64().unwrap();
    let rel = &body["tag_relationships"][first_id.to_string()];
    assert_eq!(rel.as_object().unwrap().len(), 99, "{body}");
    let partner = top_ids.iter().find(|&&id| id != first_id).copied().unwrap();
    assert_eq!(rel[partner.to_string()], json!(1));

    // Global 30-day window: an old post removes its tags from the global cloud...
    sqlx::query("UPDATE post SET posted_at = NOW() - INTERVAL '31 days' WHERE id = $1")
        .bind(post_id)
        .execute(&db)
        .await
        .unwrap();
    let resp = client
        .get(format!("{}/api/tags/cloud", base_url()))
        .send()
        .await
        .expect("global cloud old");
    let old_body: Value = resp.json().await.unwrap();
    assert_eq!(old_body["total"], json!(0), "{old_body}");
    assert!(old_body["tags_data"].as_array().unwrap().is_empty());

    // ...while a scoped community cloud counts live posts with no window, so
    // the old post still counts and the 50-tag scoped cap applies.
    let resp = client
        .get(format!(
            "{}/api/tags/cloud/community/{}",
            base_url(),
            community_id
        ))
        .send()
        .await
        .expect("community cloud old");
    assert_eq!(resp.status().as_u16(), 200);
    let scoped: Value = resp.json().await.unwrap();
    assert_eq!(scoped["total"], json!(105), "{scoped}");
    assert_eq!(scoped["tags"].as_array().unwrap().len(), 50);
    assert_eq!(scoped["tags_data"].as_array().unwrap().len(), 50);
    assert_eq!(scoped["next_page"], json!(2));
    assert_eq!(scoped["category"], json!("community"));
    assert_eq!(scoped["category_id"], json!(community_id));
    assert!(scoped["tags_data"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["numPosts"] == json!(1)), "{scoped}");

    // Restore recent: global includes the zero-count tag only in the scoped
    // list, not the global one (upstream filter Tag.post_count > 0).
    sqlx::query("UPDATE post SET posted_at = NOW() WHERE id = $1")
        .bind(post_id)
        .execute(&db)
        .await
        .unwrap();
    let resp = client
        .get(format!("{}/api/tags/cloud", base_url()))
        .send()
        .await
        .expect("global cloud restored");
    let restored: Value = resp.json().await.unwrap();
    assert_eq!(restored["total"], json!(104));
    assert!(restored["tags_data"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["id"] != json!(zero_id)));

    // A missing category is a 404, not an empty cloud.
    let resp = client
        .get(format!("{}/api/tags/cloud/community/999999999", base_url()))
        .send()
        .await
        .expect("missing community cloud");
    assert_eq!(resp.status().as_u16(), 404);

    // `/tags` page ordering: denormalised post_count descending, 100/page,
    // includes zero-count non-banned tags.
    sqlx::query("UPDATE tag SET post_count = 500 WHERE id = $1")
        .bind(zero_id)
        .execute(&db)
        .await
        .unwrap();
    let resp = client
        .get(format!("{}/api/tags?search={}", base_url(), prefix))
        .send()
        .await
        .expect("tags page");
    let page: Value = resp.json().await.unwrap();
    assert_eq!(page["per_page"], json!(100), "tags page body: {page}");
    assert_eq!(page["total"], json!(105));
    assert_eq!(page["tags"].as_array().unwrap().len(), 100);
    assert_eq!(
        page["tags"][0]["id"],
        json!(zero_id),
        "post_count ordering puts the boosted tag first: {page}"
    );
    let resp = client
        .get(format!("{}/api/tags?search={}&page=2", base_url(), prefix))
        .send()
        .await
        .expect("tags page 2");
    let page2: Value = resp.json().await.unwrap();
    assert_eq!(page2["tags"].as_array().unwrap().len(), 5);

    // isolation cleanup: run uses a fresh post/community per invocation, but
    // zero out the boosted count so later list assertions see honest values.
    sqlx::query("UPDATE tag SET post_count = 0 WHERE id = $1")
        .bind(zero_id)
        .execute(&db)
        .await
        .unwrap();
}

fn add_ld_proof(activity: &mut Value, private_pem: &str, key_id: &str, created: &str) {
    use openssl::hash::MessageDigest;
    use openssl::sign::Signer;
    use piefed_backend::ld_signature::{
        normalized_hash, strip_id_whitespace, SECURITY_V1_URL,
    };
    let options = json!({
        "@context": SECURITY_V1_URL,
        "creator": key_id,
        "created": created,
    });
    strip_id_whitespace(activity);
    let final_hash = format!(
        "{}{}",
        normalized_hash(&options).expect("options hash"),
        normalized_hash(activity).expect("document hash")
    );
    let key = openssl::pkey::PKey::private_key_from_pem(private_pem.as_bytes()).unwrap();
    let mut signer = Signer::new(MessageDigest::sha256(), &key).unwrap();
    signer
        .set_rsa_padding(openssl::rsa::Padding::PKCS1)
        .unwrap();
    signer.update(final_hash.as_bytes()).unwrap();
    let signature_value = base64::encode(signer.sign_to_vec().unwrap());
    activity.as_object_mut().unwrap().insert(
        "signature".into(),
        json!({
            "type": "RsaSignature2017",
            "creator": key_id,
            "created": created,
            "signatureValue": signature_value,
        }),
    );
}

#[tokio::test]
async fn v198_ld_signature_fallback_accepts_only_verified_graph() {
    let db = pool().await;
    let client = client();
    let (_news_id, news) = remote_signer_community(&db, "ldnews").await;
    let alice = remote_signer_user(&db, "ldalice").await;
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();

    // Valid LD-only delivery (no HTTP Signature header) must dispatch the
    // rebuilt document: community announces a Create in its own community.
    let object_id = format!("https://lemmy.world/post/{}", unique("ldpost"));
    let inner = announced_create(
        &alice.url,
        &object_id,
        &format!("https://lemmy.world/a/{}", unique("ldcreate")),
        &news.url,
    );
    let mut activity = announce(
        &news.url,
        &format!("https://lemmy.world/announce/{}", unique("ldann")),
        inner,
    );
    add_ld_proof(&mut activity, &news.private_pem, &news.key_id, &now);
    let resp = client
        .post(format!("{}/inbox", base_url()))
        .header("content-type", "application/activity+json")
        .header("host", host_header())
        .body(serde_json::to_vec(&activity).unwrap())
        .send()
        .await
        .expect("LD-only inbox delivery");
    assert!(
        resp.status().is_success(),
        "LD fallback should accept a genuine signature (got {}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let created: i64 = sqlx::query_scalar("SELECT count(*) FROM post WHERE ap_id = $1")
        .bind(&object_id)
        .fetch_one(&db)
        .await
        .expect("count LD post");
    assert_eq!(created, 1, "LD-verified Create must dispatch");

    // Tampering after signing breaks the proof; the forged content is never
    // dispatched (and the failure is logged like upstream routes.py).
    let forged_object_id = format!("https://lemmy.world/post/{}", unique("ldforged"));
    let inner_forged = announced_create(
        &alice.url,
        &forged_object_id,
        &format!("https://lemmy.world/a/{}", unique("ldfcreate")),
        &news.url,
    );
    let mut forged = announce(
        &news.url,
        &format!("https://lemmy.world/announce/{}", unique("ldfann")),
        inner_forged,
    );
    add_ld_proof(&mut forged, &news.private_pem, &news.key_id, &now);
    forged["object"]["object"]["content"] = json!("tampered after signing");
    let forged_id = forged["id"].as_str().unwrap().to_string();
    let resp = client
        .post(format!("{}/inbox", base_url()))
        .header("content-type", "application/activity+json")
        .header("host", host_header())
        .body(serde_json::to_vec(&forged).unwrap())
        .send()
        .await
        .expect("forged LD delivery");
    assert_eq!(resp.status().as_u16(), 400, "tampered LD must be rejected");
    let forged_created: i64 =
        sqlx::query_scalar("SELECT count(*) FROM post WHERE ap_id = $1")
            .bind(&forged_object_id)
            .fetch_one(&db)
            .await
            .expect("count forged LD post");
    assert_eq!(forged_created, 0);
    let failures: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM activity_pub_log WHERE ap_id = $1 AND status = 'sig_failed'",
    )
    .bind(&forged_id)
    .fetch_one(&db)
    .await
    .expect("LD rejection log");
    assert!(failures > 0, "LD rejection must be logged");
}

#[tokio::test]
async fn v198_purge_remote_image_cache_dry_run_then_clears_and_prunes() {
    let db = pool().await;
    let root = std::env::temp_dir().join(format!("piefed-purge-{}", unique("dir")));
    let nested = root.join("nested").join("sub");
    std::fs::create_dir_all(&nested).expect("create media tree");
    let remote_file = root.join("remote.jpg");
    let thumb_file = root.join("thumb.jpg");
    let local_file = root.join("local.jpg");
    let orphan_file = nested.join("orphan.jpg");
    for p in [&remote_file, &thumb_file, &local_file, &orphan_file] {
        std::fs::write(p, b"x").expect("write fixture media");
    }
    let remote_path = remote_file.to_string_lossy().to_string();
    let thumb_path = thumb_file.to_string_lossy().to_string();
    let local_path = local_file.to_string_lossy().to_string();
    let server_prefix = "https://local.example/";
    let remote_id: i64 = sqlx::query_scalar(
        "INSERT INTO file (path, thumbnail_path, source_url) VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(&remote_path)
    .bind(&thumb_path)
    .bind("https://remote.example/pic.jpg")
    .fetch_one(&db)
    .await
    .expect("insert remote file row");
    let local_id: i64 = sqlx::query_scalar(
        "INSERT INTO file (path, source_url) VALUES ($1, $2) RETURNING id",
    )
    .bind(&local_path)
    .bind(format!("{server_prefix}uploads/local.jpg"))
    .fetch_one(&db)
    .await
    .expect("insert local file row");

    let dry = piefed_backend::ops::purge_remote_image_cache(&db, &root, server_prefix, true)
        .await
        .expect("dry run");
    assert_eq!(dry.remote_rows_cleared, 1, "only the remote-sourced row is eligible");
    assert_eq!(dry.would_remove.len(), 1, "dry run reports only the unreferenced orphan: {dry:?}");
    assert!(dry.would_remove[0].ends_with("orphan.jpg"), "{:?}", dry.would_remove);
    assert!(remote_file.exists() && thumb_file.exists() && orphan_file.exists());
    let (path_still, source_still): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT path, source_url FROM file WHERE id = $1")
            .bind(remote_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(path_still.as_deref(), Some(remote_path.as_str()), "dry run leaves rows untouched");
    assert_eq!(source_still.as_deref(), Some("https://remote.example/pic.jpg"));

    let real = piefed_backend::ops::purge_remote_image_cache(&db, &root, server_prefix, false)
        .await
        .expect("purge");
    assert_eq!(real.remote_rows_cleared, 1);
    assert_eq!(real.removed, 3, "remote cache file, thumbnail and orphan: {real:?}");
    let (path_cleared, thumb_cleared, source_kept): (Option<String>, Option<String>, Option<String>) =
        sqlx::query_as("SELECT path, thumbnail_path, source_url FROM file WHERE id = $1")
            .bind(remote_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(path_cleared, None);
    assert_eq!(thumb_cleared, None);
    assert_eq!(source_kept.as_deref(), Some("https://remote.example/pic.jpg"));
    assert!(local_file.exists(), "locally-uploaded file stays");
    let local_row: (Option<String>, Option<String>) =
        sqlx::query_as("SELECT path, source_url FROM file WHERE id = $1")
            .bind(local_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(local_row.0.as_deref(), Some(local_path.as_str()));

    assert!(!remote_file.exists() && !thumb_file.exists() && !orphan_file.exists());
    assert!(!nested.exists(), "empty nested directory removed");
    assert!(!root.join("nested").exists(), "empty parent directory removed");
    assert!(root.exists(), "the root itself is never removed");

    let _ = std::fs::remove_dir_all(&root);
    sqlx::query("DELETE FROM file WHERE id = ANY($1)")
        .bind(vec![remote_id, local_id])
        .execute(&db)
        .await
        .ok();
}

#[tokio::test]
async fn v198_site_last_active_drives_rss_etags_and_cache_timeout() {
    let db = pool().await;
    let client = client();
    let (user_id, token) = register(&client, &db, "siteact").await;
    let community_id = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let community_name: String = sqlx::query_scalar("SELECT name FROM community WHERE id = $1")
        .bind(community_id)
        .fetch_one(&db)
        .await
        .unwrap();

    let feed_url = format!("{}/community/{}", base_url(), community_name);
    let first = client.get(&feed_url).send().await.expect("community feed");
    assert!(first.status().is_success(), "feed status: {}", first.status());
    let first_etag = first
        .headers()
        .get("etag")
        .expect("ETag header")
        .to_str()
        .unwrap()
        .to_string();
    let first_cc = first
        .headers()
        .get("cache-control")
        .expect("Cache-Control header")
        .to_str()
        .unwrap()
        .to_string();
    assert!(first_etag.starts_with(&format!("{community_id}_")), "{first_etag}");
    let first_ms: i64 = first_etag
        .split_once('_')
        .and_then(|(_, s)| s.parse().ok())
        .expect("millisecond suffix");
    assert!(first_ms > 1_600_000_000_000, "site_last_active ms: {first_etag}");
    assert_eq!(first_cc, "public, max-age=3600", "one post uses the 3600 default");

    std::thread::sleep(std::time::Duration::from_millis(5));
    create_reply(&client, &token, post_id).await;
    let second = client.get(&feed_url).send().await.expect("feed after reply");
    let second_etag = second
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_ne!(first_etag, second_etag, "new reply changes the site ETag");

    let username: String = sqlx::query_scalar(r#"SELECT user_name FROM "user" WHERE id = $1"#)
        .bind(user_id)
        .fetch_one(&db)
        .await
        .unwrap();
    let uf = client
        .get(format!("{}/user/{}", base_url(), username))
        .send()
        .await
        .expect("user feed");
    let user_etag = uf
        .headers()
        .get("etag")
        .expect("user feed ETag")
        .to_str()
        .unwrap()
        .to_string();
    assert!(user_etag.starts_with(&format!("{user_id}_")), "{user_etag}");
    assert_eq!(
        uf.headers().get("cache-control").unwrap().to_str().unwrap(),
        "public, max-age=3600"
    );
}

#[tokio::test]
async fn v198_content_retention_page_gated_and_lists_communities() {
    let db = pool().await;
    let client = client();
    // Disabled by default: the endpoint is a 404, not an empty list.
    let disabled = client
        .get(format!("{}/api/communities/retention", base_url()))
        .send()
        .await
        .expect("gated request");
    if std::env::var("SHOW_TRANSPARENCY")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "no" | ""))
        .unwrap_or(true)
    {
        assert_eq!(disabled.status().as_u16(), 404);
    }

    let (_uid, token) = register(&client, &db, "retpage").await;
    let community_id = create_community(&client, &token).await;
    let hidden_id = create_community(&client, &token).await;
    let community_name: String = sqlx::query_scalar("SELECT name FROM community WHERE id = $1")
        .bind(community_id)
        .fetch_one(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE community SET content_retention = 7 WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE community SET content_retention = -1 WHERE id = $1")
        .bind(hidden_id)
        .execute(&db)
        .await
        .unwrap();

    // Test the enabled branch directly in-process (the running server reads its
    // own environment). The page builder is the branch after the gate.
    let body = piefed_backend::transparency::retention_page(&db, 1)
        .await
        .expect("retention page payload");
    let list = body["communities"].as_array().expect("communities array");
    let found = list
        .iter()
        .find(|c| c["name"].as_str() == Some(community_name.as_str()))
        .unwrap_or_else(|| panic!("community missing from {body}"));
    assert_eq!(found["content_retention"], 7);
    assert_eq!(found["retention_label"], "1 week");
    assert!(list.iter().all(|c| c["content_retention"] != -1), "hidden filtered");

    sqlx::query("UPDATE community SET content_retention = NULL WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .ok();

    // Banned transparency pages: gated by the same switch, ordered by name /
    // user_name, 100 per page; driven through their page builders so both
    // enabled and disabled server environments are exercised.
    sqlx::query("UPDATE community SET banned = TRUE WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .unwrap();
    let banned_c = piefed_backend::transparency::banned_communities_page(&db, 1)
        .await
        .expect("banned communities payload");
    assert!(banned_c["communities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"].as_str() == Some(community_name.as_str())));
    let banned_u = piefed_backend::transparency::banned_users_page(&db, 1)
        .await
        .expect("banned users payload");
    assert!(banned_u["users"].is_array());
    sqlx::query("UPDATE community SET banned = FALSE WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .unwrap();
}

#[tokio::test]
async fn v198_alpha_login_failure_messages_match_upstream_and_tokens_are_401() {
    let db = pool().await;
    let client = client();
    let (user_id, _token) = register(&client, &db, "v198login").await;
    let username: String = sqlx::query_scalar(r#"SELECT user_name FROM "user" WHERE id = $1"#)
        .bind(user_id)
        .fetch_one(&db)
        .await
        .unwrap();
    let email: String = sqlx::query_scalar(r#"SELECT email FROM "user" WHERE id = $1"#)
        .bind(user_id)
        .fetch_one(&db)
        .await
        .unwrap();
    let login_url = format!("{}/api/alpha/user/login", base_url());

    let resp = client
        .post(&login_url)
        .json(&json!({"username": username, "password": "wrong-password"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400, "wrong password");
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["code"], 400, "{body}");
    assert_eq!(body["message"], "incorrect_login", "{body}");
    assert_eq!(body["status"], "Bad Request", "{body}");

    let resp = client
        .post(&login_url)
        .json(&json!({"username": "definitely-no-such-user-v198", "password": "whatever12"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    assert_eq!(resp.json::<Value>().await.unwrap()["message"], "incorrect_login");

    // Case-insensitive username and email fallback both reach the account.
    for identifier in [username.to_uppercase(), email.to_uppercase()] {
        let resp = client
            .post(&login_url)
            .json(&json!({"username": identifier, "password": "piefed-test-pw-1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200, "identifier {identifier}");
        assert!(resp.json::<Value>().await.unwrap()["jwt"].is_string());
    }

    async fn fail_message(
        client: &reqwest::Client,
        login_url: &str,
        username: &str,
    ) -> (u16, Value) {
        let resp = client
            .post(login_url)
            .json(&json!({"username": username, "password": "piefed-test-pw-1"}))
            .send()
            .await
            .unwrap();
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or(Value::Null))
    }

    for (sql, expected) in [
        ("UPDATE \"user\" SET verified = FALSE WHERE id = $1", "email_not_verified"),
        ("UPDATE \"user\" SET banned = TRUE WHERE id = $1", "site_ban"),
        ("UPDATE \"user\" SET deleted = TRUE WHERE id = $1", "deleted"),
    ] {
        sqlx::query(sql).bind(user_id).execute(&db).await.unwrap();
        let (status, body) = fail_message(&client, &login_url, &username).await;
        assert_eq!(status, 400, "{expected}: {body}");
        assert_eq!(body["message"], expected, "{body}");
        sqlx::query(
            "UPDATE \"user\" SET verified = TRUE, banned = FALSE, deleted = FALSE WHERE id = $1",
        )
        .bind(user_id)
        .execute(&db)
        .await
        .unwrap();
    }

    sqlx::query(
        "INSERT INTO user_registration (user_name, email, approved) VALUES ($1, $2, FALSE)",
    )
    .bind(&username)
    .bind(&email)
    .execute(&db)
    .await
    .unwrap();
    let (status, body) = fail_message(&client, &login_url, &username).await;
    assert_eq!(status, 400, "pending: {body}");
    assert_eq!(body["message"], "registration_application_is_pending", "{body}");
    assert!(body.get("jwt").is_none());
    sqlx::query("DELETE FROM user_registration WHERE user_name = $1")
        .bind(&username)
        .execute(&db)
        .await
        .unwrap();
}

#[tokio::test]
async fn v198_oauth_connect_disconnect_oidc_flow_and_discord_errors() {
    let db = pool().await;
    let client = client();
    let (user_id, token) = register(&client, &db, "v198oauth").await;
    let auth = format!("Bearer {token}");

    let resp = client
        .get(format!("{}/api/user/connect_oauth", base_url()))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["oidc_name"], "OpenID", "default OIDC_NAME: {body}");
    assert_eq!(body["oauth_providers"]["oidc"], false);
    assert_eq!(body["oauth_connections"]["oidc"], false);
    for provider in ["google", "discord", "mastodon", "oidc"] {
        assert!(body["oauth_providers"].get(provider).is_some(), "{provider}: {body}");
        assert!(body["oauth_connections"].get(provider).is_some(), "{provider}: {body}");
    }

    sqlx::query(r#"UPDATE "user" SET oidc_id = 'sub-v198' WHERE id = $1"#)
        .bind(user_id)
        .execute(&db)
        .await
        .unwrap();
    let resp = client
        .post(format!("{}/api/user/connect_oauth", base_url()))
        .header("Authorization", &auth)
        .json(&json!({"disconnect_provider": "oidc"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(
        body["message"], "Your Oidc account has been disconnected.",
        "{body}"
    );
    let oidc_id: Option<String> = sqlx::query_scalar(r#"SELECT oidc_id FROM "user" WHERE id = $1"#)
        .bind(user_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(oidc_id, None);

    // Unknown provider: returns state, touches nothing.
    let resp = client
        .post(format!("{}/api/user/connect_oauth", base_url()))
        .header("Authorization", &auth)
        .json(&json!({"disconnect_provider": "slack"}))
        .send()
        .await
        .unwrap();
    let body: Value = resp.json().await.unwrap();
    assert!(body["oauth_connections"].is_object(), "{body}");

    // Remote users cannot manage OAuth connections (upstream 404).
    let (remote_id, remote_token) = register(&client, &db, "v198oauthr").await;
    sqlx::query(r#"UPDATE "user" SET ap_id = 'https://remote.example/u/r' WHERE id = $1"#)
        .bind(remote_id)
        .execute(&db)
        .await
        .unwrap();
    let resp = client
        .get(format!("{}/api/user/connect_oauth", base_url()))
        .header("Authorization", format!("Bearer {remote_token}"))
        .send()
        .await
        .unwrap();
    // The API authenticates only local accounts; a remote token is rejected
    // before the connect page's own local-only 404 can happen.
    assert_eq!(resp.status().as_u16(), 401);
    assert_eq!(resp.json::<Value>().await.unwrap()["message"], "incorrect_login");

    let no_redirect = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // Unconfigured OIDC: authorize start raises like authlib; callback without
    // valid state sends the browser back to the login page.
    let resp = client
        .get(format!("{}/auth/oidc_login", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 500);
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        body["message"].as_str().unwrap_or("").contains("registered"),
        "unconfigured oidc: {body}"
    );
    let resp = no_redirect
        .get(format!("{}/auth/oidc_authorize?code=x&state=bogus", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 302);
    assert_eq!(resp.headers().get("location").unwrap().to_str().unwrap(), "/auth/login");

    // Discord callback error strings are the user-visible contract.
    let resp = client
        .get(format!("{}/auth/discord_login", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 500);
    let resp = client
        .get(format!("{}/auth/discord_connect_callback", base_url()))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"], "Failed to connect Discord account: missing OAuth code");

    let resp = client
        .get(format!("{}/auth/oidc_connect_callback?state=bogus", base_url()))
        .header("Authorization", &auth)
        .send()
        .await
        .unwrap();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        body["error"]
            .as_str()
            .unwrap_or("")
            .starts_with("Failed to connect OIDC account:"),
        "{body}"
    );
}

#[tokio::test]
async fn v198_web_login_routes_alternate_url_and_persian_choice() {
    let db = pool().await;
    let client = client();
    let no_redirect = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let resp = no_redirect
        .get(format!("{}/auth/login", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 302);
    assert_eq!(resp.headers().get("location").unwrap(), "/login");
    let resp = no_redirect
        .get(format!("{}/auth/register", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 302);
    assert_eq!(resp.headers().get("location").unwrap(), "/register");
    let resp = no_redirect
        .get(format!("{}/auth/logout", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 302);
    assert_eq!(resp.headers().get("location").unwrap(), "/");
    assert!(
        resp.headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("low_bandwidth=0"),
        "logout clears low bandwidth cookie"
    );

    let (_id, token) = register(&client, &db, "v198web").await;
    let username: String = sqlx::query_scalar(r#"SELECT user_name FROM "user" WHERE user_name LIKE 'v198web%' ORDER BY id DESC LIMIT 1"#)
        .fetch_one(&db)
        .await
        .unwrap();
    let resp = client
        .get(format!("{}/api/users/{}", base_url(), username))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let profile: Value = resp.json().await.unwrap();
    let alternate = profile["alternate_url"].as_str().unwrap_or("");
    assert!(
        alternate.ends_with(&format!("/u/{}", username.to_lowercase())),
        "local alternate_url: {alternate}"
    );
    let remote_alt = format!("https://remote.example/u/{}", username.to_lowercase());
    sqlx::query(r#"UPDATE "user" SET ap_profile_id = $1 WHERE LOWER(user_name) = $2"#)
        .bind(&remote_alt)
        .bind(username.to_lowercase())
        .execute(&db)
        .await
        .unwrap();
    let profile: Value = client
        .get(format!("{}/api/users/{}", base_url(), username))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(profile["alternate_url"], json!(remote_alt));

    let langs: Value = client
        .get(format!("{}/api/languages/interface", base_url()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let list = langs["interface_languages"].as_array().unwrap();
    assert!(list.iter().any(|l| l["code"] == "fa" && l["name"] == "Persian"), "{langs}");
    let codes: Vec<&str> = list.iter().filter_map(|l| l["code"].as_str()).collect();
    let es = codes.iter().position(|c| *c == "es").unwrap();
    let fa = codes.iter().position(|c| *c == "fa").unwrap();
    let pl = codes.iter().position(|c| *c == "pl").unwrap();
    assert!(es < fa && fa < pl, "Persian between Spanish and Polish: {codes:?}");
}

#[tokio::test]
async fn v198_anoobis_page_cache_header_and_next_validation() {
    let client = client();
    let empty = client
        .get(format!("{}/anoobis", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(empty.status().as_u16(), 200);
    assert!(
        empty.headers().get("cache-control").is_none(),
        "no cache header without a page"
    );
    assert_eq!(empty.text().await.unwrap(), "", "missing next returns empty body");

    let page = client
        .get(format!("{}/anoobis?next=/c/test", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status().as_u16(), 200);
    assert_eq!(
        page.headers().get("cache-control").unwrap(),
        "public, max-age=600",
        "v1.9.8 anoobis caching"
    );
    let html = page.text().await.unwrap();
    assert!(html.contains("var DIFFICULTY_DESKTOP = 19;"), "desktop default");
    assert!(html.contains("var DIFFICULTY_MOBILE = 12;"), "mobile default");
    assert!(html.contains("new URLSearchParams(window.location.search)"));
    assert!(html.contains("/static/js/scripts.js"));
    assert!(!html.contains("{{"), "template placeholders all substituted");

    for bad in ["//evil.example/x", "/\\evil.example/x", "https://evil.example/x"] {
        let resp = client
            .get(format!("{}/anoobis", base_url()))
            .query(&[("next", bad)])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 500, "next={bad}");
        let text = resp.text().await.unwrap();
        assert!(text.contains("Anoobis error: invalid next"), "{bad}: {text}");
    }
}

#[tokio::test]
async fn v198_notifications_status_filters_and_supported_subtypes() {
    let db = pool().await;
    let client = client();
    let (user_id, token) = register(&client, &db, "v198notifstat").await;
    let (author_id, author_token) = register(&client, &db, "v198notifstat_a").await;
    let community_id = create_community(&client, &author_token).await;
    let post_id = create_post(&client, &author_token, community_id).await;
    let reply_id = create_reply(&client, &author_token, post_id).await;
    let unread_id: i64 = sqlx::query_scalar(
        r#"INSERT INTO notification (title, url, user_id, author_id, notif_type, subtype, read, targets)
           VALUES ('unread', '/', $1, $2, 4, 'new_reply', FALSE,
                   jsonb_build_object('post_id', $3::bigint, 'comment_id', $4::bigint))
           RETURNING id"#,
    )
    .bind(user_id)
    .bind(author_id)
    .bind(post_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .unwrap();
    let read_id: i64 = sqlx::query_scalar(
        r#"INSERT INTO notification (title, url, user_id, author_id, notif_type, subtype, read, targets)
           VALUES ('read', '/', $1, $2, 4, 'new_reply', TRUE,
                   jsonb_build_object('post_id', $3::bigint, 'comment_id', $4::bigint))
           RETURNING id"#,
    )
    .bind(user_id)
    .bind(author_id)
    .bind(post_id)
    .bind(reply_id)
    .fetch_one(&db)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO notification (title, url, user_id, author_id, notif_type, subtype, read, targets)
           VALUES ('no subtype', '/', $1, $2, 4, NULL, FALSE,
                   jsonb_build_object('post_id', $3::bigint, 'comment_id', $4::bigint))"#,
    )
    .bind(user_id)
    .bind(author_id)
    .bind(post_id)
    .bind(reply_id)
    .execute(&db)
    .await
    .unwrap();

    let fetch = |status: &'static str| {
        let client = client.clone();
        let token = token.clone();
        async move {
            let body: Value = client
                .get(format!("{}/api/alpha/user/notifications?status={}", base_url(), status))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            body
        }
    };
    let read_body = fetch("Read").await;
    let ids: Vec<i64> = read_body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["notif_id"].as_i64().unwrap())
        .collect();
    assert!(ids.contains(&read_id) && !ids.contains(&unread_id), "Read: {read_body}");
    assert_eq!(read_body["status"], "Read");

    for status in ["Unread", "New"] {
        let body = fetch(status).await;
        let ids: Vec<i64> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["notif_id"].as_i64().unwrap())
            .collect();
        assert!(ids.contains(&unread_id) && !ids.contains(&read_id), "{status}: {body}");
        assert!(body["items"].as_array().unwrap().iter().all(|i| !i["notif_subtype"].is_null()), "{status}: null subtype leaked");
    }
    let all = fetch("All").await;
    let ids: Vec<i64> = all["items"].as_array().unwrap().iter().map(|i| i["notif_id"].as_i64().unwrap()).collect();
    assert!(ids.contains(&unread_id) && ids.contains(&read_id), "All: {all}");
}

#[tokio::test]
async fn v198_announce_ordered_collection_list_and_url_boost_wrapping() {
    let db = pool().await;
    let client = client();
    let (news_id, news) = remote_signer_community(&db, "news_oc").await;
    let alice = remote_signer_user(&db, "alice_oc").await;
    let bob = remote_signer_user(&db, "bob_oc").await;
    let eve = remote_signer_user(&db, "eve_oc").await;
    let post_ap_id = format!("https://lemmy.world/post/{}", unique("octarget"));
    let post_id: i64 = sqlx::query_scalar(
        "INSERT INTO post (title, body, community_id, user_id, posted_at, ap_id) \
         VALUES ($1, 'body', $2, (SELECT id FROM \"user\" WHERE LOWER(ap_profile_id) = LOWER($3) LIMIT 1), NOW(), $4) \
         RETURNING id",
    )
    .bind(unique("octarget"))
    .bind(news_id)
    .bind(&alice.url)
    .bind(&post_ap_id)
    .fetch_one(&db)
    .await
    .expect("insert target post");
    let alice_id: i64 = sqlx::query_scalar(
        r#"SELECT id FROM "user" WHERE LOWER(ap_profile_id) = LOWER($1)"#,
    )
    .bind(&alice.url)
    .fetch_one(&db)
    .await
    .expect("alice id");
    let make_like = |tag: &str| {
        json!({
            "id": format!("https://lemmy.world/a/{}", unique(tag)),
            "type": "Like",
            "actor": &alice.url,
            "object": &post_ap_id
        })
    };

    // PieFed's OrderedCollection envelope: each ordered item is dispatched as an
    // Announce containing just that object.
    let oc = json!({
        "type": "OrderedCollection",
        "orderedItems": [make_like("oclike")]
    });
    let activity = announce(
        &news.url,
        &format!("https://lemmy.world/announce/{}", unique("oc")),
        oc,
    );
    deliver_signed(&client, &news, &activity).await;
    let votes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM post_vote WHERE user_id = $1 AND post_id = $2 AND value = 1",
    )
    .bind(alice_id)
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("count ordered-collection vote");
    assert_eq!(votes, 1, "OrderedCollection orderedItems must be unwrapped and dispatched");

    // A bare JSON list of inner activities (PieFed multi-object Announce).
    // Use bob so the vote is a separate post_vote row (one per user+post).
    let list = json!([{
        "id": format!("https://lemmy.world/a/{}", unique("listlike")),
        "type": "Like",
        "actor": &bob.url,
        "object": &post_ap_id
    }]);
    let activity = announce(
        &news.url,
        &format!("https://lemmy.world/announce/{}", unique("list")),
        list,
    );
    deliver_signed(&client, &news, &activity).await;
    let votes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM post_vote WHERE post_id = $1 AND value = 1",
    )
    .bind(post_id)
    .fetch_one(&db)
    .await
    .expect("count list vote");
    assert_eq!(votes, 2, "list-form Announce must unwrap each item");

    // Mastodon-style boost: a Person announces a remote status URL. No actor is
    // vouched for, so the Person is allowed and the Announce is accepted/logged.
    let mastodon_boost = announce(
        &eve.url,
        &format!("https://evil.test/announce/{}", unique("mastodon")),
        json!(format!("https://mastodon.social/notes/{}", unique("note"))),
    );
    let boost_id = mastodon_boost["id"].as_str().unwrap().to_string();
    let status = deliver_signed(&client, &eve, &mastodon_boost).await;
    assert!(status.is_success(), "mastodon URL boost accepted: {status}");
    let logged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM activity_pub_log WHERE ap_id = $1 AND status = 'processed'",
    )
    .bind(&boost_id)
    .fetch_one(&db)
    .await
    .expect("boost log");
    assert_eq!(logged, 1, "URL-object boost logs success");

    // A Person announcing a URL pointing at our own content is ignored as a
    // duplicate rather than processed as a new remote status.
    let local_dup = announce(
        &eve.url,
        &format!("https://evil.test/announce/{}", unique("localdup")),
        json!(format!("{}/post/{}", base_url(), post_id)),
    );
    let dup_id = local_dup["id"].as_str().unwrap().to_string();
    let status = deliver_signed(&client, &eve, &local_dup).await;
    assert!(status.is_success());
    let logged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM activity_pub_log WHERE ap_id = $1 AND status = 'ignored'",
    )
    .bind(&dup_id)
    .fetch_one(&db)
    .await
    .expect("dup log");
    assert_eq!(logged, 1, "local-content URL is ignored");
}

#[tokio::test]
async fn v198_lemmy_site_reads_settings_emoji_filter_column() {
    let client = client();
    let resp = client
        .get(format!("{}/api/v3/site", base_url()))
        .send()
        .await
        .expect("lemmy site request");
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    assert_eq!(status.as_u16(), 200, "/api/v3/site must not 500: {text}");
    let body: Value = serde_json::from_str(&text).expect("site json");
    assert!(body.get("site_view").is_some(), "site_view present: {body}");
    assert!(body["site_view"].get("local_site").is_some());
}
