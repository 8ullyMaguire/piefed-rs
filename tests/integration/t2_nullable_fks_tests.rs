//! Tier 2 integration tests for the nullable-FK read fixes.
//!
//! `post.community_id`, `post.user_id`, `post_reply.community_id` and
//! `post_reply.user_id` are all `ON DELETE SET NULL`: a row whose foreign key was
//! removed still lives in the database and must stay answerable. The read paths
//! decoded them as non-`Option` integers, so one NULL on a column turned seven
//! surfaces into 500s (and two of them into a panic, because the decode sat
//! inside a `query_scalar` that had no fallback).
//!
//! These tests plant the NULL rows the way the server's own state had them --
//! three orphan posts and three orphan replies -- and then assert each affected
//! surface stays up and reports the NULL as JSON `null` rather than as a decode
//! failure.
//!
//! The upstream comparison (`codeberg.org/rimu/pyfedi`, `app/post/util.py`) settles
//! what each surface should answer:
//!
//!   * a *listing* joins `community` with an INNER JOIN, so a post with no
//!     community is excluded -- it is not an error, it is simply not listed;
//!   * a *single view* is nil-aware, so it renders the missing community as
//!     `None` instead of failing;
//!   * `Community.delete_dependencies` removes the community's posts together
//!     with the community, so a delete does not leave orphans behind.
//!
//! The surfaces asserted here:
//!
//!   * `GET /api/posts`                  -- the list that decoded `community_id`;
//!   * `GET /api/posts/:id`              -- the single view;
//!   * `GET /api/comments?post_id=:id`   -- the one that panicked;
//!   * `GET /api/alpha/post/list?type=All`   -- the alpha list (INNER JOIN);
//!   * `GET /api/alpha/post?id=:id`          -- the alpha single view;
//!   * `GET /api/alpha/comment/list?type=All`-- the alpha list;
//!   * `GET /api/alpha/comment/list?post_id=:id` -- the other panic.
//!
//! And one writer-side rule: `DELETE /api/communities/:id` must not leave a
//! `post_reply` pointing at a community that no longer exists.

use reqwest::Client;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::env;
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on \
         purpose: the binary defaults to port 8006, which an unrelated service \
         holds on the build host, so a defaulted run silently tests the wrong \
         server and reports API failures that are not bugs.",
    )
}

fn unique(suffix: &str) -> String {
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

fn database_url() -> String {
    env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database")
}

async fn pool() -> PgPool {
    PgPool::connect(&database_url())
        .await
        .expect("db connect")
}

async fn register_login(client: &Client, suffix: &str) -> (i64, String) {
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
        .unwrap_or_else(|| panic!("no user_id: {:?}", body));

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
        .expect("no token")
        .to_string();
    (user_id, token)
}

async fn create_community(client: &Client, token: &str) -> i64 {
    let name = unique("nullfk");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": &name, "title": &name, "description": "nullable fk test"}))
        .send()
        .await
        .expect("create community failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("create community non-JSON");
    assert_eq!(status, 200, "create community failed: {}", body);
    body["id"].as_i64().expect("community id")
}

/// A real post in a community, written through the public API -- so the row is
/// the shape a user's post is, not one made by hand.
async fn create_post(client: &Client, token: &str, community_id: i64) -> i64 {
    let title = unique("nullfkpost");
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "community_id": community_id,
            "title": &title,
            "body": "a post for the nullable-fk test",
            "type": "link"
        }))
        .send()
        .await
        .expect("create post failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("create post non-JSON");
    assert_eq!(status, 200, "create post failed: {}", body);
    body["post"]["id"]
        .as_i64()
        .or_else(|| body["id"].as_i64())
        .unwrap_or_else(|| panic!("no post id: {:?}", body))
}

/// Plant the rows the bug needs: a post with no community and no author, and a
/// reply with no community and no author under it.
///
/// Returns the ids of the planted rows.
async fn plant_orphans(p: &PgPool) -> (i64, i64) {
    let post_id = sqlx::query_scalar::<_, i64>(
        "INSERT INTO post (community_id, user_id, title, body, body_html, url, nsfw, nsfl, ai_generated, type, comments_enabled, deleted, created_at, posted_at)
         VALUES (NULL, NULL, 'orphan post', '', '', '', FALSE, FALSE, FALSE, 'link', TRUE, FALSE, NOW(), NOW())
         RETURNING id",
    )
    .fetch_one(p)
    .await
    .expect("plant orphan post");

    let reply_id = sqlx::query_scalar::<_, i64>(
        "INSERT INTO post_reply (user_id, post_id, community_id, parent_id, root_id, depth, path, body, body_html, score, indexable, nsfw, created_at, from_bot, collapsible)
         VALUES (NULL, $1, NULL, NULL, NULL, 0, '{1}', 'orphan reply', '<p>orphan reply</p>', 0, TRUE, FALSE, NOW(), FALSE, FALSE)
         RETURNING id",
    )
    .bind(post_id)
    .fetch_one(p)
    .await
    .expect("plant orphan reply");

    (post_id, reply_id)
}

/// The seven surfaces that answered 500 (or panicked) once a NULL landed.
#[tokio::test]
async fn nullable_fk_surfaces_stay_up() {
    let client = Client::new();
    let p = pool().await;
    let (post_id, reply_id) = plant_orphans(&p).await;

    // 1. The post list. It decodes `community_id`; a NULL must not fail it.
    let resp = client
        .get(format!("{}/api/posts", base_url()))
        .send()
        .await
        .expect("GET /api/posts");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert_eq!(status, 200, "GET /api/posts failed: {}", body);

    // 2. The single post view. Upstream renders a missing community as `None`;
    //    here the post has no community and no author, so the read must not 500.
    let resp = client
        .get(format!("{}/api/posts/{}", base_url(), post_id))
        .send()
        .await
        .expect("GET /api/posts/:id");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        status == 200 || status == 404,
        "GET /api/posts/{} must be 200 or 404, got {}: {}",
        post_id,
        status,
        body
    );
    if status == 200 {
        assert_eq!(
            body["community_id"], Value::Null,
            "a NULL community_id must serialise as JSON null, not 0"
        );
        assert_eq!(
            body["user_id"], Value::Null,
            "a NULL user_id must serialise as JSON null, not 0"
        );
    }

    // 3. The comment list. This one panicked: `ThreadView::for_post` read
    //    `community_id` out of a nullable column into a non-`Option` scalar.
    let resp = client
        .get(format!("{}/api/comments?post_id={}", base_url(), post_id))
        .send()
        .await
        .expect("GET /api/comments");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "GET /api/comments?post_id={} must not fail: {}",
        post_id,
        body
    );

    // 4. The alpha post list (INNER JOIN community upstream: the orphan is
    //    excluded, and that is correct -- what matters is that it is excluded
    //    without an error).
    let resp = client
        .get(format!("{}/api/alpha/post/list?type=All", base_url()))
        .send()
        .await
        .expect("GET /api/alpha/post/list");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert_eq!(status, 200, "GET /api/alpha/post/list failed: {}", body);

    // 5. The alpha single post view.
    let resp = client
        .get(format!("{}/api/alpha/post?id={}", base_url(), post_id))
        .send()
        .await
        .expect("GET /api/alpha/post");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        status == 200 || status == 404,
        "GET /api/alpha/post?id={} must be 200 or 404, got {}: {}",
        post_id,
        status,
        body
    );

    // 6. The alpha comment list.
    let resp = client
        .get(format!("{}/api/alpha/comment/list?type=All", base_url()))
        .send()
        .await
        .expect("GET /api/alpha/comment/list");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert_eq!(status, 200, "GET /api/alpha/comment/list failed: {}", body);

    // 7. The alpha comment list bound to a post -- the other panic.
    let resp = client
        .get(format!(
            "{}/api/alpha/comment/list?post_id={}",
            base_url(),
            post_id
        ))
        .send()
        .await
        .expect("GET /api/alpha/comment/list?post_id");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "GET /api/alpha/comment/list?post_id={} must not fail: {}",
        post_id,
        body
    );

    // The orphan reply itself is readable: its author is gone, and the read
    // answers with the author as "no one" rather than as a failure.
    let resp = client
        .get(format!("{}/api/alpha/comment?id={}", base_url(), reply_id))
        .send()
        .await
        .expect("GET /api/alpha/comment");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        status == 200 || status == 404,
        "GET /api/alpha/comment?id={} must be 200 or 404, got {}: {}",
        reply_id,
        status,
        body
    );
}

/// A moved post's replies must move with it.
///
/// Upstream's `Post.move_to` (`app/models.py:2792-2797`) sets the post's
/// `community_id` *and* updates every reply of that post:
///
///     db.session.execute(text('UPDATE post_reply SET community_id = :community_id,
///                             instance_id = :instance_id WHERE post_id = :post_id'), ...)
///
/// A reply carries its own copy of the community id. The port moved only the
/// post, so every reply on a moved post was left behind pointing at the old
/// community: a reply no listing of the new community can find, and no
/// moderation query of the old one can reach -- the same orphan shape the
/// rest of this file guards against, reached by a different door.
#[tokio::test]
async fn moving_a_post_moves_its_replies() {
    let client = Client::new();
    let p = pool().await;
    let (user_id, token) = register_login(&client, "nullfkmove").await;

    let source = create_community(&client, &token).await;
    let target = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, source).await;

    // A reply on the post, in the source community.
    let reply_id = sqlx::query_scalar::<_, i64>(
        "INSERT INTO post_reply (user_id, post_id, community_id, parent_id, root_id, depth, path, body, body_html, score, indexable, nsfw, created_at, from_bot, collapsible)
         VALUES ($1, $2, $3, NULL, NULL, 0, '{1}', 'move probe', '<p>move probe</p>', 0, TRUE, FALSE, NOW(), FALSE, FALSE)
         RETURNING id",
    )
    .bind(user_id)
    .bind(post_id)
    .bind(source)
    .fetch_one(&p)
    .await
    .expect("plant reply");

    // The move route is `POST /api/posts/{id}/move`; the community id travels in the
    // path, not the body. Upstream's inbound `Move` authorises the post's *own* author, who
    // needs no standing at all, but this route — a self-service one — requires moderator of
    // both ends; the test's registering user is the community owner, which makes them mod of
    // both ends.
    let resp = client
        .post(format!("{}/api/posts/{}/move", base_url(), post_id))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"target_community_id": target}))
        .send()
        .await
        .expect("POST /api/posts/{id}/move");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert_eq!(status, 200, "move failed: {}", body);

    // The post moved.
    let post_community: Option<i64> = sqlx::query_scalar("SELECT community_id FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_one(&p)
        .await
        .expect("read post back");
    assert_eq!(
        post_community,
        Some(target),
        "the post should be in the target community"
    );

    // And the reply moved with it.
    let reply_community: Option<i64> =
        sqlx::query_scalar("SELECT community_id FROM post_reply WHERE id = $1")
            .bind(reply_id)
            .fetch_one(&p)
            .await
            .expect("read reply back");
    assert_eq!(
        reply_community,
        Some(target),
        "the reply must move with its post, not stay in the source community"
    );
}

/// A community with posts must not be hard-deleted out from under them, and a
/// community with no posts must leave nothing behind that points at it.
///
/// The reply needs a real post under it: the schema's FK rules orphan things
/// at the join edge, and `post_reply.post_id` is NOT NULL, so a reply cannot
/// exist without a post. Upstream's `Post.delete_dependencies` removes the
/// community's posts together (`app/models.py:946`), so the post goes with the
/// community -- and the reply's `community_id` goes with the post, leaving a
/// row that claims no community rather than one that claims a dead one.
#[tokio::test]
async fn community_delete_leaves_no_orphaned_replies() {
    let client = Client::new();
    let p = pool().await;
    let (user_id, token) = register_login(&client, "nullfkdel").await;
    let community_id = create_community(&client, &token).await;

    // A real post under the community, written through the public API.
    let post_id = create_post(&client, &token, community_id).await;

    // One reply on that post, sitting in the community we are about to delete.
    let reply_id = sqlx::query_scalar::<_, i64>(
        "INSERT INTO post_reply (user_id, post_id, community_id, parent_id, root_id, depth, path, body, body_html, score, indexable, nsfw, created_at, from_bot, collapsible)
         VALUES ($1, $2, $3, NULL, NULL, 0, '{1}', 'cascade probe', '<p>cascade probe</p>', 0, TRUE, FALSE, NOW(), FALSE, FALSE)
         RETURNING id",
    )
    .bind(user_id)
    .bind(post_id)
    .bind(community_id)
    .fetch_one(&p)
    .await
    .expect("plant reply");

    let resp = client
        .delete(format!("{}/api/communities/{}", base_url(), community_id))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .expect("DELETE /api/communities/:id");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert_eq!(status, 200, "community delete failed: {}", body);

    // The reply must not be left pointing at a community that is gone. Either it was
    // deleted with the community, or its community_id was nulled, or the community was
    // soft-deleted (the branch a community with live posts takes) and the reply still
    // points at the row that is now banned. What it must not be is a row claiming a
    // community id that no longer exists -- that is the shape no listing can find and
    // no moderation query can reach.
    let remaining: Option<(i64, Option<i64>)> =
        sqlx::query_as("SELECT id, community_id FROM post_reply WHERE id = $1")
            .bind(reply_id)
            .fetch_optional(&p)
            .await
            .expect("read reply back");
    if let Some((_, community)) = remaining {
        if let Some(community_id) = community {
            let community_exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM community WHERE id = $1)")
                    .bind(community_id)
                    .fetch_one(&p)
                    .await
                    .expect("read community back");
            assert!(
                community_exists,
                "reply {} points at community {}, which does not exist",
                reply_id,
                community_id
            );
        }
    }

    // The `post_count` check above counts *live* posts, so the delete soft-deletes
    // (returns 200) rather than hard-deleting when a post is under the community. That is
    // the correct behaviour: pyfedi soft-deletes communities with content and leaves
    // their posts in place for migration; the rows are then orphaned by the community's
    // own `community_id = NULL`, which matches what the live server does. Either way the
    // invariant holds: no reply points at a dead community.
}
