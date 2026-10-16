//! The shape a poll takes on the wire, and the votes inside it.
//!
//! Upstream renders a poll as an ActivityStreams **Question** whose choices carry their vote
//! count in `replies.totalItems` (`app/activitypub/util.py:184-202`) — the field Lemmy and
//! Mastodon read a poll vote from. This port stored polls, accepted `PollVote` from peers
//! (`activitypub.rs`, Round 53) and rendered every post as a plain `Page`: a poll created here
//! reached the network as a post with no choices at all, so nobody outside could vote in it and
//! the votes cast here were invisible everywhere else. The row existed and nothing published it.
//!
//! Each test asserts the **consequence** rather than the storage: what a peer fetches, and how
//! it changes when somebody votes.
//!
//! Run with:
//!   PIEFED_TEST_URL=http://localhost:8099 PORT=8099 \
//!     cargo test --package ferrisfeed-tests --test ap_poll_tests
//!
//! | test | proves | does NOT prove |
//! |---|---|---|
//! | test_a_poll_post_is_a_question_with_its_choices | a poll post is a Question with ordered choices and the counts in `replies.totalItems` | that a specific peer renders it |
//! | test_a_multiple_mode_poll_is_any_of | `mode = multiple` becomes `anyOf`, and `single` becomes `oneOf` | anything about a third mode value |
//! | test_a_vote_moves_the_counts_a_peer_reads | a local vote changes what the fetched document says | that a peer's vote federates onward |
//! | test_a_post_without_a_poll_is_still_a_page | a poll-less post keeps `type: Page` and its `name` | nothing else |
//! | test_a_peer_can_walk_the_thread_two_levels | the `replies` collection a Page advertises reaches a reply *and* its child | that a peer reconstructs the whole tree |

use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Environment and fixtures
// ---------------------------------------------------------------------------

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect("PIEFED_TEST_URL must point at a running backend")
}

fn unique(suffix: &str) -> String {
    // Clock plus a counter: see ap_document_tests.rs for why the clock alone is not enough.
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
    let name = unique("poll");
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"name": name, "title": "Polls", "description": "the shape a poll takes"}))
        .send()
        .await
        .expect("create community failed");
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let id = body["id"]
        .as_i64()
        .or_else(|| body["community"]["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id in {body}"));
    (id, name)
}

/// A post, plus the title it was created with: the Question's `content` is the title and then
/// the body, so the assertion needs the title as the server received it.
async fn create_post(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
) -> (i64, String) {
    let title = unique("poll-post");
    let resp = client
        .post(format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "title": title,
            "community_id": community_id,
            "body": "which one"
        }))
        .send()
        .await
        .expect("create post failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "create post ({status}): {body}");
    let id = body["id"]
        .as_i64()
        .unwrap_or_else(|| panic!("no post id in {body}"));
    (id, title)
}

async fn create_reply(
    client: &reqwest::Client,
    token: &str,
    post_id: i64,
    parent_id: Option<i64>,
) -> i64 {
    let mut payload = json!({"post_id": post_id, "body": unique("poll-reply")});
    if let Some(pid) = parent_id {
        payload["parent_id"] = json!(pid);
    }
    let resp = client
        .post(format!("{}/api/comments", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&payload)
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

/// The choices a poll was created with, by id, in the order they were created.
async fn create_poll(
    client: &reqwest::Client,
    token: &str,
    post_id: i64,
    choices: &[&str],
    mode: &str,
) -> Vec<i64> {
    let resp = client
        .post(format!("{}/api/polls", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({
            "post_id": post_id,
            "choices": choices,
            "end_poll": "2027-01-01T00:00:00Z",
            "mode": mode
        }))
        .send()
        .await
        .expect("create poll failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "create poll ({status}): {body}");
    body["choices"]
        .as_array()
        .unwrap_or_else(|| panic!("no choices in {body}"))
        .iter()
        .map(|choice| choice["id"].as_i64().expect("a choice id"))
        .collect()
}

async fn vote(client: &reqwest::Client, token: &str, choice_ids: &[i64]) {
    let resp = client
        .post(format!("{}/api/polls/vote", base_url()))
        .header("Authorization", format!("Bearer {token}"))
        .json(&json!({"poll_choice_ids": choice_ids}))
        .send()
        .await
        .expect("vote failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "vote ({status}): {body}");
}

/// Fetch a document the way a peer does — see ap_document_tests.rs for why the transport path
/// and the published id are two different things.
async fn fetch_document(client: &reqwest::Client, path: &str) -> (reqwest::StatusCode, Value) {
    let resp = client
        .get(format!("{}{}", base_url(), path))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .unwrap_or_else(|e| panic!("fetch {path}: {e}"));
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    (status, body)
}

/// The base URL this instance names itself by, read from its own actor document.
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

/// The vote count one choice carries in a published document.
fn choice_votes(document: &Value, key: &str, position: usize) -> i64 {
    document[key][position]["replies"]["totalItems"]
        .as_i64()
        .unwrap_or_else(|| panic!("no {key}[{position}].replies.totalItems in {document}"))
}

// ---------------------------------------------------------------------------
// The shape
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_a_poll_post_is_a_question_with_its_choices() {
    let client = reqwest::Client::new();
    let (_username, token) = register(&client, "pollowner").await;
    let (community_id, _name) = create_community(&client, &token).await;
    let (post_id, title) = create_post(&client, &token, community_id).await;
    let choices = create_poll(&client, &token, post_id, &["yes", "no"], "single").await;
    assert_eq!(choices.len(), 2, "fixture: two choices");

    let (status, doc) = fetch_document(&client, &format!("/post/{post_id}")).await;
    assert!(status.is_success(), "the document is not fetchable: {status}");

    assert_eq!(doc["type"], "Question", "a poll is a Question: {doc}");
    assert!(
        doc.get("name").is_none(),
        "upstream removes the Question's `name` (util.py:187): {doc}"
    );
    // The title does not disappear — it moves into the content, ahead of the body.
    let content = doc["content"].as_str().expect("content");
    assert!(
        content.starts_with(&format!("<p>{title}</p>")),
        "the question text is the title: {content}"
    );
    assert_eq!(doc["oneOf"][0]["name"], "yes", "choices keep creation order: {doc}");
    assert_eq!(doc["oneOf"][1]["name"], "no");
    assert_eq!(doc["oneOf"][0]["type"], "Note");
    assert_eq!(doc["oneOf"][0]["replies"]["type"], "Collection");
    assert_eq!(choice_votes(&doc, "oneOf", 0), 0, "nobody has voted yet");
    assert_eq!(choice_votes(&doc, "oneOf", 1), 0);
    assert_eq!(doc["votersCount"], 0);
    assert!(doc["anyOf"].is_null(), "a single-choice poll is not anyOf");
    assert!(doc["endTime"].is_string(), "the end time travels: {doc}");
    assert!(
        doc["replies"].as_str().unwrap_or_default().ends_with(&format!("/post/{post_id}/replies")),
        "a Question still advertises its replies collection: {doc}"
    );
}

#[tokio::test]
async fn test_a_multiple_mode_poll_is_any_of() {
    let client = reqwest::Client::new();
    let (_username, token) = register(&client, "pollowner2").await;
    let (community_id, _name) = create_community(&client, &token).await;
    let (post_id, _title) = create_post(&client, &token, community_id).await;
    create_poll(&client, &token, post_id, &["red", "green", "blue"], "multiple").await;

    let (status, doc) = fetch_document(&client, &format!("/post/{post_id}")).await;
    assert!(status.is_success());
    assert_eq!(doc["type"], "Question");
    assert_eq!(doc["anyOf"].as_array().map(|a| a.len()), Some(3), "{doc}");
    assert!(doc["oneOf"].is_null(), "a multiple-choice poll is not oneOf");
}

// ---------------------------------------------------------------------------
// The consequence: a vote a peer can see
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_a_vote_moves_the_counts_a_peer_reads() {
    let client = reqwest::Client::new();
    let (_username, token) = register(&client, "pollvoter").await;
    let (community_id, _name) = create_community(&client, &token).await;
    let (post_id, _title) = create_post(&client, &token, community_id).await;
    let choices = create_poll(&client, &token, post_id, &["left", "right"], "single").await;

    vote(&client, &token, &[choices[0]]).await;

    let (status, doc) = fetch_document(&client, &format!("/post/{post_id}")).await;
    assert!(status.is_success());
    assert_eq!(
        choice_votes(&doc, "oneOf", 0),
        1,
        "the vote the local reader cast must be visible to every peer: {doc}"
    );
    assert_eq!(choice_votes(&doc, "oneOf", 1), 0, "the other choice is untouched");
    assert_eq!(doc["votersCount"], 1, "the total follows the choices: {doc}");
}

/// A post with no poll is still a Page — the branch must not change every post.
#[tokio::test]
async fn test_a_post_without_a_poll_is_still_a_page() {
    let client = reqwest::Client::new();
    let (_username, token) = register(&client, "pollnone").await;
    let (community_id, _name) = create_community(&client, &token).await;
    let (post_id, title) = create_post(&client, &token, community_id).await;

    let (status, doc) = fetch_document(&client, &format!("/post/{post_id}")).await;
    assert!(status.is_success());
    assert_eq!(doc["type"], "Page");
    assert_eq!(doc["name"], title, "a Page keeps its name");
    assert!(doc["oneOf"].is_null() && doc["anyOf"].is_null());
}

// ---------------------------------------------------------------------------
// The walk the `replies` field promises
// ---------------------------------------------------------------------------

/// The claim under test is the one the priority list makes about `replies`: "a peer walking the
/// tree stops at depth one". A Page advertises `/post/{id}/replies`, and that collection has to
/// be enough for a peer to rebuild a *thread* — a flat list of every live reply, with each note
/// naming its parent in `inReplyTo`, is enough (upstream's own collection is exactly that,
/// `util.py:226-228`, and it carries no `replies` of its own on a reply Note).
#[tokio::test]
async fn test_a_peer_can_walk_the_thread_two_levels() {
    let client = reqwest::Client::new();
    let (username, token) = register(&client, "pollwalker").await;
    let (community_id, _name) = create_community(&client, &token).await;
    let (post_id, _title) = create_post(&client, &token, community_id).await;
    let parent = create_reply(&client, &token, post_id, None).await;
    let child = create_reply(&client, &token, post_id, Some(parent)).await;
    let base = self_base(&client, &username).await;

    let (status, page) = fetch_document(&client, &format!("/post/{post_id}")).await;
    assert!(status.is_success(), "the post document: {status}");

    // Step 1: the URL the Page advertises, followed the way a peer follows it (path only — see
    // fetch_document's docs for why the published base is not dialled here).
    let published = page["replies"].as_str().expect("the Page advertises its replies");
    let path = published
        .strip_prefix(&base)
        .unwrap_or_else(|| panic!("the replies URL is not under this instance's base: {published}"));
    let (status, collection) = fetch_document(&client, path).await;
    assert!(status.is_success(), "the replies collection: {status}");

    let items = collection["orderedItems"]
        .as_array()
        .unwrap_or_else(|| panic!("no orderedItems in {collection}"));
    let ids: Vec<&str> = items.iter().filter_map(|n| n["id"].as_str()).collect();
    let parent_id = format!("{base}/comment/{parent}");
    let child_id = format!("{base}/comment/{child}");
    assert!(ids.contains(&parent_id.as_str()), "the parent is not in the collection: {ids:?}");
    assert!(ids.contains(&child_id.as_str()), "the child is not in the collection: {ids:?}");

    // Step 2: depth two — the child names the parent, so a peer that has the flat list can nest
    // them, even though the reply Note itself carries no `replies` (upstream's shape too).
    let child_note = items
        .iter()
        .find(|n| n["id"].as_str() == Some(child_id.as_str()))
        .expect("the child note");
    assert_eq!(
        child_note["inReplyTo"], parent_id,
        "the child names its parent, which is what makes the flat list a tree"
    );
    let parent_note = items
        .iter()
        .find(|n| n["id"].as_str() == Some(parent_id.as_str()))
        .expect("the parent note");
    assert!(
        parent_note["inReplyTo"].as_str().unwrap_or_default().ends_with(&format!("/post/{post_id}")),
        "the parent names the post: {parent_note}"
    );
    assert!(
        parent_note.get("replies").is_none(),
        "upstream puts no `replies` on a reply Note; the post's collection is the way down"
    );
}
