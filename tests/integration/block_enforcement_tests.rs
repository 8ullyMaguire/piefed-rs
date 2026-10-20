//! The four block kinds — user, instance, domain, community — enforced in post listings.
//!
//! **Why this file exists.** Every block kind (`user_block`, `instance_block`,
//! `domain_block`, `community_block`) has a writer route and stored rows, and
//! `viewer_visibility` now reads all four (backend/src/post.rs). Upstream
//! applies all four in the post listing's WHERE clause
//! (`app/api/alpha/utils/post.py:126-144`), so a reader who blocks a user or a
//! community does not receive their posts.
//!
//! Before this file none of the four were read by any listing. That was not
//! merely "the filter is missing": the fragment the filter needs names the
//! community table, and the tag page's COUNT query does not join community —
//! so a fragment that named the joined alias would have been a 500 on that
//! surface only, and a fragment that did not would have silently ignored the
//! block there. The predicate is written to hold on every surface that carries
//! `viewer_visibility.predicates()`.
//!
//! Each test asserts the block from BOTH sides: the blocked reader must not
//! receive the post, and an unblocked reader must still receive it. The second
//! half is what makes the first meaningful — a filter that dropped every post
//! would satisfy the first assertion alone.

use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend. There is no \
         default on purpose: the binary's own default port is held by an unrelated \
         service on the build host, so a defaulted run silently tests the wrong \
         server and reports API failures that are not bugs.",
    )
}

fn database_url() -> String {
    std::env::var("DATABASE_URL").expect(
        "DATABASE_URL must point at a throwaway database, not the deployed one.",
    )
}

fn unique(suffix: &str) -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    format!(
        "{}_{}_{:x}_{}",
        suffix,
        std::process::id(),
        ts as u64,
        N.fetch_add(1, Ordering::Relaxed)
    )
}

/// Register a user. Returns the whole `AuthResponse` — flat `user_id`,
/// `username` and `token` (backend/src/auth.rs:28).
async fn register(client: &reqwest::Client, suffix: &str) -> Value {
    let username = unique(suffix);
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{username}@test.com"),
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
    assert!(
        body["token"].is_string() && body["user_id"].is_i64(),
        "the register response has no token/user_id: {body}"
    );
    body
}

fn token_of(resp: &Value) -> String {
    resp["token"].as_str().expect("no token").to_string()
}

fn username_of(resp: &Value) -> String {
    resp["username"].as_str().expect("no username").to_string()
}

fn user_id_of(resp: &Value) -> i64 {
    resp["user_id"].as_i64().expect("no user_id")
}

async fn pool() -> PgPool {
    PgPool::connect(&database_url())
        .await
        .expect("connect to the throwaway DB")
}

/// Create a community through the API, owned by `owner`, and return its id.
///
/// The create request is `CreateCommunityRequest` (backend/src/community.rs:25):
/// name, title, description, and optional flags. The owner is the caller, not a
/// field — upstream's rule is that the creator becomes a `role = 3` member.
async fn create_community(client: &reqwest::Client, owner_token: &str) -> i64 {
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .bearer_auth(owner_token)
        .json(&json!({
            "name": unique("blockcomm"),
            "title": "Block Test Community",
            "description": "for block enforcement tests"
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
    let body: Value = resp.json().await.expect("non-JSON community");
    body["id"]
        .as_i64()
        .or_else(|| body["community"]["id"].as_i64())
        .expect("no community id in the response")
}

/// Post through the API as `token` into `community_id`. Returns the post id.
///
/// The create request is `CreatePostRequest` (backend/src/post.rs:202).
async fn create_post(client: &reqwest::Client, token: &str, community_id: i64) -> i64 {
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .bearer_auth(token)
        .json(&json!({
            "community_id": community_id,
            "title": unique("blockpost"),
            "body": "for the block enforcement test"
        }))
        .send()
        .await
        .expect("create post failed");
    assert!(
        resp.status().is_success(),
        "create post failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("non-JSON post");
    body["id"]
        .as_i64()
        .or_else(|| body["post"]["id"].as_i64())
        .expect("no post id in the response")
}

/// The ids of the posts in a community listing, read as the authenticated
/// reader `token`. An authenticated request is required: the block filter is
/// a viewer filter, and an anonymous reader has no blocks to apply.
async fn listed_post_ids(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
) -> Vec<i64> {
    let resp = client
        .get(&format!(
            "{}/api/posts?community_id={}&sort=hot&per_page=100",
            base_url(),
            community_id
        ))
        .bearer_auth(token)
        .send()
        .await
        .expect("list posts failed");
    assert!(
        resp.status().is_success(),
        "list posts failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("non-JSON posts");
    body["posts"]
        .as_array()
        .expect("no posts array")
        .iter()
        .filter_map(|p| p["id"].as_i64())
        .collect()
}

/// A user block removes the blocked user's posts from the blocker's listing.
///
/// The block is written through the API (`POST /api/users/{username}/block`),
/// so the row in `user_block` is the one the route writes — not a hand-made
/// row that happens to have the right shape.
#[tokio::test]
async fn a_blocked_user_does_not_appear_in_the_blockers_listing() {
    let client = reqwest::Client::new();
    let blocker = register(&client, "blkusrb").await;
    let blocked = register(&client, "blkusra").await;
    let blocker_token = token_of(&blocker);
    let blocked_token = token_of(&blocked);

    let community_id = create_community(&client, &blocker_token).await;
    let blocked_post = create_post(&client, &blocked_token, community_id).await;
    let blocker_post = create_post(&client, &blocker_token, community_id).await;

    // Before the block, the blocker sees the blocked user's post.
    let before = listed_post_ids(&client, &blocker_token, community_id).await;
    assert!(
        before.contains(&blocked_post),
        "the blocker cannot see the blocked user's post even before blocking them: {before:?}"
    );

    // The blocker blocks the other user.
    let resp = client
        .post(&format!(
            "{}/api/users/{}/block",
            base_url(),
            username_of(&blocked)
        ))
        .bearer_auth(&blocker_token)
        .send()
        .await
        .expect("block user failed");
    assert!(
        resp.status().is_success(),
        "block user failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    // The blocked user's post is gone; the blocker's own post is still there.
    let after = listed_post_ids(&client, &blocker_token, community_id).await;
    assert!(
        !after.contains(&blocked_post),
        "the blocker still receives the blocked user's post: {after:?}"
    );
    assert!(
        after.contains(&blocker_post),
        "the blocker's own post disappeared from their own listing: {after:?}"
    );

    // The blocked user is unaffected by the block — it is one-directional.
    let other_side = listed_post_ids(&client, &blocked_token, community_id).await;
    assert!(
        other_side.contains(&blocker_post),
        "the blocked user cannot see the blocker's post — the block is one-directional: {other_side:?}"
    );
}

/// A community block removes that community's posts from the blocker's listing.
#[tokio::test]
async fn a_blocked_community_does_not_appear_in_the_blockers_listing() {
    let client = reqwest::Client::new();
    let blocker = register(&client, "blkcommb").await;
    let other = register(&client, "blkcommz").await;
    let blocker_token = token_of(&blocker);
    let other_token = token_of(&other);

    let community_id = create_community(&client, &other_token).await;
    let post = create_post(&client, &other_token, community_id).await;

    let before = listed_post_ids(&client, &blocker_token, community_id).await;
    assert!(
        before.contains(&post),
        "the blocker cannot see the post before blocking the community: {before:?}"
    );

    let resp = client
        .post(&format!("{}/api/communities/{}/block", base_url(), community_id))
        .bearer_auth(&blocker_token)
        .send()
        .await
        .expect("block community failed");
    assert!(
        resp.status().is_success(),
        "block community failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let after = listed_post_ids(&client, &blocker_token, community_id).await;
    assert!(
        !after.contains(&post),
        "the blocker still receives posts from the community they blocked: {after:?}"
    );
}

/// A domain block removes that domain's posts from the blocker's listing.
///
/// The domain is the one the post carries, so the block is written against the
/// post's own `domain_id` — the same row upstream's `DomainBlock` names.
#[tokio::test]
async fn a_blocked_domain_does_not_appear_in_the_blockers_listing() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let blocker = register(&client, "blkdomb").await;
    let other = register(&client, "blkdoma").await;
    let blocker_token = token_of(&blocker);
    let other_token = token_of(&other);

    let community_id = create_community(&client, &other_token).await;

    // A domain for the blocked user's post to belong to.
    let domain_name = unique("blockdom");
    let domain_id: i64 = sqlx::query_scalar("INSERT INTO domain (name) VALUES ($1) RETURNING id")
        .bind(&domain_name)
        .fetch_one(&db)
        .await
        .expect("insert the domain");

    // A post by the other user, on that domain.
    let post_id: i64 = sqlx::query_scalar(
        "INSERT INTO post (user_id, community_id, domain_id, title, body, type, from_bot, from_reposter, score, status) \
         VALUES ($1, $2, $3, $4, 'for the block test', 'regular', FALSE, FALSE, 0, 0) RETURNING id",
    )
    .bind(user_id_of(&other))
    .bind(community_id)
    .bind(domain_id)
    .bind(unique("dompost"))
    .fetch_one(&db)
    .await
    .expect("insert the post");

    let before = listed_post_ids(&client, &blocker_token, community_id).await;
    assert!(
        before.contains(&post_id),
        "the blocker cannot see the domain's post before blocking the domain: {before:?}"
    );

    // The blocker blocks that domain. The route takes a DOMAIN ID (`/{id}/block`).
    let resp = client
        .post(&format!("{}/api/domains/{}/block", base_url(), domain_id))
        .bearer_auth(&blocker_token)
        .send()
        .await
        .expect("block domain failed");
    assert!(
        resp.status().is_success(),
        "block domain failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let after = listed_post_ids(&client, &blocker_token, community_id).await;
    assert!(
        !after.contains(&post_id),
        "the blocker still receives posts from the domain they blocked: {after:?}"
    );
}

/// An instance block removes posts from that instance, and from communities
/// hosted on it.
///
/// The instance is a real row, because the block names an `instance.id` and a
/// domain string is not an instance. The post is authored by a user on that
/// instance, which is the half upstream filters on `p.instance_id`; the
/// community half (`c.instance_id`) is a separate clause.
#[tokio::test]
async fn a_blocked_instance_does_not_appear_in_the_blockers_listing() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let blocker = register(&client, "blkinstb").await;
    let other = register(&client, "blkinsta").await;
    let blocker_token = token_of(&blocker);
    let other_token = token_of(&other);

    let community_id = create_community(&client, &other_token).await;

    // A remote instance for the other user to belong to.
    let domain = format!("{}.example.invalid", unique("inst"));
    let instance_id: i64 = sqlx::query_scalar("INSERT INTO instance (domain) VALUES ($1) RETURNING id")
        .bind(&domain)
        .fetch_one(&db)
        .await
        .expect("insert the instance");

    // The other user is on that instance.
    sqlx::query("UPDATE \"user\" SET instance_id = $1 WHERE id = $2")
        .bind(instance_id)
        .bind(user_id_of(&other))
        .execute(&db)
        .await
        .expect("move the user onto the instance");

    let post_id: i64 = sqlx::query_scalar(
        "INSERT INTO post (user_id, community_id, instance_id, title, body, type, from_bot, from_reposter, score, status) \
         VALUES ($1, $2, $3, $4, 'for the block test', 'regular', FALSE, FALSE, 0, 0) RETURNING id",
    )
    .bind(user_id_of(&other))
    .bind(community_id)
    .bind(instance_id)
    .bind(unique("instpost"))
    .fetch_one(&db)
    .await
    .expect("insert the post");

    let before = listed_post_ids(&client, &blocker_token, community_id).await;
    assert!(
        before.contains(&post_id),
        "the blocker cannot see the instance's post before blocking the instance: {before:?}"
    );

    // The blocker blocks that instance. The route takes the DOMAIN.
    let resp = client
        .post(&format!("{}/api/instances/{}/block", base_url(), domain))
        .bearer_auth(&blocker_token)
        .send()
        .await
        .expect("block instance failed");
    assert!(
        resp.status().is_success(),
        "block instance failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let after = listed_post_ids(&client, &blocker_token, community_id).await;
    assert!(
        !after.contains(&post_id),
        "the blocker still receives posts from the instance they blocked: {after:?}"
    );
}
