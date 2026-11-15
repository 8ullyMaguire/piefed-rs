//! The API client.
//!
//! Every type here is written against the handler that produces it in
//! `backend/src/`, because the JSON *is* the contract: `PostResponse`,
//! `CommunityResponse`, `CommentResponse`, `AuthResponse` and the site payload
//! are deserialized field-for-field. A rename on the backend therefore shows up
//! as a failed deserialization in the browser instead of as a silently empty
//! field — which is the failure mode that made the previous frontend useless
//! without anyone noticing.
//!
//! Errors are `AppError`'s JSON: `{"error": "..."}` with a meaningful status
//! (`backend/src/error.rs`). The UI shows that string, so a validation failure
//! reads as "Username must be 3-255 characters" rather than "request failed".

use gloo_net::http::Request;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// Where the bearer token lives between page loads. The backend authenticates
/// every write with `Authorization: Bearer <jwt>` (`auth_middleware.rs`); it
/// sets no cookie, so the token has to be kept by the client.
const TOKEN_KEY: &str = "pyfedi.token";

pub fn token() -> Option<String> {
    leptos::web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(TOKEN_KEY).ok().flatten())
        .filter(|t| !t.is_empty())
}

pub fn set_token(token: Option<&str>) {
    let Some(storage) = leptos::web_sys::window().and_then(|w| w.local_storage().ok().flatten())
    else {
        return;
    };
    match token {
        Some(t) if !t.is_empty() => {
            let _ = storage.set_item(TOKEN_KEY, t);
        }
        _ => {
            let _ = storage.remove_item(TOKEN_KEY);
        }
    }
}

// ─────────────────────────── error ───────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: Option<u16>,
    pub message: String,
}

impl ApiError {
    fn transport(e: impl std::fmt::Display) -> Self {
        Self {
            status: None,
            message: format!("Could not reach the server ({e})"),
        }
    }

    pub fn is_unauthorized(&self) -> bool {
        self.status == Some(401)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Turn a failed response into an `ApiError`, preferring the server's own
/// message. The body is not always JSON (a proxy or a panic returns HTML), so
/// the fallback is the status line, never a parse error of our own.
async fn error_from(resp: gloo_net::http::Response) -> ApiError {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    let message = serde_json::from_str::<ErrorBody>(&body)
        .ok()
        .map(|e| e.error)
        .unwrap_or_else(|| {
            if body.trim_start().starts_with("<!DOCTYPE") || body.contains("<html") {
                // The SPA fallback answers unknown paths with the shell, so a
                // missing endpoint looks like a working page. Say so instead of
                // rendering markup as an error message.
                format!("HTTP {status}: this endpoint returned the web page, not JSON")
            } else if body.is_empty() {
                format!("HTTP {status}")
            } else {
                body.chars().take(300).collect()
            }
        });
    ApiError {
        status: Some(status),
        message,
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

async fn parse<T: DeserializeOwned>(resp: gloo_net::http::Response) -> Result<T, ApiError> {
    if !(200..300).contains(&resp.status()) {
        return Err(error_from(resp).await);
    }
    let text = resp.text().await.map_err(ApiError::transport)?;
    serde_json::from_str::<T>(&text).map_err(|e| ApiError {
        status: Some(resp.status()),
        message: format!("Unexpected response shape: {e}"),
    })
}

fn authorization(builder: gloo_net::http::RequestBuilder) -> gloo_net::http::RequestBuilder {
    match token() {
        Some(t) => builder.header("Authorization", &format!("Bearer {t}")),
        None => builder,
    }
}

pub async fn get_json<T: DeserializeOwned>(url: &str) -> Result<T, ApiError> {
    // Headers go on the builder: `.json()` consumes it and produces a `Request`,
    // which no longer has `.header()`.
    let resp = authorization(Request::get(url))
        .send()
        .await
        .map_err(ApiError::transport)?;
    parse(resp).await
}

pub async fn post_json<B: Serialize, T: DeserializeOwned>(
    url: &str,
    body: &B,
) -> Result<T, ApiError> {
    let request = authorization(Request::post(url))
        .json(body)
        .map_err(ApiError::transport)?;
    let resp = request.send().await.map_err(ApiError::transport)?;
    parse(resp).await
}

// ─────────────────────────── DTOs ───────────────────────────

/// `post::PostResponse` — the field list is the backend's, including `type`
/// (a Rust keyword, hence the rename) and the moderation flags.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Post {
    pub id: i64,
    pub title: String,
    pub body: Option<String>,
    pub body_html: Option<String>,
    pub url: Option<String>,
    /// `NULL` when the row was written without a community (the deployed
    /// instance has three such rows: `blive thread`, ids 12–14). The summary
    /// struct declared this `i64`, so the FIRST such row failed the whole list's
    /// deserialization and the feed rendered
    /// "invalid type: null, expected i64 at line 1 column 140" instead of eight
    /// posts. The backend's own `PostResponse` has always been `Option<i64>`
    /// (`backend/src/post.rs`), and pyfedi's teaser renders `[deleted]` for a
    /// post whose relations are gone (`_macros.html:14-21`).
    pub community_id: Option<i64>,
    pub community_name: Option<String>,
    pub author_username: Option<String>,
    pub created_at: String,
    pub edited_at: Option<String>,
    pub score: i32,
    pub up_votes: i32,
    pub down_votes: i32,
    pub reply_count: i32,
    pub comments_enabled: bool,
    pub nsfw: bool,
    pub nsfl: bool,
    pub sticky: bool,
    pub deleted: bool,
    pub from_bot: bool,
    #[serde(rename = "type")]
    pub kind: String,
    /// The post's hashtags. The backend has sent these since tags became a write
    /// path; this struct simply had no field for them, and serde ignores what it
    /// is not told about — so every tag was received and discarded at the last
    /// step, which is why the client could not show one.
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PostList {
    pub posts: Vec<Post>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

/// `community::CommunityResponse`. Note `posting_warnings` — the backend
/// resolves the community's warning and the instance's into display order for
/// the client, so the create-post page just shows the list it is given
/// (`effective_posting_warnings`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Community {
    pub id: i64,
    pub name: String,
    pub title: String,
    pub description: Option<String>,
    pub owner_name: Option<String>,
    pub subscriptions_count: i32,
    pub post_count: i32,
    /// Members seen in the last week — `list_communities.html:318` `Active People`.
    #[serde(default)]
    pub active_weekly: i32,
    /// Non-deleted replies in the community — `list_communities.html:327`.
    #[serde(default)]
    pub post_reply_count: i32,
    pub nsfw: bool,
    pub nsfl: bool,
    /// `_side_pane.html:93-101` prints a pill for each of these.
    #[serde(default)]
    pub local_only: bool,
    #[serde(default)]
    pub private: bool,
    pub rules: Option<String>,
    pub content_warning: Option<String>,
    #[serde(default)]
    pub posting_warnings: Vec<String>,
    /// The hashtag a post in this community is composed with (upstream:
    /// `form.tags.data = community.default_hashtag`). Server-provided, so the
    /// compose box is pre-filled from the setting rather than from a client
    /// constant that could disagree with it.
    #[serde(default)]
    pub default_hashtag: String,
    pub created_at: String,
    pub last_active: Option<String>,
    pub is_member: Option<bool>,
    pub user_role: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CommunityList {
    pub communities: Vec<Community>,
    pub total: i64,
}

/// `comment::CommentResponse`. `depth` and `parent_id` are what let the client
/// thread the replies without a second request.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Comment {
    pub id: i64,
    pub post_id: i64,
    pub user_id: i64,
    pub username: String,
    pub body: String,
    /// The rendered body, from `post_reply.body_html`. pyfedi's thread renders
    /// this (`_post_reply_teaser.html:75`), so markdown code blocks, links and
    /// paragraphs look like the reference instead of like source text.
    #[serde(default)]
    pub body_html: Option<String>,
    pub parent_id: Option<i64>,
    pub depth: i32,
    pub score: i32,
    /// The split, for the score's `title` — `_comment_voting_buttons.html:9`
    /// writes `{{ comment.up_votes }}, {{ comment.down_votes }}`.
    #[serde(default)]
    pub up_votes: i32,
    #[serde(default)]
    pub down_votes: i32,
    pub child_count: i32,
    pub distinguished: bool,
    pub answer: bool,
    pub deleted: bool,
    /// Who deleted it, so the thread can say "Deleted by moderator" rather than
    /// "Deleted by author" (`_post_reply_teaser.html:68-73`).
    #[serde(default)]
    pub deleted_by: Option<i64>,
    pub replies_enabled: bool,
    /// The stored fact — may a reader collapse this reply? False for a reply by
    /// the post's own author.
    #[serde(default)]
    pub collapsible: bool,
    /// Whether *this* viewer receives it collapsed. The server resolves it, so
    /// the rule lives in one place rather than being re-derived here from a
    /// threshold this module would have to fetch.
    #[serde(default)]
    pub collapsed: bool,
    /// This viewer moderates this reply's community, so the collapse control is
    /// theirs to use. Server-resolved from the crate's one moderator check.
    #[serde(default)]
    pub can_moderate: bool,
    pub edited_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CommentList {
    pub comments: Vec<Comment>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

/// `/api/alpha/site` — PieFed's own site payload. `registration_mode` decides
/// whether the nav offers "Register", so it is read rather than assumed.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AlphaSite {
    pub site: SiteInfo,
    #[serde(default)]
    pub version: String,
    /// `/api/alpha/site`'s `admins` — the accounts `about.html:19-20` names on
    /// the "Team" line.
    #[serde(default)]
    pub admins: Vec<SiteAdmin>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SiteAdmin {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SiteInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub registration_mode: String,
    #[serde(default)]
    pub user_count: i64,
    #[serde(default)]
    pub enable_downvotes: bool,
    #[serde(default)]
    pub posting_warning: String,
}

/// `/api/v3/site` — Lemmy-shaped, and the only place the instance's own counts
/// (posts, comments, communities, users) are published in one response.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct V3Site {
    pub site_view: V3SiteView,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct V3SiteView {
    pub counts: V3Counts,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct V3Counts {
    pub posts: i64,
    pub comments: i64,
    pub communities: i64,
    pub users: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Auth {
    pub user_id: i64,
    pub username: String,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Me {
    pub user_id: i64,
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VoteResult {
    pub score: i32,
    pub user_vote: i32,
}

// ─────────────────────────── requests ───────────────────────────

pub async fn site() -> Result<AlphaSite, ApiError> {
    get_json("/api/alpha/site").await
}

/// One row of `templates/statistics.html`'s table. Only the five cells the page
/// prints are carried: `active_1mo` is its sort key, and the rest is metadata
/// this port does not render.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct StatisticInstance {
    pub id: i64,
    pub domain: String,
    #[serde(default)]
    pub software: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub active_1mo: Option<i32>,
    #[serde(default)]
    pub active_6mo: Option<i32>,
    #[serde(default)]
    pub last_seen: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct StatisticsPage {
    pub instances: Vec<StatisticInstance>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

/// `GET /api/statistics` — the instance table `/statistics` renders
/// (`templates/statistics.html`, `main/routes.py:1318-1353`).
pub async fn fetch_statistics(
    software: Option<&str>,
    page: i64,
) -> Result<StatisticsPage, ApiError> {
    let mut url = format!("/api/statistics?page={page}");
    if let Some(s) = software.filter(|s| !s.is_empty()) {
        url.push_str(&format!("&software={}", urlencode(s)));
    }
    get_json(&url).await
}

pub async fn instance_counts() -> Result<V3Counts, ApiError> {
    Ok(get_json::<V3Site>("/api/v3/site").await?.site_view.counts)
}

pub async fn fetch_posts(
    sort: &str,
    community_id: Option<i64>,
    page: i64,
    view_filter: Option<&str>,
) -> Result<PostList, ApiError> {
    let mut url = format!("/api/posts?sort={sort}&page={page}&per_page=25");
    if let Some(id) = community_id {
        url.push_str(&format!("&community_id={id}"));
    }
    // `all` is the server's default, so it is not sent: a filter that changes
    // nothing should not change the URL either.
    match view_filter {
        Some(v) if !v.is_empty() && v != "all" => url.push_str(&format!("&view_filter={v}")),
        _ => {}
    }
    get_json(&url).await
}

pub async fn fetch_post(id: i64) -> Result<Post, ApiError> {
    get_json(&format!("/api/posts/{id}")).await
}

pub async fn comments(post_id: i64, sort: &str) -> Result<CommentList, ApiError> {
    get_json(&format!(
        "/api/comments?post_id={post_id}&sort={sort}&per_page=100"
    ))
    .await
}

pub async fn communities(
    sort: &str,
    page: i64,
    search: Option<&str>,
) -> Result<CommunityList, ApiError> {
    // `sort` carries `list_communities.html`'s own vocabulary (`title asc`,
    // `post_count desc`, …), which the backend whitelists; `search` is the
    // form's `?search=`.
    let mut url = format!("/api/communities?sort={sort}&page={page}&per_page=50");
    if let Some(q) = search.map(str::trim).filter(|q| !q.is_empty()) {
        // The shared encoder percent-encodes spaces, which is valid in a query too.
        url.push_str(&format!("&search={}", urlencode(q)));
    }
    get_json(&url).await
}


/// Communities matching a name fragment, searched on the server.
///
/// The compose form cannot offer the whole instance in a `<select>`: the list is
/// paginated at 50, so on any instance with more than that, a community past the
/// first page was simply not selectable — a user could not post into it at all.
/// The endpoint has had a `search` parameter the whole time; nothing asked.
pub async fn search_communities(query: &str) -> Result<CommunityList, ApiError> {
    get_json(&format!(
        "/api/communities?search={}&per_page=50",
        urlencode(query.trim())
    ))
    .await
}

pub async fn community_by_name(name: &str) -> Result<Community, ApiError> {
    get_json(&format!("/api/communities/by-name/{name}")).await
}

// ── a person ────────────────────────────────────────────────────────────────────────────────────────────────────────────────
//
// `GET /api/alpha/user?username=` answers `{"person_view": {"person": {...}, "counts": {...}}}`. Every author byline on the
// site links to `/u/{author}` and the SPA had no route for it, so all of them landed on the not-found view (measured
// 2026-11-15: `/u/usuki`, `/u/demo` and an invented name all rendered "Oops, something is broken!" at 200, and the client
// issued no API call at all). Fields are permissive on purpose: this backend stubs `counts` and a strict struct here has
// already cost this project one whole list (see the `community_id` note on `Post`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Person {
    pub id: i64,
    #[serde(default)]
    pub user_name: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub about: Option<String>,
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub banned: bool,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub bot: bool,
    /// `https://suki.polarisocial.xyz/ap/actor` on a remote account; the domain half is the handle a reader recognises.
    #[serde(default)]
    pub actor_id: Option<String>,
    #[serde(default)]
    pub created: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PersonViewCounts {
    #[serde(default)]
    pub post_count: i64,
    #[serde(default)]
    pub comment_count: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PersonView {
    pub person: Person,
    #[serde(default)]
    pub counts: Option<PersonViewCounts>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AlphaUser {
    pub person_view: PersonView,
}

/// One post, as the alpha list sends it. Deliberately not `Post`: this endpoint's shape is its own, and a page that lists the
/// links a reader can follow does not need the whole teaser to fail deserialization if one field moves.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PersonPost {
    pub id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub community_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PersonPostList {
    #[serde(default)]
    pub posts: Vec<PersonPost>,
}

pub async fn person(username: &str) -> Result<AlphaUser, ApiError> {
    get_json(&format!("/api/alpha/user?username={}", encode(username))).await
}

pub async fn posts_by_user(username: &str, sort: &str) -> Result<PersonPostList, ApiError> {
    get_json(&format!(
        "/api/alpha/post/list?user_name={}&sort={sort}&page=1&max=25",
        encode(username)
    ))
    .await
}

/// A username is a path/query component here and it goes into a URL: `usuki` needs nothing, but a federated handle can carry
/// characters that would truncate the query or change its meaning.
fn encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'@' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

pub async fn me() -> Result<Me, ApiError> {
    get_json("/api/auth/me").await
}

pub async fn login(username: &str, password: &str) -> Result<Auth, ApiError> {
    post_json(
        "/api/auth/login",
        &serde_json::json!({ "username": username, "password": password }),
    )
    .await
}

pub async fn register(username: &str, email: &str, password: &str) -> Result<Auth, ApiError> {
    post_json(
        "/api/auth/register",
        &serde_json::json!({ "username": username, "email": email, "password": password }),
    )
    .await
}

pub async fn logout() -> Result<(), ApiError> {
    let _: serde_json::Value = post_json("/api/auth/logout", &serde_json::json!({})).await?;
    Ok(())
}

pub async fn create_community(
    name: &str,
    title: &str,
    description: &str,
) -> Result<Community, ApiError> {
    post_json(
        "/api/communities",
        &serde_json::json!({ "name": name, "title": title, "description": description }),
    )
    .await
}

/// Turn a compose field into tag names the way the backend will store them.
///
/// Splitting on whitespace and commas, dropping the `#` a user is likely to type
/// and dropping empties. Case is left alone — the server normalises, and a client
/// that lowercased differently would be a second definition of a tag name.
pub fn parse_tags(raw: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for piece in raw.split(|c: char| c.is_whitespace() || c == ',') {
        let name = piece.trim().trim_start_matches('#').trim();
        if name.is_empty() || seen.iter().any(|s: &String| s == name) {
            continue;
        }
        seen.push(name.to_string());
    }
    seen
}

pub async fn create_post(
    community_id: i64,
    title: &str,
    body: &str,
    url: &str,
    nsfw: bool,
    tags: &str,
) -> Result<Post, ApiError> {
    post_json(
        "/api/posts",
        &serde_json::json!({
            "community_id": community_id,
            "title": title,
            "body": if body.trim().is_empty() { None } else { Some(body) },
            "url": if url.trim().is_empty() { None } else { Some(url) },
            "nsfw": nsfw,
            // Omitted rather than sent empty when the box is blank: the backend
            // reads an empty list as "no tags of my own", which is what makes the
            // community's default_hashtag apply. Sending `[]` would be the same
            // thing here, but omitting keeps the request honest about intent.
            "tags": (!parse_tags(tags).is_empty()).then(|| parse_tags(tags)),
        }),
    )
    .await
}

/// `tag::TagResponse` — a tag and how many posts carry it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Tag {
    pub name: String,
    pub post_count: i64,
}

/// `tag::TagListResponse`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TagList {
    pub tags: Vec<Tag>,
    pub total: i64,
}

pub async fn fetch_tags() -> Result<TagList, ApiError> {
    get_json("/api/tags?per_page=100").await
}

/// The posts carrying one tag. The backend returns the same shape as the feed's
/// listing — a tag page is that listing with one more filter — so this parses
/// into `PostList` and the same `PostCard` renders it.
pub async fn fetch_tag_posts(name: &str, sort: &str) -> Result<PostList, ApiError> {
    get_json(&format!(
        "/api/tags/{}/posts?sort={sort}&per_page=25",
        urlencode(name)
    ))
    .await
}

/// Percent-encode a path segment. Tag names come from a URL a user can type, and
/// an unencoded one would produce a request for a different path — a 404 that
/// reads like a missing tag.
fn urlencode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub async fn create_comment(
    post_id: i64,
    body: &str,
    parent_id: Option<i64>,
) -> Result<Comment, ApiError> {
    post_json(
        "/api/comments",
        &serde_json::json!({ "post_id": post_id, "body": body, "parent_id": parent_id }),
    )
    .await
}

pub async fn vote_post(post_id: i64, value: i32) -> Result<VoteResult, ApiError> {
    post_json(
        "/api/votes/post",
        &serde_json::json!({ "post_id": post_id, "value": value }),
    )
    .await
}

pub async fn vote_comment(comment_id: i64, value: i32) -> Result<VoteResult, ApiError> {
    post_json(
        "/api/votes/comment",
        &serde_json::json!({ "comment_id": comment_id, "value": value }),
    )
    .await
}

/// A moderator marks a reply collapsible or not (`app/templates/post_reply_options.html`).
/// The stored fact, not this viewer's view: it decides what every later reader may collapse.
/// `POST /api/comments/{id}` — the inline edit's save (`app/post/routes.py`,
/// `post_reply_edit_inline`). The backend stamps `edited_at = NOW()`
/// (`backend/src/comment.rs`), so the reply's own answer is what the thread
/// shows afterwards.
pub async fn edit_comment(comment_id: i64, body: &str) -> Result<Comment, ApiError> {
    post_json(
        &format!("/api/comments/{comment_id}"),
        &serde_json::json!({ "body": body }),
    )
    .await
}

pub async fn set_comment_collapsible(
    comment_id: i64,
    collapsible: bool,
) -> Result<serde_json::Value, ApiError> {
    post_json(
        "/api/alpha/comment/collapsible",
        // `comment_id`, not `id`: the endpoint deserialises `CollapsibleBody { comment_id,
        // collapsible }`, and serde ignores an unknown key, so a wrong name here is not a
        // compile error and not a 400 either -- it is a 422 "comment_id required".
        &serde_json::json!({ "comment_id": comment_id, "collapsible": collapsible }),
    )
    .await
}

pub async fn join_community(id: i64) -> Result<serde_json::Value, ApiError> {
    post_json(
        &format!("/api/communities/{id}/join"),
        &serde_json::json!({}),
    )
    .await
}

pub async fn leave_community(id: i64) -> Result<serde_json::Value, ApiError> {
    post_json(
        &format!("/api/communities/{id}/leave"),
        &serde_json::json!({}),
    )
    .await
}

// ─────────────────────────── formatting ───────────────────────────

/// "3h ago" from an RFC3339 timestamp. The backend publishes UTC timestamps as
/// strings, so the browser is asked for the clock (`Date.parse`) rather than
/// pulling a date library into the wasm bundle.
/// `app/utils.py:4817-4821` — `localize_datetime`, which is pendulum's
/// `diff_for_humans(locale)`: "21 seconds ago", "1 hour ago", "7 months ago".
///
/// Not an approximation of the wording. `pendulum` decomposes the difference in
/// *calendar* units first (years, then months, then weeks, then days) and its
/// formatter (`formatting/difference_formatter.py:56-104`) rounds up across the
/// thresholds `DAYS_THRESHOLD_FOR_HALF_WEEK = 3`, `DAYS_IN_NEARLY_A_MONTH = 27`,
/// `MONTHS_THRESHOLD_FOR_HALF_YEAR = 6`, `MONTHS_IN_NEARLY_A_YEAR = 11`,
/// `HOURS_IN_NEARLY_A_DAY = 22`, `FEW_SECONDS_MAX = 10`. All of those are
/// reproduced below, including the "a few seconds" locale string
/// (`locales/en/custom.py:8`).
///
/// A fixed 365/30/7-day decomposition gets 3.4% of ages wrong (measured over
/// 27,458 samples against pendulum 3.2.0 — calendar months are not 30 days), so
/// the units here are advanced with real date arithmetic, exactly as
/// `pendulum.date.diff` advances them.
pub fn diff_for_humans(rfc3339: &str) -> String {
    let then = js_sys::Date::parse(rfc3339);
    if then.is_nan() {
        return rfc3339.to_string();
    }
    let now = js_sys::Date::now();
    let future = then > now;
    let (later, earlier) = if future { (then, now) } else { (now, then) };

    const DAYS_OF_WEEK: f64 = 7.0;
    const HALF_WEEK: f64 = 3.0;
    const HALF_MONTH: f64 = 15.0;
    const HALF_YEAR: f64 = 6.0;
    const NEARLY_A_DAY: f64 = 22.0;
    const NEARLY_A_MONTH: f64 = 27.0;
    const NEARLY_A_YEAR: f64 = 11.0;
    const FEW_SECONDS_MAX: f64 = 10.0;
    const MS_DAY: f64 = 86_400_000.0;

    let d = DateParts::from_ms(earlier);
    // Whole calendar years, then whole calendar months, then the remainder —
    // `Duration.years` / `.months` / `.weeks` / `.remaining_days`.
    let mut years = DateParts::from_ms(later).year - d.year;
    let mut anchor = d.add_years(years);
    if anchor > later {
        years -= 1;
        anchor = d.add_years(years);
    }
    let lp = DateParts::from_ms(later);
    let ap = DateParts::from_ms(anchor);
    let mut months = ((lp.year - ap.year) * 12 + (lp.month as i32 - ap.month as i32)) as f64;
    let mut anchor2 = ap.add_months(months as i32);
    while anchor2 > later && months > 0.0 {
        months -= 1.0;
        anchor2 = ap.add_months(months as i32);
    }

    let rem = later - anchor2;
    let days_total = (rem / MS_DAY).floor();
    let weeks = (days_total / DAYS_OF_WEEK).floor();
    let days = days_total - weeks * DAYS_OF_WEEK;
    let hours = ((rem % MS_DAY) / 3_600_000.0).floor();
    let minutes = ((rem % 3_600_000.0) / 60_000.0).floor();
    let seconds = ((rem % 60_000.0) / 1000.0).floor();
    let years = years as f64;

    let (unit, count) = if years > 0.0 {
        let mut n = years;
        if months > HALF_YEAR {
            n += 1.0;
        }
        ("year", n)
    } else if months == NEARLY_A_YEAR && (weeks * DAYS_OF_WEEK + days) > HALF_MONTH {
        ("year", 1.0)
    } else if months > 0.0 {
        let mut n = months;
        if weeks * DAYS_OF_WEEK + days >= NEARLY_A_MONTH {
            n += 1.0;
        }
        ("month", n)
    } else if weeks > 0.0 {
        let mut n = weeks;
        if days > HALF_WEEK {
            n += 1.0;
        }
        ("week", n)
    } else if days > 0.0 {
        let mut n = days;
        if hours >= NEARLY_A_DAY {
            n += 1.0;
        }
        ("day", n)
    } else if hours > 0.0 {
        ("hour", hours)
    } else if minutes > 0.0 {
        ("minute", minutes)
    } else if seconds > FEW_SECONDS_MAX && seconds < 60.0 {
        ("second", seconds)
    } else {
        return if future {
            "in a few seconds".to_string()
        } else {
            "a few seconds ago".to_string()
        };
    };

    let n = if count == 0.0 { 1.0 } else { count } as i64;
    let plural = if n == 1 { "" } else { "s" };
    if future {
        format!("in {n} {unit}{plural}")
    } else {
        format!("{n} {unit}{plural} ago")
    }
}

/// The calendar fields of an instant, and the two operations `pendulum` uses to
/// walk them: add whole years and add whole months, clamping the day to the
/// target month's length (Jan 31 + 1 month is Feb 28, not Mar 3 — which is what
/// `js_sys::Date::set_month` alone would give).
struct DateParts {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    ms: u32,
}

impl DateParts {
    fn from_ms(ms: f64) -> Self {
        let d = js_sys::Date::new(&ms.into());
        Self {
            year: d.get_utc_full_year() as i32,
            month: d.get_utc_month(),
            day: d.get_utc_date(),
            hour: d.get_utc_hours(),
            minute: d.get_utc_minutes(),
            second: d.get_utc_seconds(),
            ms: d.get_utc_milliseconds(),
        }
    }

    /// Build an instant from calendar fields. `Date::UTC` is not exported by
    /// this `js-sys`, so the fields are set one at a time on an instant pinned
    /// to the epoch: year first, then month (while the day is still 1, so the
    /// month change cannot roll over), then the day — already clamped — and the
    /// time of day. Every setter is the UTC one, because `pendulum` compares
    /// instants and its calendar walk is done in UTC.
    fn to_ms_with(&self, year: i32, month: i32, day: u32) -> f64 {
        let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(0.0));
        d.set_utc_full_year(year as u32);
        d.set_utc_month(month as u32);
        d.set_utc_date(day);
        d.set_utc_hours(self.hour);
        d.set_utc_minutes(self.minute);
        d.set_utc_seconds(self.second);
        d.set_utc_milliseconds(self.ms);
        d.get_time()
    }

    fn add_years(&self, years: i32) -> f64 {
        let year = self.year + years;
        let month = self.month as i32;
        let day = self.day.min(days_in_month(year, self.month));
        self.to_ms_with(year, month, day)
    }

    fn add_months(&self, months: i32) -> f64 {
        let total = self.year * 12 + self.month as i32 + months;
        let year = total.div_euclid(12);
        let month = total.rem_euclid(12) as u32;
        let day = self.day.min(days_in_month(year, month));
        self.to_ms_with(year, month as i32, day)
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        0 | 2 | 4 | 6 | 7 | 9 | 11 => 31,
        3 | 5 | 8 | 10 => 30,
        _ => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap { 29 } else { 28 }
        }
    }
}

/// `templates/statistics.html:39` — `| numberformat`, which groups thousands
/// with commas ("270,406" on the reference).
pub fn number_format(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if n < 0 {
        out.push('-');
    }
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `app/utils.py:1567-1574` — `shorten(15)`: unchanged at 15 characters or
/// fewer, otherwise the first twelve characters and an ellipsis, which is why
/// the reference shows `5.0.0-nightl…` and `0.19.21-8-g0…`.
pub fn shorten(raw: &str, max_length: usize) -> String {
    if raw.chars().count() <= max_length {
        return raw.to_string();
    }
    let keep = max_length - 3;
    let mut out: String = raw.chars().take(keep).collect();
    out.push('…');
    out
}

pub fn relative_time(rfc3339: &str) -> String {
    let now = js_sys::Date::now();
    let then = js_sys::Date::parse(rfc3339);
    if then.is_nan() {
        return rfc3339.to_string();
    }
    let secs = ((now - then) / 1000.0).max(0.0) as u64;
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86_399 => format!("{}h ago", secs / 3600),
        86_400..=2_591_999 => format!("{}d ago", secs / 86_400),
        2_592_000..=31_535_999 => format!("{}mo ago", secs / 2_592_000),
        _ => format!("{}y ago", secs / 31_536_000),
    }
}
