//! Post hashtags: a write path that had no reader.
//!
//! `POST /api/tags` could create a tag and attach it to a post, `tag` and
//! `post_tag` were in the schema with indexes, and `/api/hashtags/trending` and
//! the search surface both queried them — but no post view on either surface
//! exposed a post's tags, and post creation could not accept one at all. So a tag
//! was invisible the moment it was applied, and the only way to tag a post was a
//! second request per tag.
//!
//! The community's `default_hashtag` was in the same state from the other side: it
//! was stored, exposed on both community views, and (since the write path was
//! added) settable, while nothing composed a post with it — upstream's
//! `form.tags.data = community.default_hashtag` had nothing here to attach to.

use reqwest;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").unwrap_or_else(|_| {
        panic!(
            "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
             PIEFED_TEST_URL=http://localhost:8099"
        )
    })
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

async fn register_and_get_token(client: &reqwest::Client, suffix: &str) -> (String, String) {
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
    assert!(
        resp.status().is_success(),
        "register returned {}: {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let resp = client
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": username, "password": password}))
        .send()
        .await
        .expect("login failed");
    let body: Value = resp.json().await.expect("login returned no json");
    let token = body["token"]
        .as_str()
        .unwrap_or_else(|| panic!("no token in {body}"))
        .to_string();
    (username, token)
}

/// A community, optionally with the default hashtag applied through the edit
/// endpoint — the route that sets it, so the test uses the same door a moderator
/// would.
async fn create_community(
    client: &reqwest::Client,
    token: &str,
    default_hashtag: Option<&str>,
) -> (i64, String) {
    let name = unique("posttag");
    let body = json!({"name": name, "title": "Tag test", "description": "tags"});
    let resp = client
        .post(format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&body)
        .send()
        .await
        .expect("create community failed");
    let status = resp.status();
    let created: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(
        status.is_success(),
        "create community ({status}): {created}"
    );
    let id = created["community"]["id"]
        .as_i64()
        .or_else(|| created["id"].as_i64())
        .unwrap_or_else(|| panic!("no community id in {created}"));

    if let Some(tag) = default_hashtag {
        let resp = client
            .post(format!("{}/api/communities/{}", base_url(), id))
            .header("Authorization", format!("Bearer {}", token))
            .json(&json!({"default_hashtag": tag}))
            .send()
            .await
            .expect("set default_hashtag failed");
        let status = resp.status();
        assert!(status.is_success(), "set default_hashtag ({status})");
    }
    (id, name)
}

async fn create_post(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
    tags: Option<Vec<&str>>,
) -> Value {
    let mut body = json!({"title": unique("tagged"), "community_id": community_id});
    if let Some(tags) = tags {
        body["tags"] = json!(tags);
    }
    let resp = client
        .post(format!("{}/api/posts", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&body)
        .send()
        .await
        .expect("create post failed");
    let status = resp.status();
    let created: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "create post ({status}): {created}");
    created
}

async fn core_post(client: &reqwest::Client, id: i64) -> Value {
    let body: Value = client
        .get(format!("{}/api/posts/{}", base_url(), id))
        .send()
        .await
        .expect("post read failed")
        .json()
        .await
        .expect("post read returned no json");
    body.get("post").cloned().unwrap_or(body)
}

async fn alpha_post(client: &reqwest::Client, id: i64) -> Value {
    let resp = client
        .get(format!("{}/api/alpha/post?id={}", base_url(), id))
        .send()
        .await
        .expect("alpha post read failed");
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "alpha post read ({status}): {body}");
    // `post_view` *is* the post object on the alpha surface — unlike the community
    // view, which nests its object under `community`.
    body["post_view"].clone()
}

fn tags_of(v: &Value) -> Vec<String> {
    v["tags"]
        .as_array()
        .unwrap_or_else(|| panic!("no tags array in {v}"))
        .iter()
        .map(|t| t.as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn a_post_carries_the_tags_it_was_created_with() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "posttagger").await;
    let (cid, _name) = create_community(&client, &token, None).await;

    // Created with the sloppy spellings a user actually types.
    let created = create_post(&client, &token, cid, Some(vec!["Photo", "#wildlife"])).await;
    let id = created["id"].as_i64().expect("no post id");

    assert_eq!(
        tags_of(&created),
        vec!["photo".to_string(), "wildlife".to_string()],
        "the response to the create must carry the tags it just stored: {created}"
    );

    // And they are readable afterwards, on both surfaces: the point of the slice
    // is that a tag stops being invisible the moment it is applied.
    let core = core_post(&client, id).await;
    assert_eq!(
        tags_of(&core),
        vec!["photo".to_string(), "wildlife".to_string()],
        "a post's tags must survive the round trip: {core}"
    );
    let alpha = alpha_post(&client, id).await;
    assert_eq!(tags_of(&alpha), tags_of(&core), "both surfaces: {alpha}");
}

/// A post's object as a remote instance receives it. There is no route serving a
/// post's ActivityStreams object on its own — `/post/{id}` is the client — so it
/// travels in the community outbox and in delivery; the outbox is the readable
/// one, so it is what this asserts on.
///
/// The claim is narrow and worth stating: the `tag` array is the *only* place the
/// delivery path mentions hashtags, so an empty one means a Mastodon- or
/// Lemmy-side reader never learns the post was tagged, however well the local tag
/// round-trips through the API.
#[tokio::test]
async fn a_tagged_post_federates_its_hashtags() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "fedtag").await;
    let (cid, name) = create_community(&client, &token, None).await;

    let created = create_post(&client, &token, cid, Some(vec!["photography"])).await;
    let title = created["title"].as_str().expect("no title").to_string();

    let resp = client
        .get(format!("{}/c/{}/outbox", base_url(), name))
        .header("Accept", "application/activity+json")
        .send()
        .await
        .expect("outbox fetch failed");
    let status = resp.status();
    let outbox: Value = resp.json().await.unwrap_or(Value::Null);
    assert!(status.is_success(), "outbox ({status}): {outbox}");

    let page = find_page(&outbox, &title)
        .unwrap_or_else(|| panic!("no ActivityStreams Page for {title} in the outbox: {outbox}"));
    let tags = page["tag"]
        .as_array()
        .unwrap_or_else(|| panic!("no tag array on the post's object: {page}"));
    assert!(
        tags.iter()
            .any(|t| t["type"] == "Hashtag" && t["name"] == "#photography"),
        "the post's hashtag must be in its federated `tag` array: {page}"
    );
}

/// The first object of type Page whose name matches, wherever it sits in the
/// payload — an outbox can wrap its objects in activities.
fn find_page<'a>(v: &'a Value, title: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => {
            if map.get("type") == Some(&json!("Page")) && map.get("name") == Some(&json!(title)) {
                return Some(v);
            }
            map.values().find_map(|child| find_page(child, title))
        }
        Value::Array(items) => items.iter().find_map(|child| find_page(child, title)),
        _ => None,
    }
}

#[tokio::test]
async fn a_community_default_hashtag_applies_to_posts_that_bring_none() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "defaulthash").await;
    let (cid, _name) = create_community(&client, &token, Some("Photography")).await;

    let created = create_post(&client, &token, cid, None).await;
    let id = created["id"].as_i64().expect("no post id");

    assert_eq!(
        tags_of(&created),
        vec!["photography".to_string()],
        "a post with no tags of its own takes the community's default hashtag — \
         the consumer `default_hashtag` was stored for: {created}"
    );
    assert_eq!(
        tags_of(&core_post(&client, id).await),
        vec!["photography".to_string()]
    );
    assert_eq!(
        tags_of(&alpha_post(&client, id).await),
        vec!["photography".to_string()]
    );
}

#[tokio::test]
async fn a_posts_own_tags_win_over_the_default() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "owntags").await;
    let (cid, _name) = create_community(&client, &token, Some("photography")).await;

    // Upstream pre-fills the compose box with the default and lets the author
    // replace it; the replacement is what must be stored, not both, and not the
    // default instead.
    let created = create_post(&client, &token, cid, Some(vec!["film"])).await;
    assert_eq!(
        tags_of(&created),
        vec!["film".to_string()],
        "the author's own tag replaces the pre-filled default rather than joining \
         it: {created}"
    );
}

/// The tag listing is the listing with one more filter — and says so in its shape.
///
/// This endpoint used to select seven columns of its own (`TagPostItem`: id,
/// title, url, body, score, reply_count, created_at), so a post fetched from a tag
/// page had no community, no author, no rendered body and no hashtags. Nothing
/// consumed it, so nothing failed — but a client rendering a tag page would have
/// had to invent a second card, and the second card is where the drift starts.
/// It now returns the same `PostResponse` every other listing returns, and this
/// test is what keeps it that way: every field the client renders must match the
/// canonical read of the same post.
#[tokio::test]
async fn a_tag_page_describes_a_post_the_way_every_other_listing_does() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "tagshape").await;
    let (cid, _name) = create_community(&client, &token, None).await;

    let tag = unique("shape");
    let created = create_post(&client, &token, cid, Some(vec![tag.as_str()])).await;
    let id = created["id"].as_i64().expect("no post id");

    let listed: Value = client
        .get(format!("{}/api/tags/{}/posts", base_url(), tag))
        .send()
        .await
        .expect("tag listing failed")
        .json()
        .await
        .expect("tag listing returned no json");
    let items = listed["posts"]
        .as_array()
        .unwrap_or_else(|| panic!("no posts array in {listed}"));
    let item = items
        .iter()
        .find(|p| p["id"].as_i64() == Some(id))
        .unwrap_or_else(|| panic!("the tagged post is not on its own tag page: {listed}"));

    let canonical = core_post(&client, id).await;
    for field in [
        "title",
        "community_name",
        "author_username",
        "body_html",
        "score",
        "comments_enabled",
        "nsfw",
        "nsfl",
        "sticky",
        "deleted",
        "from_bot",
        "type",
    ] {
        assert_eq!(
            item.get(field),
            canonical.get(field),
            "the tag page and `/api/posts/{{id}}` disagree about `{field}` — the \
             client renders one card for both, so a field that is only in one of \
             them is a field that is missing from a page: {item}"
        );
    }
    assert_eq!(
        item["tags"], canonical["tags"],
        "a post's hashtags belong on its own tag page too: {item}"
    );
}

/// A tag's page filters the listing; it does not replace the filters.
///
/// The count used to be taken from a different query than the page (`total` came
/// from a join that did not exclude deleted posts, while the page's query did), so
/// the page advertised rows it could not show. This asserts the two agree on
/// something they disagreed on: a deleted post is on neither.
#[tokio::test]
async fn a_tag_page_does_not_promise_posts_it_will_not_show() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "tagcount").await;
    let (cid, _name) = create_community(&client, &token, None).await;

    let tag = unique("count");
    let kept = create_post(&client, &token, cid, Some(vec![tag.as_str()])).await;
    let doomed = create_post(&client, &token, cid, Some(vec![tag.as_str()])).await;
    let doomed_id = doomed["id"].as_i64().expect("no post id");

    let deleted = client
        .delete(format!("{}/api/posts/{}", base_url(), doomed_id))
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .expect("delete failed");
    assert!(
        deleted.status().is_success(),
        "delete returned {}",
        deleted.status()
    );

    let listed: Value = client
        .get(format!(
            "{}/api/tags/{}/posts?per_page=100",
            base_url(),
            tag
        ))
        .send()
        .await
        .expect("tag listing failed")
        .json()
        .await
        .expect("tag listing returned no json");
    let items = listed["posts"].as_array().expect("no posts array");

    assert!(
        !items.iter().any(|p| p["id"].as_i64() == Some(doomed_id)),
        "a deleted post is not on the page: {listed}"
    );
    assert_eq!(
        listed["total"].as_i64(),
        Some(items.len() as i64),
        "`total` counts exactly what the page shows — it used to count deleted \
         posts too, so it promised rows that could not appear: {listed}"
    );
    assert!(
        items.iter().any(|p| p["id"] == kept["id"]),
        "and the post that was not deleted is still there: {listed}"
    );
}
