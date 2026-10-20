//! The community listing applies the viewer's blocks.
//!
//! **Why this file exists.** Upstream's community list applies three
//! viewer-specific filters before it returns a page
//! (`app/api/alpha/utils/community.py:74-83`):
//!
//! ```text
//! banned_from           = communities_banned_from(user_id)
//! blocked_instance_ids  = blocked_or_banned_instances(user_id)
//! blocked_community_ids = blocked_communities(user_id)
//! ```
//!
//! and then excludes the matching communities. The port applied none of them,
//! so a reader who had blocked a community, had been banned from a community,
//! or had blocked the instance a community lived on still received that
//! community in the listing. The listing was the one community surface where
//! a block did not take effect.
//!
//! The instance filter is the one with a real trap. Upstream writes it as
//! `Community.instance_id.not_in(blocked_instance_ids)` with NO null
//! allowance, so a community whose `instance_id` was never stamped is
//! invisible to a reader who blocked any instance. The port created every
//! local community with a NULL `instance_id` (the create route never wrote
//! the column), which would have made every local community invisible to
//! exactly the readers who had used the instance-block feature. The write
//! paths now stamp the instance, and `post::backfill_local_instances` stamps
//! the rows that predate that.
//!
//! Each test asserts the filter from BOTH sides: the blocked reader must not
//! receive the community, and an unblocked reader must still receive it. The
//! second half is what makes the first meaningful — a filter that dropped
//! every community would satisfy the first assertion alone.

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
    resp.json().await.expect("register non-JSON")
}

fn token_of(resp: &Value) -> String {
    resp["token"].as_str().expect("no token").to_string()
}

fn user_id_of(resp: &Value) -> i64 {
    resp["user_id"].as_i64().expect("no user_id")
}

async fn pool() -> PgPool {
    PgPool::connect(&database_url())
        .await
        .expect("connect to the throwaway DB")
}

/// Create a community owned by `owner_token`. Returns the community id.
async fn create_community(client: &reqwest::Client, owner_token: &str) -> i64 {
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .bearer_auth(owner_token)
        .json(&json!({
            "name": unique("commlist"),
            "title": "Community List Test",
            "description": "for community list block tests"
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

/// The ids of the communities in the alpha community listing, read as the
/// authenticated reader `token`.
///
/// An authenticated request is required: the filters are viewer filters, and
/// an anonymous reader has no blocks to apply.
async fn listed_community_ids(client: &reqwest::Client, token: &str) -> Vec<i64> {
    let resp = client
        .get(&format!(
            "{}/api/alpha/community/list?limit=50",
            base_url()
        ))
        .bearer_auth(token)
        .send()
        .await
        .expect("list communities failed");
    assert!(
        resp.status().is_success(),
        "list communities failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("non-JSON communities");
    body["communities"]
        .as_array()
        .expect("no communities array")
        .iter()
        .filter_map(|c| c["community"]["id"].as_i64().or_else(|| c["id"].as_i64()))
        .collect()
}

/// A blocked community is absent from the blocker's listing, and present in
/// everyone else's.
#[tokio::test]
async fn a_blocked_community_does_not_appear_in_the_blockers_listing() {
    let client = reqwest::Client::new();
    let blocker = register(&client, "commblock").await;
    let other = register(&client, "commother").await;
    let blocker_token = token_of(&blocker);
    let other_token = token_of(&other);

    let community_id = create_community(&client, &other_token).await;

    let before = listed_community_ids(&client, &blocker_token).await;
    assert!(
        before.contains(&community_id),
        "the blocker cannot see the community before blocking it: {before:?}"
    );

    let resp = client
        .post(&format!(
            "{}/api/communities/{}/block",
            base_url(),
            community_id
        ))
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

    let after = listed_community_ids(&client, &blocker_token).await;
    assert!(
        !after.contains(&community_id),
        "the blocker still receives the community they blocked: {after:?}"
    );

    // The other side: the block is the blocker's, not the community's fate.
    let other_view = listed_community_ids(&client, &other_token).await;
    assert!(
        other_view.contains(&community_id),
        "the community vanished from an unblocked reader's listing too: {other_view:?}"
    );
}

/// A community on a blocked instance is absent from the blocker's listing.
///
/// The instance is remote, and the community is created by a user who lives on
/// it — the case upstream's `Community.instance_id` filter exists for.
#[tokio::test]
async fn a_community_on_a_blocked_instance_does_not_appear_in_the_blockers_listing() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let blocker = register(&client, "cinstb").await;
    let other = register(&client, "cinsta").await;
    let blocker_token = token_of(&blocker);
    let other_token = token_of(&other);

    // A remote instance for the other user to live on.
    let domain = format!("{}.example.invalid", unique("cinst"));
    let instance_id: i64 = sqlx::query_scalar(
        "INSERT INTO instance (domain, software) VALUES ($1, 'remote') RETURNING id",
    )
    .bind(&domain)
    .fetch_one(&db)
    .await
    .expect("insert the instance");

    sqlx::query("UPDATE \"user\" SET instance_id = $1 WHERE id = $2")
        .bind(instance_id)
        .bind(user_id_of(&other))
        .execute(&db)
        .await
        .expect("move the user onto the instance");

    let community_id = create_community(&client, &other_token).await;

    // The community carries the owner's instance, which is what the filter
    // reads. The create route stamps the local instance, so the community is
    // moved onto the remote instance here — the same state a federated
    // community is in.
    sqlx::query("UPDATE community SET instance_id = $1 WHERE id = $2")
        .bind(instance_id)
        .bind(community_id)
        .execute(&db)
        .await
        .expect("move the community onto the instance");

    let before = listed_community_ids(&client, &blocker_token).await;
    assert!(
        before.contains(&community_id),
        "the blocker cannot see the community before blocking the instance: {before:?}"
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

    let after = listed_community_ids(&client, &blocker_token).await;
    assert!(
        !after.contains(&community_id),
        "the blocker still receives the community on the instance they blocked: {after:?}"
    );

    let other_view = listed_community_ids(&client, &other_token).await;
    assert!(
        other_view.contains(&community_id),
        "the community vanished from an unblocked reader's listing too: {other_view:?}"
    );
}

/// A local community carries the local instance id.
///
/// This is the invariant the instance filter rests on. Upstream's filter has
/// no NULL allowance, so a community with no `instance_id` is invisible to a
/// reader who blocked any instance — and the port created every local
/// community with exactly that NULL.
#[tokio::test]
async fn a_local_community_carries_the_local_instance_id() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let owner = register(&client, "cstamp").await;
    let owner_token = token_of(&owner);

    let community_id = create_community(&client, &owner_token).await;

    let instance_id: Option<i64> =
        sqlx::query_scalar("SELECT instance_id FROM community WHERE id = $1")
            .bind(community_id)
            .fetch_one(&db)
            .await
            .expect("read the community's instance_id");

    assert!(
        instance_id.is_some(),
        "the community was created with a NULL instance_id; upstream's community \
         list filters on `Community.instance_id.not_in(...)` with no null \
         allowance, so every reader who blocked any instance would lose every \
         local community"
    );
}

/// A local post carries the local instance id.
///
/// Same invariant, on the post listing's side: upstream's post filter is
/// `p.instance_id NOT IN :ids` with no null allowance either
/// (`app/api/alpha/utils/post.py:141`).
#[tokio::test]
async fn a_local_post_carries_the_local_instance_id() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let owner = register(&client, "pstamp").await;
    let owner_token = token_of(&owner);

    let community_id = create_community(&client, &owner_token).await;

    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .bearer_auth(&owner_token)
        .json(&json!({
            "community_id": community_id,
            "title": unique("cstamppost"),
            "body": "for the instance stamp test"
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
    let post_id = body["post"]["id"]
        .as_i64()
        .or_else(|| body["id"].as_i64())
        .expect("no post id in the response");

    let instance_id: Option<i64> =
        sqlx::query_scalar("SELECT instance_id FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_one(&db)
            .await
            .expect("read the post's instance_id");

    assert!(
        instance_id.is_some(),
        "the post was created with a NULL instance_id; upstream's post filter \
         is `p.instance_id NOT IN :ids` with no null allowance, so every reader \
         who blocked any instance would lose every local post"
    );
}
