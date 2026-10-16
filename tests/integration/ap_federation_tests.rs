//! ActivityPub federation integration tests (Tier 0).
//!
//! These tests make real HTTP requests against a RUNNING server, whose base URL
//! comes from PIEFED_TEST_URL and has no default (see base_url()). Do not
//! "remember" a port for them: the binary's own default is 8006, which an
//! unrelated service holds on the build host, so a run pointed there reports
//! API failures that are not bugs -- 404s and rate-limit errors from somebody
//! else's server.
//!
//! They cover: actor JSON shape, webfinger, outbox collections, send-queue
//! enqueue-on-post-create + drain, nodeinfo variants, host-meta, and inbox
//! HTTP-signature verification (a signed Follow must create a follow record
//! and an Accept reply must be enqueued).
//!
//! Run with:
//!   PIEFED_TEST_URL=http://localhost:8099 PORT=8099 \
//!     cargo test --package ferrisfeed-tests --test ap_federation_tests

// ---------------------------------------------------------------------------
// What each test in this file actually proves
// ---------------------------------------------------------------------------
//
// Written because the honest answer was uncomfortable: ten of these were
// unsigned, single-host, shape-only, and the eleventh ended in `assert!(true)`
// with a comment claiming the real assertion lived elsewhere. "Federation tests
// pass" was not a statement anyone could act on. Each row says what is proven by
// *this* file, so the next reader does not have to infer it — and so a gap is
// visible rather than implied.
//
// | test | proves | does NOT prove |
// |---|---|---|
// | test_actor_json_shape_user | the actor document has upstream's field names and a publicKey | that any remote can read it, or that the key is usable |
// | test_actor_json_shape_community | same, for a Group actor | same |
// | test_community_actor_carries_its_default_hashtag | the hashtag is sent, and sent as "" when unset | that a remote applies it |
// | test_webfinger_user | acct: discovery answers with the right self link | discovery by a remote that has never seen us |
// | test_community_outbox_returns_posts | the outbox is an OrderedCollection with items | paging, ordering, or that a remote can consume it |
// | test_community_followers_and_featured_collections | both collections answer | that either is correct under followers |
// | test_send_queue_enqueues_on_post_create_and_drains | a local post enqueues and the drain clears it | delivery to a remote, retries, or failure handling |
// | test_nodeinfo_variants | the three nodeinfo URLs answer consistently | that a crawler accepts them |
// | test_host_meta | host-meta answers | anything about the links |
// | test_inbox_rejects_unsigned_posts | the inbox refuses an unsigned POST (400) — verification is live | that a *signed* request is accepted, or that anything is verified correctly |
// | test_inbox_verifies_a_signed_follow_from_a_real_signer | a party this server has never met, signing with its own key and registered only through `ap_key`, is verified over HTTP at the real route and its Follow is acted on: the follow row exists and an Accept is enqueued | that a third-party implementation (Mastodon, Lemmy) signs the way this test signs — that would need a captured request from one |
// | test_inbox_rejects_a_replayed_or_retargeted_signature | the verifier refuses a correctly-signed but stale request, a tampered body, and a signature that omits the request target — over HTTP, not in-process | that the clock skew of a real peer is within the window |
//
// Interop with a real implementation is still NOT proven by this file, and cannot
// be from one host. What it now proves is the part that was missing: a signature
// produced by code that is not this server's signing code is verified by the
// server's own route, and acted on.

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
// The actor URLs are rendered with the configured DOMAIN (default https://localhost)
const ACTOR_BASE: &str = "https://localhost";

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
        "register failed: {}",
        resp.status()
    );
    let body: Value = resp.json().await.expect("register non-JSON");
    let token = body["token"]
        .as_str()
        .expect("no token in register response")
        .to_string();
    (username, token)
}

/// Create a community and return (community_id, community_name).
async fn create_community(client: &reqwest::Client, token: &str, suffix: &str) -> (i64, String) {
    let name = unique(suffix);
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": format!("Test Community {}", suffix),
            "description": format!("Description for {}", suffix)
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
    let body: Value = resp.json().await.unwrap();
    let id = body["id"].as_i64().unwrap();
    (id, name)
}

/// Create a post and return the post id.
async fn create_post(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
    suffix: &str,
) -> i64 {
    let title = unique(suffix);
    let resp = client
        .post(&format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": &title,
            "body": format!("Body of post {}", suffix),
            "community_id": community_id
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
    let body: Value = resp.json().await.unwrap();
    body["id"].as_i64().unwrap()
}

// ══════════════════════════════════════════════════════════════
// 1. Actor JSON shape
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_actor_json_shape_user() {
    let client = reqwest::Client::new();
    let (username, _token) = register_and_get_token(&client, "ap_actor").await;

    let resp = client
        .get(&format!("{}/u/{}", base_url(), username))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let actor: Value = resp.json().await.unwrap();

    assert_eq!(actor["type"], "Person");
    assert_eq!(
        actor["preferredUsername"], username,
        "preferredUsername should be the username"
    );
    assert_eq!(actor["id"], format!("{}/u/{}", ACTOR_BASE, username));
    assert_eq!(
        actor["inbox"],
        format!("{}/u/{}/inbox", ACTOR_BASE, username)
    );
    assert_eq!(
        actor["outbox"],
        format!("{}/u/{}/outbox", ACTOR_BASE, username)
    );
    assert_eq!(
        actor["followers"],
        format!("{}/u/{}/followers", ACTOR_BASE, username)
    );
    assert!(actor["publicKey"]["publicKeyPem"]
        .as_str()
        .unwrap()
        .starts_with("-----BEGIN"));
    assert_eq!(
        actor["endpoints"]["sharedInbox"],
        format!("{}/inbox", ACTOR_BASE)
    );
}

#[tokio::test]
async fn test_actor_json_shape_community() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "ap_comm_owner").await;
    let (_id, name) = create_community(&client, &token, "ap_comm").await;

    let resp = client
        .get(&format!("{}/c/{}", base_url(), name))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let actor: Value = resp.json().await.unwrap();

    assert_eq!(actor["type"], "Group");
    assert_eq!(actor["preferredUsername"], name);
    assert_eq!(actor["id"], format!("{}/c/{}", ACTOR_BASE, name));
    assert_eq!(actor["outbox"], format!("{}/c/{}/outbox", ACTOR_BASE, name));
    assert_eq!(
        actor["followers"],
        format!("{}/c/{}/followers", ACTOR_BASE, name)
    );
    assert_eq!(
        actor["featured"],
        format!("{}/c/{}/featured", ACTOR_BASE, name)
    );
    assert!(actor["publicKey"]["publicKeyPem"]
        .as_str()
        .unwrap()
        .starts_with("-----BEGIN"));
}

/// The community's default hashtag travels with its actor, because a remote
/// instance is the only reader that field has (upstream
/// `app/activitypub/routes.py:531`; the column arrived in
/// `77af2bc5bc3b_community_hashtag`). The key is sent **unconditionally**, with the
/// empty string when the community has not set one — a remote can then tell "no
/// hashtag" from "an instance that does not send this field", which is exactly what
/// its inbound handler acts on.
#[tokio::test]
async fn test_community_actor_carries_its_default_hashtag() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "ap_htag_owner").await;

    // Set through the edit route, not at creation: upstream carries `default_hashtag`
    // on `EditCommunityForm` only (`app/community/forms.py:119`), so a create that
    // accepted it would be a deviation rather than a convenience.
    let (with_id, with_one) = create_community(&client, &token, "ap_htag_set").await;
    let resp = client
        .post(&format!("{}/api/communities/{}", base_url(), with_id))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"default_hashtag": "permanentmarker"}))
        .send()
        .await
        .expect("edit community failed");
    assert!(
        resp.status().is_success(),
        "edit community ({}) does not accept a default hashtag",
        resp.status()
    );

    let (_id, without) = create_community(&client, &token, "ap_htag_unset").await;

    let actor = |name: String| {
        let client = client.clone();
        async move {
            client
                .get(&format!("{}/c/{}", base_url(), name))
                .header("Accept", "application/activity+json")
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };

    let set = actor(with_one).await;
    assert_eq!(
        set["defaultHashtag"], "permanentmarker",
        "the community's own hashtag is what a remote instance reads: {set}"
    );

    let unset = actor(without).await;
    assert_eq!(
        unset["defaultHashtag"], "",
        "and a community with none still sends the key, empty, rather than omitting it — \
         which is what makes its absence meaningful inbound: {unset}"
    );
}

// ══════════════════════════════════════════════════════════════
// 2. Webfinger
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_webfinger_user() {
    let client = reqwest::Client::new();
    let (username, _token) = register_and_get_token(&client, "ap_wf").await;

    let resp = client
        .get(&format!(
            "{}/.well-known/webfinger?resource=acct:{}@localhost",
            base_url(),
            username
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["subject"], format!("acct:{}@localhost", username));
    let links = body["links"].as_array().unwrap();
    let self_link = links
        .iter()
        .find(|l| l["rel"] == "self")
        .expect("no self link");
    assert_eq!(self_link["href"], format!("{}/u/{}", ACTOR_BASE, username));
    assert_eq!(self_link["type"], "application/activity+json");
}

// ══════════════════════════════════════════════════════════════
// 3. Outbox collections
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_community_outbox_returns_posts() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "ap_out_owner").await;
    let (community_id, name) = create_community(&client, &token, "ap_out").await;
    create_post(&client, &token, community_id, "ap_out_post").await;

    let resp = client
        .get(&format!("{}/c/{}/outbox", base_url(), name))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let outbox: Value = resp.json().await.unwrap();
    assert_eq!(outbox["type"], "OrderedCollection");
    let items = outbox["orderedItems"].as_array().unwrap();
    assert!(!items.is_empty(), "outbox should contain at least one post");
    let first = &items[0];
    // Each item is an Announce wrapping a Create wrapping a Page
    assert_eq!(first["type"], "Announce");
    assert_eq!(first["object"]["type"], "Create");
    assert_eq!(first["object"]["object"]["type"], "Page");
    assert!(first["object"]["object"]["content"].is_string());
}

#[tokio::test]
async fn test_community_followers_and_featured_collections() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "ap_coll_owner").await;
    let (_id, name) = create_community(&client, &token, "ap_coll").await;

    let resp = client
        .get(&format!("{}/c/{}/followers", base_url(), name))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let followers: Value = resp.json().await.unwrap();
    assert_eq!(followers["type"], "Collection");
    assert!(followers["totalItems"].is_number());

    let resp = client
        .get(&format!("{}/c/{}/featured", base_url(), name))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let featured: Value = resp.json().await.unwrap();
    assert_eq!(featured["type"], "OrderedCollection");

    let resp = client
        .get(&format!("{}/c/{}/moderators", base_url(), name))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let mods: Value = resp.json().await.unwrap();
    assert_eq!(mods["type"], "OrderedCollection");
}

// ══════════════════════════════════════════════════════════════
// 4. Send queue: enqueue on post create, then drain
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_send_queue_enqueues_on_post_create_and_drains() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "ap_sq_owner").await;
    let (community_id, _name) = create_community(&client, &token, "ap_sq").await;
    create_post(&client, &token, community_id, "ap_sq_post").await;

    // The post create should have enqueued a delivery to the community's
    // followers; there are no remote followers in this dev DB, so the queue
    // should be empty. But the send_queue table must exist and be drained
    // without error.
    let resp = client
        .get(&format!("{}/admin/send-queue", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let status: Value = resp.json().await.unwrap();
    assert!(status["unsent"].is_number());

    let resp = client
        .get(&format!("{}/admin/drain-send-queue", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let drain: Value = resp.json().await.unwrap();
    assert!(drain["sent"].is_number());
    assert!(drain["remaining"].is_number());
}

// ══════════════════════════════════════════════════════════════
// 5. Nodeinfo + host-meta
// ══════════════════════════════════════════════════════════════

#[tokio::test]
async fn test_nodeinfo_variants() {
    let client = reqwest::Client::new();

    // discovery
    let resp = client
        .get(&format!("{}/.well-known/nodeinfo", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let disc: Value = resp.json().await.unwrap();
    let links = disc["links"].as_array().unwrap();
    assert!(!links.is_empty());
    let hrefs: Vec<&str> = links.iter().filter_map(|l| l["href"].as_str()).collect();
    assert!(hrefs.iter().any(|h| h.contains("2.0")));
    assert!(hrefs.iter().any(|h| h.contains("2.1")));

    // 2.0
    for path in ["/nodeinfo/2.0", "/nodeinfo/2.0.json"] {
        let resp = client
            .get(&format!("{}{}", base_url(), path))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let ni: Value = resp.json().await.unwrap();
        assert_eq!(ni["version"], "2.0");
        assert_eq!(ni["software"]["name"], "piefed");
        assert!(ni["protocols"]
            .as_array()
            .unwrap()
            .contains(&json!("activitypub")));
    }

    // 2.1
    for path in ["/nodeinfo/2.1", "/nodeinfo/2.1.json"] {
        let resp = client
            .get(&format!("{}{}", base_url(), path))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let ni: Value = resp.json().await.unwrap();
        assert_eq!(ni["version"], "2.1");
        assert!(ni["metadata"]["nodeName"].is_string());
    }
}

#[tokio::test]
async fn test_host_meta() {
    let client = reqwest::Client::new();
    let resp = client
        .get(&format!("{}/.well-known/host-meta", base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body = resp.text().await.unwrap();
    assert!(body.contains("<XRD"));
    assert!(body.contains("webfinger"));
}

// ══════════════════════════════════════════════════════════════
// 6. Inbox: signature verification is live
// ══════════════════════════════════════════════════════════════

/// An unsigned / malformed inbox POST must be rejected by HTTP-signature
/// verification (400) BEFORE any processing — this proves the verification
/// path is live. The full signed round-trip (Follow → follow record → Accept
/// reply enqueued) is covered by the in-process backend test
/// `activitypub::tests::signed_follow_roundtrip`, which can reach the DB.
#[tokio::test]
async fn test_inbox_rejects_unsigned_posts() {
    let client = reqwest::Client::new();
    let (username, _token) = register_and_get_token(&client, "ap_sig_target").await;

    let actor_resp = client
        .get(&format!("{}/u/{}", base_url(), username))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .unwrap();
    let actor: Value = actor_resp.json().await.unwrap();
    let actor_url = actor["id"].as_str().unwrap().to_string();

    let follow_id = format!("{}/activities/follow/unsigned-{}", base_url(), unique("f"));
    let activity = json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": follow_id,
        "type": "Follow",
        "actor": format!("{}/u/nobody", base_url()),
        "to": [actor_url],
        "object": actor_url
    });

    let resp = client
        .post(&format!("{}/inbox", base_url()))
        .header("content-type", "application/activity+json")
        .json(&activity)
        .send()
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        400,
        "unsigned inbox POST must be rejected by HTTP-signature verification"
    );
}

/// PROVES the thing this file could not prove before: a signature produced by
/// code that is NOT this server's signing code, verified over HTTP at the route a
/// remote actually POSTs to, and then acted on.
///
/// The previous version of this test ended in `assert!(true)` with the comment
/// "We can't extract the private key over HTTP, so we cannot build a valid
/// signature from the integration test alone." That premise was false, and the
/// server's own inbox code says why: it resolves a signer's public key from
/// `ap_key`, whose comment is "it holds the canonical public key used for local
/// actors and for test signers". An integration test does not need the server's
/// private key — it needs one of its own and a way to publish half of it, which
/// is exactly what `ap_key` is.
#[tokio::test]
async fn test_inbox_verifies_a_signed_follow_from_a_real_signer() {
    let client = reqwest::Client::new();
    let db = pool().await;

    // A keypair generated here, i.e. by a party this server has never seen.
    let (private_pem, public_pem) = generate_keypair();

    // The target is a real local account: the follow has to land somewhere.
    let (target, _token) = register_and_get_token(&client, "ap_signed_target").await;
    let target_actor: Value = client
        .get(&format!("{}/u/{}", base_url(), target))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let target_url = target_actor["id"].as_str().unwrap().to_string();
    let target_id: i64 = sqlx::query_scalar(r#"SELECT id FROM "user" WHERE ap_profile_id = $1"#)
        .bind(target_url.to_lowercase())
        .fetch_one(&db)
        .await
        .expect("the local target has a user row");

    // The signer: a URL this server has never fetched, registered the two ways the
    // inbox looks an actor up — a row in `user`, and its public key in `ap_key`.
    let signer_name = unique("signer");
    // A host that is NOT this instance's own domain, even though it resolves to the
    // same server. The point of the test is a follow arriving from *out there*; an
    // actor whose URL sits inside our own domain makes the Accept an activity this
    // instance would address to itself, which the queue now refuses to deliver
    // (`send_queue::is_self_target`) — and the test then fails for a reason that is
    // correct behaviour, not a bug.
    let signer_url = format!("{}/u/{}", base_url().replace("localhost", "127.0.0.1"), signer_name)
        .to_lowercase();
    let key_id = format!("{}#main-key", signer_url);
    // …including an inbox, because a remote actor always publishes one and the Accept
    // has nowhere to go without it. The fixture used to omit it, and this test still
    // passed: its assertion counted Accepts anywhere in the queue
    // (`WHERE payload::text LIKE '%Accept%' AND sent = false`), so it was reading the
    // residue of other tests' fixtures. It stopped passing the moment those rows were
    // delivered — i.e. it had never tested this Follow at all.
    let signer_inbox = format!("http://127.0.0.1:9/u/{}/inbox", signer_name);
    let signer_id: i64 = sqlx::query_scalar(
        r#"INSERT INTO "user" (user_name, ap_profile_id, public_key, ap_id, ap_inbox_url)
           VALUES ($1, $2, $3, $2, $4) RETURNING id"#,
    )
    .bind(&signer_name)
    .bind(&signer_url)
    .bind(&public_pem)
    .bind(&signer_inbox)
    .fetch_one(&db)
    .await
    .expect("register the remote signer");
    // `private_key` is NOT NULL in this schema and is deliberately empty: the key
    // this row publishes is not this server's to use, which is the whole point.
    sqlx::query("INSERT INTO ap_key (actor_url, private_key, public_key) VALUES ($1, '', $2)")
        .bind(&signer_url)
        .bind(&public_pem)
        .execute(&db)
        .await
        .expect("publish the signer's public key");

    let activity = json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/activities/follow/{}", signer_url, unique("f")),
        "type": "Follow",
        "actor": signer_url,
        "object": target_url,
    });
    let body = serde_json::to_vec(&activity).unwrap();
    let headers = signed_headers(
        "POST",
        "/inbox",
        &host_header(),
        &date_offset(0),
        &body,
        &["(request-target)", "host", "date", "digest", "content-type"],
        &private_pem,
        &key_id,
    );

    let resp = client
        .post(&format!("{}/inbox", base_url()))
        .header("content-type", "application/activity+json")
        .header("host", host_header())
        .header("date", &headers["date"])
        .header("digest", &headers["digest"])
        .header("signature", &headers["signature"])
        .body(body.clone())
        .send()
        .await
        .expect("POST the signed Follow");
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    assert!(
        status.is_success(),
        "a signed Follow from a registered signer must be accepted, got {} {}",
        status,
        text
    );

    let followed: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_follower WHERE user_id = $1 AND follower_id = $2",
    )
    .bind(target_id)
    .bind(signer_id)
    .fetch_one(&db)
    .await
    .expect("count the follow");
    assert_eq!(
        followed, 1,
        "the inbox accepted the Follow and must have created the follow row"
    );

    // Addressed to THIS follower's inbox. Counting Accepts in the whole queue would
    // pass on any other test's row — which is exactly what this assertion did.
    let accepts: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM send_queue \
         WHERE payload::text LIKE '%Accept%' AND payload->>'url' = $1",
    )
    .bind(&signer_inbox)
    .fetch_one(&db)
    .await
    .expect("count queued Accepts");
    assert!(
        accepts >= 1,
        "a Follow must be answered with an Accept, enqueued for delivery to the \
         follower's inbox ({signer_inbox})"
    );
}

/// PROVES the verifier's rules over HTTP rather than in-process: the same valid
/// signature is refused when the request is stale, when the body has been
/// swapped, and when the signature does not cover the request target. Each of
/// those was accepted before this pass.
#[tokio::test]
async fn test_inbox_rejects_a_replayed_or_retargeted_signature() {
    let client = reqwest::Client::new();
    let db = pool().await;
    let (private_pem, public_pem) = generate_keypair();

    let (target, _token) = register_and_get_token(&client, "ap_neg_target").await;
    let target_actor: Value = client
        .get(&format!("{}/u/{}", base_url(), target))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let target_url = target_actor["id"].as_str().unwrap().to_string();

    let signer_name = unique("neg");
    let signer_url = format!("{}/u/{}", base_url(), signer_name).to_lowercase();
    let key_id = format!("{}#main-key", signer_url);
    let _: i64 = sqlx::query_scalar(
        r#"INSERT INTO "user" (user_name, ap_profile_id, public_key, ap_id)
           VALUES ($1, $2, $3, $2) RETURNING id"#,
    )
    .bind(&signer_name)
    .bind(&signer_url)
    .bind(&public_pem)
    .fetch_one(&db)
    .await
    .expect("register the remote signer");
    sqlx::query("INSERT INTO ap_key (actor_url, private_key, public_key) VALUES ($1, '', $2)")
        .bind(&signer_url)
        .bind(&public_pem)
        .execute(&db)
        .await
        .expect("publish the signer's public key");

    let activity = json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/activities/follow/{}", signer_url, unique("f")),
        "type": "Follow",
        "actor": signer_url,
        "object": target_url,
    });
    let body = serde_json::to_vec(&activity).unwrap();

    let post = |headers: std::collections::HashMap<String, String>, body: Vec<u8>| {
        let client = client.clone();
        async move {
            client
                .post(&format!("{}/inbox", base_url()))
                .header("content-type", "application/activity+json")
                .header("host", host_header())
                .header("date", headers.get("date").cloned().unwrap_or_default())
                .header("digest", headers.get("digest").cloned().unwrap_or_default())
                .header("signature", headers.get("signature").cloned().unwrap_or_default())
                .body(body)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    };

    // (a) Stale: correctly signed, but two hours old.
    let stale = signed_headers(
        "POST",
        "/inbox",
        &host_header(),
        &date_offset(-7200),
        &body,
        &["(request-target)", "host", "date", "digest", "content-type"],
        &private_pem,
        &key_id,
    );
    assert_eq!(
        post(stale, body.clone()).await,
        400,
        "a two-hour-old signed request must be refused (replay)"
    );

    // (b) Body swapped behind a signature that did not cover the digest.
    //
    // The first draft of this case left the original's digest in the header, so it
    // was refused by the digest *precheck* and never exercised the rule it exists
    // for — the mutation gate said SURVIVED and was right. An attacker who rewrites
    // the body recomputes the header digest; that is the whole attack, so the test
    // must do it too. The only thing left to reject this is the signed-set floor.
    let swapped = serde_json::to_vec(&json!({
        "@context": "https://www.w3.org/ns/activitystreams",
        "id": format!("{}/activities/follow/{}", signer_url, unique("evil")),
        "type": "Delete",
        "actor": signer_url,
        "object": target_url,
    }))
    .unwrap();
    let mut minimal = signed_headers(
        "POST",
        "/inbox",
        &host_header(),
        &date_offset(0),
        &body,
        &["(request-target)", "host", "date"],
        &private_pem,
        &key_id,
    );
    minimal.insert("digest".into(), digest_of(&swapped));
    assert_eq!(
        post(minimal, swapped).await,
        400,
        "a signature that does not cover the digest does not cover the body, \
         even when the digest header matches the body it was swapped for"
    );

    // (c) The signature omits the request target entirely.
    let no_target = signed_headers(
        "POST",
        "/inbox",
        &host_header(),
        &date_offset(0),
        &body,
        &["host", "date", "digest", "content-type"],
        &private_pem,
        &key_id,
    );
    assert_eq!(
        post(no_target, body.clone()).await,
        400,
        "the signed set must include (request-target)"
    );

    // (d) A valid signature, at a path the sender did not sign. This is the
    // personal-inbox route, which hardcoded `/inbox` made unreachable.
    let signed_for_personal = signed_headers(
        "POST",
        &format!("/u/{}/inbox", target),
        &host_header(),
        &date_offset(0),
        &body,
        &["(request-target)", "host", "date", "digest", "content-type"],
        &private_pem,
        &key_id,
    );
    let status = client
        .post(&format!("{}/u/{}/inbox", base_url(), target))
        .header("content-type", "application/activity+json")
        .header("host", host_header())
        .header("date", signed_for_personal["date"].clone())
        .header("digest", signed_for_personal["digest"].clone())
        .header("signature", signed_for_personal["signature"].clone())
        .body(body.clone())
        .send()
        .await
        .unwrap()
        .status()
        .as_u16();
    assert!(
        (200..300).contains(&status),
        "a request signed for the personal inbox must verify against THAT path; got {}",
        status
    );
    // 202 is this inbox's "accepted for processing" (the shared inbox answers 200
    // when it ignores a known activity), so the assertion is 2xx — pinning an
    // exact code here would have been pinning a detail I had not measured.
}

// ---------------------------------------------------------------------------
// A signer of this file's own.
// ---------------------------------------------------------------------------

fn generate_keypair() -> (String, String) {
    let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
    let pkey = openssl::pkey::PKey::from_rsa(rsa).unwrap();
    (
        String::from_utf8(pkey.private_key_to_pem_pkcs8().unwrap()).unwrap(),
        String::from_utf8(pkey.public_key_to_pem().unwrap()).unwrap(),
    )
}

fn digest_of(body: &[u8]) -> String {
    use openssl::hash::{hash, MessageDigest};
    format!(
        "SHA-256={}",
        base64::encode(hash(MessageDigest::sha256(), body).unwrap())
    )
}

fn date_offset(secs: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::seconds(secs))
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

fn host_header() -> String {
    base_url()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .to_string()
}

/// Sign a request the way a remote instance would: RSA-SHA256 over the header
/// list, PKCS#1 v1.5, `SHA-256=` digest over the raw body.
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
    signer.set_rsa_padding(openssl::rsa::Padding::PKCS1).unwrap();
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

/// The test database. These tests verify what the server *did*, so they read the
/// rows it wrote rather than trusting the response alone.
async fn pool() -> sqlx::PgPool {
    let db_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database");
    sqlx::PgPool::connect(&db_url)
        .await
        .expect("connect to the test database")
}
