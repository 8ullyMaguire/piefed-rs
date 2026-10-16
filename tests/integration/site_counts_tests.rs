//! The instance's own counters must count the instance's own data.
//!
//! The deployed frontend shows the site counts in its header and on the About
//! page, and they read `0 posts · 0 comments · 0 communities · 0 users` on an
//! instance that had all four: the queries filtered on `instance_id = 1`, which
//! no write path ever sets, and on `verified = TRUE`, which registration never
//! sets (verification is opt-in and off on an open instance).
//!
//! This asserts *deltas* rather than absolute values, which is what makes it
//! catch the bug: on an empty instance a count of zero is indistinguishable from
//! a count that cannot see anything, so the test creates one of each and requires
//! the counter to move.
//!
//! Requires a running server at PIEFED_TEST_URL (no default), same as the other
//! integration tests:
//!   cargo test -p ferrisfeed-tests --test site_counts_tests -- --test-threads=1

use reqwest;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099.",
    )
}

fn unique(suffix: &str) -> String {
    // The clock alone is not enough: two threads can read the same tick under a coarse clock,
    // and a duplicate name is a 500 from the unique index rather than a test failure you can
    // read (observed as `community_name_key`, "Database error"). The counter makes uniqueness
    // within this process a property of the code rather than of the clock's resolution.
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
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

async fn register_and_get_token(client: &reqwest::Client, suffix: &str) -> String {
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
    assert!(resp.status().is_success(), "register: {}", resp.status());
    resp.json::<Value>().await.expect("register non-JSON")["token"]
        .as_str()
        .expect("no token")
        .to_string()
}

/// The four counters as the frontend reads them: `/api/v3/site` → site_view.counts.
async fn site_counts(client: &reqwest::Client) -> Value {
    let resp = client
        .get(&format!("{}/api/v3/site", base_url()))
        .send()
        .await
        .expect("site request failed");
    assert!(resp.status().is_success(), "site: {}", resp.status());
    let body: Value = resp.json().await.expect("site non-JSON");
    body["site_view"]["counts"].clone()
}

fn count(counts: &Value, key: &str) -> i64 {
    counts[key]
        .as_i64()
        .unwrap_or_else(|| panic!("no numeric {key} in {counts}"))
}

#[tokio::test]
async fn test_site_counts_move_when_content_is_created() {
    let client = reqwest::Client::new();
    let before = site_counts(&client).await;

    let token = register_and_get_token(&client, "counts").await;

    // A community, a post in it, and a comment on the post.
    let community_name = unique("counts");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .bearer_auth(&token)
        .json(&json!({
            "name": &community_name,
            "title": "Counts",
            "description": "Created to check the instance counters."
        }))
        .send()
        .await
        .expect("community create failed");
    assert!(
        resp.status().is_success(),
        "community create: {} {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let community: Value = resp.json().await.expect("community non-JSON");
    let community_id = community["id"]
        .as_i64()
        .or_else(|| community["community"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id in {community}"));

    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .bearer_auth(&token)
        .json(&json!({
            "title": "A post that must be counted",
            "body": "Body.",
            "community_id": community_id,
            "type": "text"
        }))
        .send()
        .await
        .expect("post create failed");
    assert!(resp.status().is_success(), "post create: {}", resp.status());
    let post: Value = resp.json().await.expect("post non-JSON");
    let post_id = post["id"]
        .as_i64()
        .or_else(|| post["post"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no post id in {post}"));

    let resp = client
        .post(&format!("{}/api/comments", base_url()))
        .bearer_auth(&token)
        .json(&json!({
            "post_id": post_id,
            "body": "A comment that must be counted."
        }))
        .send()
        .await
        .expect("comment create failed");
    assert!(
        resp.status().is_success(),
        "comment create: {}",
        resp.status()
    );

    let after = site_counts(&client).await;

    for (key, what) in [
        ("users", "registering a user"),
        ("communities", "creating a community"),
        ("posts", "creating a post"),
        ("comments", "creating a comment"),
    ] {
        assert!(
            count(&after, key) > count(&before, key),
            "{what} did not increase the site's {key} count \
             ({} then {}). The counter cannot see the rows the API just created — \
             which is what it looked like when the frontend showed 0 posts above a \
             feed of three.",
            count(&before, key),
            count(&after, key)
        );
    }

    // ── the counters on a card, which are per row ─────────────────────────
    // Same failure, one level down: the cards read `post.reply_count`, a stored
    // column the comment endpoint never touched, so every thread in the deployed
    // UI read "0 comments".
    let listed_posts = client
        .get(&format!(
            "{}/api/posts?community_id={}",
            base_url(),
            community_id
        ))
        .send()
        .await
        .expect("posts listing failed")
        .json::<Value>()
        .await
        .expect("posts listing non-JSON");
    let rows = listed_posts["posts"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        count(&after, "posts") >= rows.len() as i64,
        "the site reports fewer posts ({}) than the listing returns ({})",
        count(&after, "posts"),
        rows.len()
    );

    let mine = rows
        .iter()
        .find(|row| row["title"] == "A post that must be counted")
        .unwrap_or_else(|| panic!("the post just created is not in the listing: {rows:?}"));
    assert_eq!(
        mine["reply_count"].as_i64(),
        Some(1),
        "reply_count did not count the reply: {mine}"
    );

    // ── the surfaces must not disagree ────────────────────────────────────
    // Three places count "this instance's users": `/api/v3/site` (the header),
    // `/api/alpha/site` (the About page) and nodeinfo (the fediverse's view).
    // They read three different queries, and two of them counted every row —
    // including federated actors — so the instance reported 5 users on one page
    // and 3 on another. Nothing failed; that is the point.
    let alpha: Value = client
        .get(&format!("{}/api/alpha/site", base_url()))
        .send()
        .await
        .expect("alpha site failed")
        .json()
        .await
        .expect("alpha site non-JSON");
    let alpha_users = alpha["site"]["user_count"]
        .as_i64()
        .unwrap_or_else(|| panic!("no numeric user_count in the alpha site payload: {alpha}"));
    assert_eq!(
        count(&after, "users"),
        alpha_users,
        "the header and the About page must count the same users"
    );

    let nodeinfo: Value = client
        .get(&format!("{}/nodeinfo/2.0", base_url()))
        .send()
        .await
        .expect("nodeinfo failed")
        .json()
        .await
        .expect("nodeinfo non-JSON");
    let nodeinfo_users = nodeinfo["usage"]["users"]["total"]
        .as_i64()
        .unwrap_or_else(|| panic!("no numeric user total in nodeinfo: {nodeinfo}"));
    assert_eq!(
        count(&after, "users"),
        nodeinfo_users,
        "nodeinfo's user total must be the same number the site shows"
    );

    // And the community's own numbers, which the community page header shows.
    let community: Value = client
        .get(&format!(
            "{}/api/communities/by-name/{}",
            base_url(),
            community_name
        ))
        .send()
        .await
        .expect("community lookup failed")
        .json()
        .await
        .expect("community non-JSON");
    let community = if community.get("post_count").is_some() {
        community
    } else {
        community["community"].clone()
    };
    assert!(
        community["post_count"].as_i64().unwrap_or(0) >= 1,
        "the community does not count its own post: {community}"
    );
}
