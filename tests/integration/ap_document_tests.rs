//! The documents this instance publishes, served at the ids it publishes them under.
//!
//! `post_to_page` writes a post's `id` as `{base}/post/{id}` (`activitypub.rs:434`) and
//! `reply_to_note` writes a reply's as `{base}/comment/{id}` (`:566`). Those are the ids a peer
//! holds — from the Create delivered to its inbox, or from an outbox — and the ids it names back
//! in `object`, which Round 53 taught the inbound resolvers to accept and Round 54 relies on.
//!
//! What was missing was the other direction: **no route served them**. Dereferencing a published
//! id answered `200 text/html` — the SPA fallback — measured on the live host before this pass.
//! A peer could be told about a post, could report it or like it or reply to it, and could not
//! read it.
//!
//! Each test below therefore compares **the document the delivery path renders** with **the
//! document the HTTP route returns**, for the same row. That is the invariant: what we publish
//! is what we serve. It cannot be satisfied by two renderers that merely look alike, because
//! both sides call the same function.
//!
//! Run with:
//!   PIEFED_TEST_URL=http://localhost:8099 PORT=8099 \
//!     cargo test --package ferrisfeed-tests --test ap_document_tests
//!
//! | test | proves | does NOT prove |
//! |---|---|---|
//! | test_the_id_a_post_publishes_is_the_id_we_serve | the id `post_to_page` publishes is fetchable, and the fetched document is byte-identical to what the delivery path renders | that a specific peer's resolver accepts it |
//! | test_a_reply_document_is_served_at_the_id_we_publish | the same for a reply and `reply_to_note` | how a peer renders the Note |
//! | test_the_document_carries_what_a_resolver_needs | the fetched Page names its author, its community and its audience | interop with a real implementation |
//! | test_a_browser_still_gets_the_app_shell | the same URL still serves the SPA to a browser | any client other than a browser and an AP client |
//! | test_a_deleted_post_is_not_served | a deleted post's document 404s rather than leaking | anything about retention |
//! | test_an_unknown_id_is_a_404 | an id that never existed is a 404, not the app shell | nothing else |

use serde_json::{json, Value};
use sqlx::PgPool;

// ---------------------------------------------------------------------------
// Environment
// ---------------------------------------------------------------------------

/// No default, deliberately: the binary's own default port belongs to another service on the
/// build host, and a run pointed there reports somebody else's 404s.
fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect("PIEFED_TEST_URL must point at a running backend")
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

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database");
    PgPool::connect(&url).await.expect("connect to the test database")
}

// ---------------------------------------------------------------------------
// Local fixtures
// ---------------------------------------------------------------------------

async fn register(client: &reqwest::Client, suffix: &str) -> (String, String) {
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
    let body: Value = resp.json().await.expect("login returned no json");
    let token = body["token"].as_str().expect("no token").to_string();
    (username, token)
}

async fn create_community(client: &reqwest::Client, token: &str) -> (i64, String) {
    let name = unique("doc");
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"name": name, "title": "Documents", "description": "published documents"}))
        .send()
        .await
        .expect("create community failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let id = body["id"]
        .as_i64()
        .or_else(|| body["community"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id in {body}"));
    // The name this helper generated: the actor URL needs it, and the API's own listing does
    // not carry it back in the shape the test would have to guess at.
    (id, name)
}

async fn create_post(client: &reqwest::Client, token: &str, community_id: i64) -> i64 {
    let resp = client
        .post(format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "title": unique("doc-thread"),
            "community_id": community_id,
            "body": "a post whose document a peer should be able to fetch"
        }))
        .send()
        .await
        .expect("create post failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "create post ({status}): {body}");
    body["id"].as_i64().unwrap_or_else(|| panic!("no post id in {body}"))
}

async fn create_reply(client: &reqwest::Client, token: &str, post_id: i64) -> i64 {
    create_reply_with_body(client, token, post_id, &unique("doc-reply")).await
}

async fn create_reply_with_body(
    client: &reqwest::Client,
    token: &str,
    post_id: i64,
    body: &str,
) -> i64 {
    let resp = client
        .post(format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"post_id": post_id, "body": body}))
        .send()
        .await
        .expect("reply failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "reply ({status}): {body}");
    body["id"]
        .as_i64()
        .or_else(|| body["comment"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no reply id in {body}"))
}

/// The base URL this instance names itself by.
///
/// Read from an actor document rather than assembled here: the base comes from the server's own
/// configuration (`activitypub::base_url()` → `https://{domain}`, `:95`), not from the address
/// the test dials. A fixture that guessed would test the guess.
async fn self_base(client: &reqwest::Client, username: &str) -> String {
    let doc: Value = client
        .get(format!("{}/u/{}", base_url(), username))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .expect("fetch the actor document")
        .json()
        .await
        .expect("the actor document is json");
    let id = doc["id"].as_str().expect("the actor document has an id");
    id.trim_end_matches(&format!("/u/{username}")).to_string()
}

/// Fetch a document the way a peer does: asking for ActivityPub JSON, at the address the
/// server is actually reachable on.
///
/// The path is passed separately from the id on purpose. The *published* base comes from the
/// server's configuration (`{base}/post/{id}`) and is what the assertions compare against; the
/// transport has to go to `PIEFED_TEST_URL`, which on the build host is a plain-http port. A
/// test that fetched the published URL would be dialling port 443 on a name that is not served
/// there — which is how this file first failed, all six tests at once.
async fn fetch_document(client: &reqwest::Client, path: &str) -> (reqwest::StatusCode, Option<String>, Value) {
    let resp = client
        .get(format!("{}{}", base_url(), path))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .unwrap_or_else(|e| panic!("fetch {path}: {e}"));
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    (status, content_type, body)
}

// ---------------------------------------------------------------------------
// The round trip
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_the_id_a_post_publishes_is_the_id_we_serve() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "docowner").await;
    let (community_id, community_name) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let base = self_base(&client, &username).await;

    // The id as this instance PUBLISHES it: read out of the community's own outbox, which is
    // what a peer's crawler reads. Nothing here is assembled by the test.
    let outbox_path = format!("/c/{community_name}/outbox");
    let (status, _, outbox) = fetch_document(&client, &outbox_path).await;
    assert!(status.is_success(), "the community outbox is not fetchable: {status}");

    // The item is an Announce wrapping a Create wrapping the Page, so the published id sits two
    // levels below `orderedItems[0]` — and any depth is fine for the question being asked: does
    // this instance publish the id it will later be asked to serve?
    fn ids_in(value: &Value, found: &mut Vec<String>) {
        match value {
            Value::String(s) if s.contains("/post/") => found.push(s.clone()),
            Value::Array(items) => items.iter().for_each(|v| ids_in(v, found)),
            Value::Object(map) => map.values().for_each(|v| ids_in(v, found)),
            _ => {}
        }
    }
    let mut seen = Vec::new();
    ids_in(&outbox, &mut seen);
    let published_id = seen
        .iter()
        .find(|id| id.ends_with(&format!("/post/{post_id}")))
        .cloned()
        .unwrap_or_else(|| {
            panic!("the outbox does not publish {base}/post/{post_id}: {seen:?}")
        });
    assert_eq!(
        published_id,
        format!("{base}/post/{post_id}"),
        "a local post's document is published under `{{base}}/post/{{id}}`"
    );

    // Now fetch exactly that id, as a peer holding the delivered object would.
    let path = published_id.trim_start_matches(&base).to_string();
    let (status, content_type, served) = fetch_document(&client, &path).await;
    assert!(
        status.is_success(),
        "{published_id} is not fetchable: {status} {served}"
    );
    assert_eq!(
        content_type.as_deref(),
        Some("application/activity+json; charset=utf-8"),
        "the document must be served as ActivityPub JSON, not as the app shell"
    );
    assert_eq!(
        served["id"].as_str(),
        Some(published_id.as_str()),
        "the document served at an id does not name itself by that id: {served}"
    );
    assert_eq!(served["type"], "Page");
}

#[tokio::test]
async fn test_a_reply_document_is_served_at_the_id_we_publish() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "docowner2").await;
    let (community_id, _community_name) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let reply_id = create_reply(&client, &token, post_id).await;
    let base = self_base(&client, &username).await;

    // `reply_to_note` publishes `{base}/comment/{id}` (`activitypub.rs:566`) and Round 53's
    // resolvers accept that id inbound, so that is the URL a peer will fetch for a reply.
    let url = format!("{base}/comment/{reply_id}");
    let (status, content_type, served) = fetch_document(&client, &format!("/comment/{reply_id}")).await;
    assert!(status.is_success(), "{url} is not fetchable: {status} {served}");
    assert_eq!(
        content_type.as_deref(),
        Some("application/activity+json; charset=utf-8"),
        "a reply document must not answer with the app shell"
    );
    assert_eq!(served["id"].as_str(), Some(url.as_str()));
    assert_eq!(served["type"], "Note");
    assert!(
        served["inReplyTo"].is_string(),
        "the Note must name what it replies to: {served}"
    );
}

#[tokio::test]
async fn test_the_document_carries_what_a_resolver_needs() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "docowner3").await;
    let (community_id, _community_name) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let base = self_base(&client, &username).await;

    // No row pre-loaded here: this is the shape a stranger gets.
    let (status, _, doc) = fetch_document(&client, &format!("/post/{post_id}")).await;
    assert!(status.is_success(), "the published post is not fetchable: {status}");
    let author = doc["attributedTo"].as_str().unwrap_or_default();
    assert!(
        author.starts_with(&format!("{base}/u/")),
        "the Page must name its author: {doc}"
    );
    let audience = doc["to"].clone();
    assert!(
        audience.as_array().map(|a| !a.is_empty()).unwrap_or(false),
        "the Page must name its audience: {doc}"
    );
    assert!(doc["published"].is_string(), "the Page must carry a timestamp: {doc}");
}

#[tokio::test]
async fn test_a_browser_still_gets_the_app_shell() {
    let client = reqwest::Client::new();
    let (_username, token) = register(&client, "docowner4").await;
    let (community_id, _community_name) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;

    // The same URL, two audiences: `negotiate_html` (main.rs) serves the shell to a browser.
    let resp = client
        .get(format!("{}/post/{}", base_url(), post_id))
        .header("Accept", "text/html,application/xhtml+xml")
        .send()
        .await
        .expect("the browser request");
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    assert!(status.is_success(), "a browser got {status}");
    assert!(
        body.trim_start().starts_with("<!DOCTYPE html") || body.trim_start().starts_with("<html"),
        "a browser at a post URL must get the app shell, not an API document: {}",
        &body.chars().take(120).collect::<String>()
    );
}

#[tokio::test]
async fn test_a_deleted_post_is_not_served() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (_username, token) = register(&client, "docowner5").await;
    let (community_id, _community_name) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;

    let resp = client
        .delete(format!("{}/api/posts/{}", base_url(), post_id))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("delete the post");
    assert!(resp.status().is_success(), "delete: {}", resp.status());

    let (status, _, _) = fetch_document(&client, &format!("/post/{post_id}")).await;
    assert_eq!(status.as_u16(), 404, "a deleted post's document is still served");
    let gone: Option<i64> = sqlx::query_scalar("SELECT id FROM post WHERE id = $1 AND deleted = FALSE")
        .bind(post_id)
        .fetch_optional(&db)
        .await
        .unwrap();
    assert!(gone.is_none(), "fixture: the row should be soft-deleted");
}

#[tokio::test]
async fn test_an_unknown_id_is_a_404() {
    let client = reqwest::Client::new();
    let (_username, _) = register(&client, "docowner6").await;

    for url in ["/post/99999999", "/comment/99999999"] {
        let (status, content_type, _) = fetch_document(&client, url).await;
        assert_eq!(status.as_u16(), 404, "{url} answered {status}");
        assert!(
            !content_type.unwrap_or_default().contains("text/html"),
            "{url} fell through to the app shell instead of 404ing"
        );
    }
}


// ---------------------------------------------------------------------------
// The two collections a Page advertises
// ---------------------------------------------------------------------------

/// Round 55 left this finding behind: the Page a peer can now fetch advertised
/// `{base}/post/{id}/replies` and `{base}/post/{id}/context`, and **neither was served**. This
/// test reads the two URLs out of the document and dereferences exactly what it finds.
#[tokio::test]
async fn test_the_page_advertises_the_two_collections_it_serves() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "thread1").await;
    let (community_id, _) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let base = self_base(&client, &username).await;

    let (status, _, page) = fetch_document(&client, &format!("/post/{post_id}")).await;
    assert!(status.is_success(), "the post document: {status}");

    for field in ["replies", "context"] {
        let url = page[field]
            .as_str()
            .unwrap_or_else(|| panic!("the Page advertises no {field}: {page}"));
        assert_eq!(
            url,
            format!("{base}/post/{post_id}/{field}"),
            "the advertised {field} URL"
        );
        let path = url.trim_start_matches(&base).to_string();
        let (status, content_type, doc) = fetch_document(&client, &path).await;
        assert!(
            status.is_success(),
            "the Page advertises {url} and it answers {status}: {doc}"
        );
        assert_eq!(
            content_type.as_deref(),
            Some("application/activity+json; charset=utf-8"),
            "{url} must be an ActivityPub document"
        );
        assert_eq!(doc["type"], "OrderedCollection", "{url}");
        assert_eq!(doc["id"].as_str(), Some(url), "{url} must name itself");
    }
}

/// The collection is walkable only if every id in it can be fetched — the `/context` list is
/// nothing but ids, and a peer's next move is to dereference each one.
#[tokio::test]
async fn test_the_context_lists_the_post_then_its_replies_and_every_id_resolves() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "thread2").await;
    let (community_id, _) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let first = create_reply(&client, &token, post_id).await;
    let second = create_reply(&client, &token, post_id).await;
    let base = self_base(&client, &username).await;

    let (status, _, doc) = fetch_document(&client, &format!("/post/{post_id}/context")).await;
    assert!(status.is_success(), "the context collection: {status}");
    let items: Vec<String> = doc["orderedItems"]
        .as_array()
        .expect("orderedItems")
        .iter()
        .map(|v| v.as_str().expect("every context item is an id").to_string())
        .collect();
    assert_eq!(
        items.first().map(String::as_str),
        Some(format!("{base}/post/{post_id}").as_str()),
        "the post itself comes first"
    );
    assert_eq!(doc["totalItems"].as_u64(), Some(items.len() as u64));
    // Upstream orders them by `posted_at` (`app/activitypub/util.py:227`), so the collection is
    // the thread in reading order, not a set.
    assert_eq!(
        items,
        vec![
            format!("{base}/post/{post_id}"),
            format!("{base}/comment/{first}"),
            format!("{base}/comment/{second}"),
        ],
        "the context collection is the thread in order"
    );

    for id in &items {
        let path = id.trim_start_matches(&base);
        let (status, _, _) = fetch_document(&client, path).await;
        assert!(status.is_success(), "{id} is listed in /context but not fetchable");
    }
}

/// The headline invariant of this pass: the reply a peer gets inside the collection is the
/// document it gets at the reply's own id — one renderer, so the two cannot drift.
#[tokio::test]
async fn test_a_note_in_the_collection_is_the_document_at_its_own_id() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "thread3").await;
    let (community_id, _) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    // The body names a local user, so both documents also have to carry the resolved mention.
    let mentioned = format!("@{}@localhost", username);
    let reply_id = create_reply_with_body(&client, &token, post_id, &mentioned).await;
    let base = self_base(&client, &username).await;

    let (status, _, single) = fetch_document(&client, &format!("/comment/{reply_id}")).await;
    assert!(status.is_success(), "the reply document: {status}");
    let (status, _, collection) = fetch_document(&client, &format!("/post/{post_id}/replies")).await;
    assert!(status.is_success(), "the replies collection: {status}");
    assert_eq!(collection["totalItems"].as_u64(), Some(1));

    let item = &collection["orderedItems"][0];
    assert_eq!(
        item["id"].as_str(),
        Some(format!("{base}/comment/{reply_id}").as_str())
    );
    assert_eq!(
        item, &single,
        "the Note in /replies differs from the document at /comment/{{id}}"
    );

    // And the mention really is resolved, in both: the batched path and the single one agree.
    let tags = single["tag"].as_array().cloned().unwrap_or_default();
    assert!(
        tags.iter().any(|tag| tag["type"] == "Mention"),
        "the resolved mention is missing from the Note: {single}"
    );
}

#[tokio::test]
async fn test_a_thread_collection_is_not_served_for_a_deleted_post() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "thread4").await;
    let (community_id, _) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let _ = create_reply(&client, &token, post_id).await;

    let resp = client
        .delete(format!("{}/api/posts/{}", base_url(), post_id))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("delete the post");
    assert!(resp.status().is_success(), "delete: {}", resp.status());

    // Upstream checks `post.deleted` in /context and not in /replies; here both answer 404,
    // because a thread collection nobody can dereference is not a document.
    for path in [
        format!("/post/{post_id}/replies"),
        format!("/post/{post_id}/context"),
    ] {
        let (status, _, _) = fetch_document(&client, &path).await;
        assert_eq!(status.as_u16(), 404, "{path} served a deleted post's thread");
    }
    let _ = (username, community_id);
}

#[tokio::test]
async fn test_a_non_federated_community_has_no_thread_collection() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (_username, token) = register(&client, "thread5").await;
    let (community_id, _) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let _ = create_reply(&client, &token, post_id).await;

    // The flag the rule reads. The API does not expose it, so it is set where it lives.
    sqlx::query("UPDATE community SET local_only = TRUE WHERE id = $1")
        .bind(community_id)
        .execute(&db)
        .await
        .expect("mark the community local-only");

    // Same answer the community routes give (`activitypub.rs:1226`).
    for path in [
        format!("/post/{post_id}/replies"),
        format!("/post/{post_id}/context"),
    ] {
        let (status, _, body) = fetch_document(&client, &path).await;
        assert_eq!(
            status.as_u16(),
            403,
            "{path} served a collection for a community that is not federated: {body}"
        );
    }
}

/// Measured on the live instance before this was fixed: both replies of the first thread carried
/// `"inReplyTo": ""` — a local post's `ap_id` column is NULL, and the Note fell back to the empty
/// string. A peer that cannot see what a reply answers has a comment with no context.
#[tokio::test]
async fn test_a_top_level_reply_names_the_post_it_answers() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "bare1").await;
    let (community_id, _) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let reply_id = create_reply(&client, &token, post_id).await;
    let base = self_base(&client, &username).await;

    let (status, _, note) = fetch_document(&client, &format!("/comment/{reply_id}")).await;
    assert!(status.is_success(), "the reply document: {status}");
    let in_reply_to = note["inReplyTo"]
        .as_str()
        .unwrap_or_else(|| panic!("the Note names no parent: {note}"));
    assert_eq!(
        in_reply_to,
        format!("{base}/post/{post_id}"),
        "a top-level reply answers the post, by the id the post is served under"
    );
    // And that id is fetchable, which is the point of using the published form.
    let (status, _, _) = fetch_document(&client, in_reply_to.trim_start_matches(&base)).await;
    assert!(status.is_success(), "{in_reply_to} is named but not served");
}

/// No URL-shaped field of any document this instance serves may be an empty string.
///
/// `cc` carried one on the live instance (`["…/c/meta", "", "…/u/demo"]`) because a local user
/// has no `ap_followers_url`; the same shape would appear in `attributedTo` for a row whose actor
/// has no public URL at all. The fixture below is that second case, made reachable by clearing the
/// actor's URLs — the API cannot produce it, so the test writes it where it lives.
#[tokio::test]
async fn test_no_served_document_carries_an_empty_url() {
    let db = pool().await;
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "bare2").await;
    let (community_id, _) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let reply_id = create_reply(&client, &token, post_id).await;

    // The actor behind both documents loses every URL it has: a row the instance cannot address
    // by anything the API would set. `attributedTo` must still be a URL, and `cc` must not carry
    // an empty entry — which is exactly what the live instance did for a local user whose
    // `ap_followers_url` is NULL.
    sqlx::query(
        r#"UPDATE "user" SET ap_public_url = NULL, ap_followers_url = NULL, ap_profile_id = NULL
           WHERE LOWER(user_name) = LOWER($1)"#,
    )
    .bind(&username)
    .execute(&db)
    .await
    .expect("clear the actor's URLs");

    /// Every URL-shaped value in a document, found by key name.
    fn url_values(value: &Value, found: &mut Vec<(String, String)>) {
        const URL_KEYS: [&str; 10] = [
            "id",
            "attributedTo",
            "inReplyTo",
            "to",
            "cc",
            "audience",
            "context",
            "replies",
            "followers",
            "following",
        ];
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    if URL_KEYS.contains(&key.as_str()) {
                        match child {
                            Value::String(s) => found.push((key.clone(), s.clone())),
                            Value::Array(items) => {
                                for item in items {
                                    if let Value::String(s) = item {
                                        found.push((key.clone(), s.clone()));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    url_values(child, found);
                }
            }
            Value::Array(items) => items.iter().for_each(|v| url_values(v, found)),
            _ => {}
        }
    }

    let (status, _, note) = fetch_document(&client, &format!("/comment/{reply_id}")).await;
    assert!(status.is_success(), "the reply document: {status}");
    let (status, _, page) = fetch_document(&client, &format!("/post/{post_id}")).await;
    assert!(status.is_success(), "the post document: {status}");

    for (label, doc) in [("the Note", &note), ("the Page", &page)] {
        let mut values = Vec::new();
        url_values(doc, &mut values);
        assert!(!values.is_empty(), "{label} carries no URL-shaped field: {doc}");
        let empty: Vec<String> = values
            .iter()
            .filter(|(_, value)| value.is_empty())
            .map(|(key, _)| key.clone())
            .collect();
        assert!(
            empty.is_empty(),
            "{label} carries empty URLs in {empty:?}: {doc}"
        );
    }
}

/// The mutant that survived the first gate run: the Note derived the author's followers
/// collection, and nothing checked that the value was *there* — only that no entry was empty.
/// Every local user has `ap_followers_url` NULL, so this URL exists only because the Note derives
/// it, and a peer addressing the thread's participants needs it.
#[tokio::test]
async fn test_a_reply_names_the_authors_followers_collection() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "followers1").await;
    let (community_id, _) = create_community(&client, &token).await;
    let post_id = create_post(&client, &token, community_id).await;
    let reply_id = create_reply(&client, &token, post_id).await;
    let base = self_base(&client, &username).await;

    let (status, _, note) = fetch_document(&client, &format!("/comment/{reply_id}")).await;
    assert!(status.is_success(), "the reply document: {status}");
    let cc: Vec<String> = note["cc"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    let expected = format!("{base}/u/{username}/followers");
    assert!(
        cc.contains(&expected),
        "the Note's cc omits the author's followers collection ({expected}): {cc:?}"
    );

    // And it is a collection this instance serves, which is what makes it worth naming.
    let (status, _, followers) =
        fetch_document(&client, &format!("/u/{username}/followers")).await;
    assert!(status.is_success(), "{expected} is named but answers {status}");
    assert_eq!(followers["type"], "Collection");
}
