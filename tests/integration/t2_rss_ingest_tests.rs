//! Community RSS feed ingestion.
//!
//! The rules these pin are the ones that make ingestion safe to point at
//! somebody else's feed: the first fetch records GUIDs without posting (so an
//! archive does not flood the community), a GUID is posted exactly once, a
//! failing feed backs off and eventually stops, and the posts it does create are
//! attributed to the feed bot and marked as bot posts.
//!
//! The feed is served by a fixture HTTP server on an ephemeral port, so the
//! transport, the conditional request and the parsing are all real. `fixture`
//! serves a scripted list of responses in order and records the request headers,
//! which is what the ETag / If-None-Match tests read.

use reqwest;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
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

async fn pool() -> sqlx::PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
    sqlx::PgPool::connect(&url).await.expect("db connect")
}

async fn register_login(client: &reqwest::Client, suffix: &str) -> (i64, String) {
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
    let user_id = body["user_id"].as_i64().expect("no user_id");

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

async fn create_community(client: &reqwest::Client, token: &str) -> i64 {
    let name = unique("rssc");
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"name": &name, "title": &name, "description": "rss test"}))
        .send()
        .await
        .expect("create community failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("create community non-JSON");
    assert_eq!(status, 200, "create community failed: {}", body);
    body["id"].as_i64().expect("no community id")
}

async fn make_admin(pool: &sqlx::PgPool, user_id: i64) {
    sqlx::query(
        "INSERT INTO role (name) SELECT 'admin' WHERE NOT EXISTS (SELECT 1 FROM role WHERE name = 'admin')",
    )
    .execute(pool)
    .await
    .expect("ensure admin role");
    sqlx::query(
        "INSERT INTO user_role (user_id, role_id) SELECT $1, id FROM role WHERE name = 'admin' ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .execute(pool)
    .await
    .expect("grant admin role");
}

/// A registered user with the admin role — the sweep is an admin action.
async fn an_admin(client: &reqwest::Client, pool: &sqlx::PgPool, suffix: &str) -> String {
    let (id, token) = register_login(client, suffix).await;
    make_admin(pool, id).await;
    token
}

async fn add_feed(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
    url: &str,
    flair_id: Option<i64>,
) -> Value {
    let resp = client
        .post(&format!(
            "{}/api/communities/{}/rss-feeds",
            base_url(),
            community_id
        ))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": unique("feed"),
            "url": url,
            "check_frequency": 60,
            "flair_id": flair_id,
        }))
        .send()
        .await
        .expect("add feed failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("add feed non-JSON");
    assert_eq!(status, 200, "add feed failed: {}", body);
    body
}

async fn run_ingest(client: &reqwest::Client, admin_token: &str, feed_id: i64) -> Value {
    // Scoped to one feed: the sweep is global, so two tests calling it at once
    // would each consume the other's feed and the counts would race.
    let resp = client
        .post(&format!(
            "{}/api/admin/rss/run?feed_id={}",
            base_url(),
            feed_id
        ))
        .header("Authorization", format!("Bearer {}", admin_token))
        .json(&json!({}))
        .send()
        .await
        .expect("rss run failed");
    let status = resp.status();
    let body: Value = resp.json().await.expect("rss run non-JSON");
    assert_eq!(status, 200, "rss run failed: {}", body);
    body
}

// ---------------------------------------------------------------------------
// Fixture HTTP server
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn reply(status: u16, body: String) -> Reply {
    Reply {
        status,
        headers: vec![("Content-Type".into(), "application/rss+xml".into())],
        body,
    }
}

impl Reply {
    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

struct Fixture {
    url: String,
    /// Request headers, in order — what the conditional-request test reads.
    seen: Arc<Mutex<Vec<HashMap<String, String>>>>,
}

impl Fixture {
    fn requests(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
    fn header_of(&self, index: usize, name: &str) -> Option<String> {
        self.seen
            .lock()
            .unwrap()
            .get(index)
            .and_then(|h| h.get(&name.to_lowercase()).cloned())
    }
}

/// Serve `replies` in order (the last one repeats), recording every request's
/// headers. Raw HTTP/1.1 on a thread: no extra dependency, and it lets each
/// response carry exactly the status and headers a test needs.
fn fixture(replies: Vec<Reply>) -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let port = listener.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<HashMap<String, String>>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_in_thread = seen.clone();

    std::thread::spawn(move || {
        let mut index = 0usize;
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());

            // Request line, then headers until the blank line.
            let mut headers = HashMap::new();
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            loop {
                let mut raw = String::new();
                if reader.read_line(&mut raw).unwrap_or(0) == 0 {
                    break;
                }
                let trimmed = raw.trim_end();
                if trimmed.is_empty() {
                    break;
                }
                if let Some((name, value)) = trimmed.split_once(':') {
                    headers.insert(name.trim().to_lowercase(), value.trim().to_string());
                }
            }
            seen_in_thread.lock().unwrap().push(headers);

            let chosen = replies
                .get(index)
                .or_else(|| replies.last())
                .expect("fixture needs at least one reply")
                .clone();
            index += 1;

            let mut response = format!(
                "HTTP/1.1 {} {}\r\n",
                chosen.status,
                if chosen.status == 200 { "OK" } else { "Error" }
            );
            for (name, value) in &chosen.headers {
                response.push_str(&format!("{}: {}\r\n", name, value));
            }
            response.push_str(&format!(
                "Content-Length: {}\r\nConnection: close\r\n\r\n",
                chosen.body.len()
            ));
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(chosen.body.as_bytes());
            let _ = stream.flush();
        }
    });

    Fixture {
        url: format!("http://127.0.0.1:{}/feed.xml", port),
        seen,
    }
}

/// Build an RSS 2.0 document. Items are `(guid, title, link, description)`.
///
/// The description goes in CDATA (so it can carry HTML), but the text fields
/// are escaped: a feed link with a bare `&` in its query string is not
/// well-formed XML, and a real feed escapes it. Getting that wrong here made
/// the fixture an invalid document and the parser rightly refused it — which is
/// how the failure path got exercised by accident first.
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn rss(items: &[(&str, &str, &str, &str)]) -> String {
    let entries: String = items
        .iter()
        .map(|(guid, title, link, description)| {
            format!(
                "<item><guid isPermaLink=\"false\">{}</guid><title>{}</title>\
                 <link>{}</link><description><![CDATA[{}]]></description>\
                 <pubDate>Tue, 14 Oct 2026 08:00:00 GMT</pubDate></item>",
                xml_escape(guid),
                xml_escape(title),
                xml_escape(link),
                description
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel>\
         <title>Fixture</title><link>http://example.com</link>\
         <description>fixture</description>{}</channel></rss>",
        entries
    )
}

/// Make a feed due again. A healthy check sets `next_check` to now plus the
/// feed's frequency, so an immediate second run would rightly skip it — a test
/// that wants a second pass has to move the clock, not the code.
async fn make_due(pool: &sqlx::PgPool, feed_id: i64) {
    sqlx::query("UPDATE rss_feed SET next_check = NOW() - interval '1 second' WHERE id = $1")
        .bind(feed_id)
        .execute(pool)
        .await
        .expect("make due");
}

async fn counts(pool: &sqlx::PgPool, feed_id: i64) -> (i64, i64) {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM rss_feed_item WHERE feed_id = $1")
        .bind(feed_id)
        .fetch_one(pool)
        .await
        .expect("count items");
    let posted: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM rss_feed_item WHERE feed_id = $1 AND post_id IS NOT NULL",
    )
    .bind(feed_id)
    .fetch_one(pool)
    .await
    .expect("count posted");
    (total, posted)
}

async fn feed_state(pool: &sqlx::PgPool, feed_id: i64) -> (i32, Option<String>, Option<i64>) {
    sqlx::query_as::<_, (i32, Option<String>, Option<i64>)>(
        "SELECT error_count, etag, flair_id FROM rss_feed WHERE id = $1",
    )
    .bind(feed_id)
    .fetch_one(pool)
    .await
    .expect("feed state")
}

// ---------------------------------------------------------------------------
// The first fetch records, it does not post
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_first_fetch_records_guids_without_creating_posts() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rssfirst").await;
    let cid = create_community(&client, &token).await;
    let server = fixture(vec![reply(
        200,
        rss(&[
            ("g-1", "One", "http://example.com/1", "first"),
            ("g-2", "Two", "http://example.com/2", "second"),
        ]),
    )]);
    let feed = add_feed(&client, &token, cid, &server.url, None).await;
    let feed_id = feed["id"].as_i64().unwrap();

    let pool = pool().await;
    let admin_token = an_admin(&client, &pool, "rssadmin1").await;
    run_ingest(&client, &admin_token, feed_id).await;

    let (total, posted) = counts(&pool, feed_id).await;
    assert_eq!(total, 2, "both GUIDs should be recorded");
    assert_eq!(
        posted, 0,
        "the first fetch of a feed must not create posts — otherwise pointing \
         a community at an archive with 300 entries floods it"
    );

    let posts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM post WHERE community_id = $1")
        .bind(cid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(posts, 0, "no posts on the first fetch");

    let scheduled: bool =
        sqlx::query_scalar("SELECT next_check > NOW() FROM rss_feed WHERE id = $1")
            .bind(feed_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        scheduled,
        "a healthy check schedules the next one instead of leaving the feed due \
         — otherwise the sweep would re-fetch every feed on every tick"
    );
}

// ---------------------------------------------------------------------------
// Later fetches post what is new, once
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_item_appearing_after_the_first_fetch_becomes_one_post() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rssnew").await;
    let cid = create_community(&client, &token).await;

    let first = rss(&[("g-1", "One", "http://example.com/1", "first")]);
    let second = rss(&[
        ("g-1", "One", "http://example.com/1", "first"),
        (
            "g-2",
            "Two",
            "http://example.com/2?utm_source=newsletter&id=7",
            "<p>Hello</p><p>world</p>",
        ),
    ]);
    let server = fixture(vec![reply(200, first.clone()), reply(200, second)]);
    let feed = add_feed(&client, &token, cid, &server.url, None).await;
    let feed_id = feed["id"].as_i64().unwrap();

    let pool = pool().await;
    let admin_token = an_admin(&client, &pool, "rssadmin2").await;
    let first_run = run_ingest(&client, &admin_token, feed_id).await; // records g-1, posts nothing
    make_due(&pool, feed_id).await;
    let second_run = run_ingest(&client, &admin_token, feed_id).await; // sees g-2, posts it

    let (total, posted) = counts(&pool, feed_id).await;
    assert_eq!(
        total, 2,
        "first run: {} / second run: {}",
        first_run, second_run
    );
    assert_eq!(
        posted, 1,
        "only the new item becomes a post — first: {} second: {}",
        first_run, second_run
    );

    let (title, url, body, post_type, flair_id, from_bot, author): (
        String,
        Option<String>,
        Option<String>,
        String,
        Option<i64>,
        bool,
        String,
    ) = sqlx::query_as(
        r#"
        SELECT p.title, p.url, p.body, p.type, p.flair_id, p.from_bot, u.user_name
        FROM post p JOIN "user" u ON u.id = p.user_id
        WHERE p.community_id = $1
        "#,
    )
    .bind(cid)
    .fetch_one(&pool)
    .await
    .expect("the new item should have become a post");

    assert_eq!(title, "Two");
    assert_eq!(
        url.as_deref(),
        Some("http://example.com/2?id=7"),
        "tracking parameters should be stripped from the link"
    );
    assert_eq!(
        body.as_deref(),
        Some("Hello\n\nworld"),
        "the description is converted to text, and two paragraphs do not run \
         together — upstream's BeautifulSoup get_text() would produce `Helloworld`"
    );
    assert_eq!(post_type, "link", "feed items are link posts");
    assert_eq!(
        author, "feed_bot",
        "feed posts are authored by the feed bot"
    );
    assert!(
        from_bot,
        "the feed bot is a bot, so its posts must be marked from_bot — that is \
         what the viewer's ignore_bots setting filters on"
    );
    assert_eq!(flair_id, None, "no flair was configured on this feed");
}

#[tokio::test]
async fn a_known_guid_is_never_posted_twice() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rssdup").await;
    let cid = create_community(&client, &token).await;

    let with_one = rss(&[("g-1", "One", "http://example.com/1", "first")]);
    let with_two = rss(&[
        ("g-1", "One", "http://example.com/1", "first"),
        ("g-2", "Two", "http://example.com/2", "second"),
    ]);
    // The third response has a *different* ETag but the same items: the client
    // side dedupe has to hold even when the server says "changed".
    let server = fixture(vec![
        reply(200, with_one).with_header("ETag", "\"v1\""),
        reply(200, with_two.clone()).with_header("ETag", "\"v2\""),
        reply(200, with_two).with_header("ETag", "\"v3\""),
    ]);
    let feed = add_feed(&client, &token, cid, &server.url, None).await;
    let feed_id = feed["id"].as_i64().unwrap();

    let pool = pool().await;
    let admin_token = an_admin(&client, &pool, "rssadmin3").await;
    run_ingest(&client, &admin_token, feed_id).await;
    make_due(&pool, feed_id).await;
    run_ingest(&client, &admin_token, feed_id).await;
    make_due(&pool, feed_id).await;
    run_ingest(&client, &admin_token, feed_id).await;

    let (total, posted) = counts(&pool, feed_id).await;
    assert_eq!(total, 2, "two distinct GUIDs");
    assert_eq!(posted, 1, "g-2 must not be posted a second time");
}

// ---------------------------------------------------------------------------
// Conditional requests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_unchanged_etag_sends_the_next_request_conditionally() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rssetag").await;
    let cid = create_community(&client, &token).await;

    let payload = rss(&[("g-1", "One", "http://example.com/1", "first")]);
    let server = fixture(vec![
        reply(200, payload.clone()).with_header("ETag", "\"abc123\""),
        reply(200, payload).with_header("ETag", "\"abc123\""),
    ]);
    let feed = add_feed(&client, &token, cid, &server.url, None).await;
    let feed_id = feed["id"].as_i64().unwrap();

    let pool = pool().await;
    let admin_token = an_admin(&client, &pool, "rssadmin4").await;
    run_ingest(&client, &admin_token, feed_id).await;
    assert_eq!(
        feed_state(&pool, feed_id).await.1.as_deref(),
        Some("\"abc123\""),
        "the ETag is stored as the server sent it, quotes included — that is          what has to come back in If-None-Match"
    );

    make_due(&pool, feed_id).await;
    run_ingest(&client, &admin_token, feed_id).await;
    assert!(
        server.requests() >= 2,
        "the second run should have fetched again (next_check was in the past)"
    );
    assert_eq!(
        server.header_of(1, "if-none-match").as_deref(),
        Some("\"abc123\""),
        "the stored ETag must be sent as If-None-Match: pyfedi handles a 304 \
         but never sent the header that earns one, so that branch was dead"
    );
}

#[tokio::test]
async fn a_304_is_a_success_and_clears_the_error_count() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rss304").await;
    let cid = create_community(&client, &token).await;

    let payload = rss(&[("g-1", "One", "http://example.com/1", "first")]);
    let mut not_modified = reply(304, String::new());
    not_modified.headers.clear();
    let server = fixture(vec![
        reply(200, payload).with_header("ETag", "\"abc123\""),
        not_modified,
    ]);
    let feed = add_feed(&client, &token, cid, &server.url, None).await;
    let feed_id = feed["id"].as_i64().unwrap();

    let pool = pool().await;
    let admin_token = an_admin(&client, &pool, "rssadmin5").await;
    sqlx::query("UPDATE rss_feed SET error_count = 4 WHERE id = $1")
        .bind(feed_id)
        .execute(&pool)
        .await
        .unwrap();

    run_ingest(&client, &admin_token, feed_id).await;
    make_due(&pool, feed_id).await;
    run_ingest(&client, &admin_token, feed_id).await;

    let (error_count, _, _) = feed_state(&pool, feed_id).await;
    assert_eq!(error_count, 0, "a 304 is a healthy check");
}

// ---------------------------------------------------------------------------
// Failure handling
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_failing_feed_counts_the_error_and_backs_off() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rssfail").await;
    let cid = create_community(&client, &token).await;
    let server = fixture(vec![reply(500, "boom".to_string())]);
    let feed = add_feed(&client, &token, cid, &server.url, None).await;
    let feed_id = feed["id"].as_i64().unwrap();

    let pool = pool().await;
    let admin_token = an_admin(&client, &pool, "rssadmin6").await;
    let summary = run_ingest(&client, &admin_token, feed_id).await;

    let (error_count, _, _) = feed_state(&pool, feed_id).await;
    assert_eq!(error_count, 1, "a 5xx is an error for this feed");

    let last_error_set: bool =
        sqlx::query_scalar("SELECT last_error IS NOT NULL FROM rss_feed WHERE id = $1")
            .bind(feed_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(last_error_set, "last_error should be stamped");

    let due_again: bool =
        sqlx::query_scalar("SELECT next_check > NOW() FROM rss_feed WHERE id = $1")
            .bind(feed_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        due_again,
        "a failure schedules the next check instead of retrying immediately"
    );
    assert!(
        summary["feeds_failed"].as_u64().unwrap_or(0) >= 1
            || summary["feeds_ok"].as_u64().unwrap_or(0) == 0
            || summary["errors"]
                .as_array()
                .map(|a| !a.is_empty())
                .unwrap_or(false),
        "the summary should report the failure: {}",
        summary
    );
}

#[tokio::test]
async fn a_feed_that_has_failed_thirty_times_is_left_alone() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rssdead").await;
    let cid = create_community(&client, &token).await;
    // Never served: if the sweep tried, the fetch would fail and count up.
    let server = fixture(vec![reply(200, rss(&[]))]);
    let feed = add_feed(&client, &token, cid, &server.url, None).await;
    let feed_id = feed["id"].as_i64().unwrap();

    let pool = pool().await;
    sqlx::query("UPDATE rss_feed SET error_count = 30, next_check = NOW() - interval '1 hour' WHERE id = $1")
        .bind(feed_id)
        .execute(&pool)
        .await
        .unwrap();

    let admin_token = an_admin(&client, &pool, "rssadmin7").await;
    let before = server.requests();
    run_ingest(&client, &admin_token, feed_id).await;
    assert_eq!(
        server.requests(),
        before,
        "a feed at the error ceiling must not be fetched: upstream's remedy is \
         an admin editing the feed, which resets the count"
    );
    let (error_count, _, _) = feed_state(&pool, feed_id).await;
    assert_eq!(
        error_count, 30,
        "and it must not have counted another error"
    );
}

// ---------------------------------------------------------------------------
// Configuration API
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_feed_posts_with_the_flair_it_is_configured_with() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rssflair").await;
    let cid = create_community(&client, &token).await;

    let pool = pool().await;
    let flair_id: i64 = sqlx::query_scalar(
        "INSERT INTO community_flair (community_id, name, colour, created_at) \
         VALUES ($1, $2, '#ff0000', NOW()) RETURNING id",
    )
    .bind(cid)
    .bind(unique("flair"))
    .fetch_one(&pool)
    .await
    .expect("insert flair");

    let first = rss(&[("g-1", "One", "http://example.com/1", "first")]);
    let second = rss(&[
        ("g-1", "One", "http://example.com/1", "first"),
        ("g-2", "Flaired", "http://example.com/2", "body"),
    ]);
    let server = fixture(vec![reply(200, first), reply(200, second)]);
    let feed = add_feed(&client, &token, cid, &server.url, Some(flair_id)).await;
    let feed_id = feed["id"].as_i64().unwrap();

    let admin_token = an_admin(&client, &pool, "rssadmin8").await;
    run_ingest(&client, &admin_token, feed_id).await;
    make_due(&pool, feed_id).await;
    run_ingest(&client, &admin_token, feed_id).await;

    let post_flair: Option<i64> =
        sqlx::query_scalar("SELECT flair_id FROM post WHERE community_id = $1")
            .bind(cid)
            .fetch_one(&pool)
            .await
            .expect("a post should exist");
    assert_eq!(
        post_flair,
        Some(flair_id),
        "the feed's flair must reach the post: that is what `post.flair_id` \
         (migration 009) and `rss_feed.flair_id` exist for, and a feed whose \
         configured flair silently vanishes is the inert-column bug again"
    );

    // And it must survive being read back: `flair_id` is in three separate
    // SELECT lists (fetch, listing, insert-returning), and a post read through
    // the API is the only way to see all of them.
    let resp = client
        .get(&format!("{}/api/posts?community_id={}", base_url(), cid))
        .send()
        .await
        .unwrap();
    let body: Value = resp.json().await.unwrap();
    let api_flair = body["posts"]
        .as_array()
        .and_then(|posts| posts.first())
        .and_then(|p| p["flair_id"].as_i64());
    assert_eq!(
        api_flair,
        Some(flair_id),
        "the flair must come back from the listing too: {}",
        body
    );
}

#[tokio::test]
async fn only_a_moderator_may_configure_feeds() {
    let client = reqwest::Client::new();
    let (_owner_id, owner_token) = register_login(&client, "rssmodowner").await;
    let cid = create_community(&client, &owner_token).await;
    let (_other_id, other_token) = register_login(&client, "rssmodother").await;

    let server = fixture(vec![reply(200, rss(&[]))]);

    let resp = client
        .post(&format!("{}/api/communities/{}/rss-feeds", base_url(), cid))
        .header("Authorization", format!("Bearer {}", other_token))
        .json(&json!({"title": "x", "url": server.url, "check_frequency": 60}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 403, "a non-member may not add a feed");

    let resp = client
        .get(&format!("{}/api/communities/{}/rss-feeds", base_url(), cid))
        .header("Authorization", format!("Bearer {}", other_token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 403, "nor read the feed list");
}

#[tokio::test]
async fn a_feed_url_must_be_http_and_a_flair_must_belong_to_the_community() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rssvalidate").await;
    let cid = create_community(&client, &token).await;

    let resp = client
        .post(&format!("{}/api/communities/{}/rss-feeds", base_url(), cid))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"title": "x", "url": "ftp://example.com/feed", "check_frequency": 60}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 422, "only http(s) feeds");

    let resp = client
        .post(&format!("{}/api/communities/{}/rss-feeds", base_url(), cid))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"title": "x", "url": "https://example.com/feed", "check_frequency": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 422, "a one-minute poll is not allowed");

    let resp = client
        .post(&format!("{}/api/communities/{}/rss-feeds", base_url(), cid))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "title": "x",
            "url": "https://example.com/feed",
            "check_frequency": 60,
            "flair_id": 999_999_999_i64,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 422, "a flair from nowhere is refused");
}

#[tokio::test]
async fn editing_a_broken_feed_revives_it() {
    let client = reqwest::Client::new();
    let (_owner_id, token) = register_login(&client, "rssrevive").await;
    let cid = create_community(&client, &token).await;
    let server = fixture(vec![reply(200, rss(&[]))]);
    let feed = add_feed(&client, &token, cid, &server.url, None).await;
    let feed_id = feed["id"].as_i64().unwrap();

    let pool = pool().await;
    sqlx::query("UPDATE rss_feed SET error_count = 30 WHERE id = $1")
        .bind(feed_id)
        .execute(&pool)
        .await
        .unwrap();

    let resp = client
        .post(&format!(
            "{}/api/communities/{}/rss-feeds/{}",
            base_url(),
            cid,
            feed_id
        ))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({"title": "revived", "url": server.url, "check_frequency": 60}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    let (error_count, _, _) = feed_state(&pool, feed_id).await;
    assert_eq!(
        error_count, 0,
        "upstream resets the error count on edit — 'to make it possible to \
         revive a previously-broken feed', which is how a feed at the ceiling \
         becomes reachable again"
    );
}

#[tokio::test]
async fn a_non_admin_cannot_trigger_the_sweep() {
    let client = reqwest::Client::new();
    let (_uid, token) = register_login(&client, "rssnotadmin").await;
    let resp = client
        .post(&format!("{}/api/admin/rss/run", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 403, "the sweep is an admin action");
}
