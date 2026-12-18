//! ActivityPub object rendering + actor/collection endpoints.
//!
//! Ported from pyfedi's `app/activitypub/routes.py` + `util.py`:
//!   - actor JSON (Person / Group)
//!   - outboxes as OrderedCollections of Create/Announce activities
//!   - Page (post) / Note (comment) object rendering
//!   - followers / following / featured / moderators collections
//!   - host-meta, nodeinfo variants, webfinger
//!   - inbox processing with HTTP-signature verification

use std::collections::HashMap;

use axum::{
    body::Bytes,
    extract::{Path, Query, RawQuery, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::PgPool;

use crate::error::{AppError, AppResult};
use crate::http_signature;
use crate::mentions::MentionRecipient;
use crate::send_queue;

// ---------------------------------------------------------------------------
// ActivityStreams JSON-LD context
// ---------------------------------------------------------------------------

/// The @context used on outbound documents (pyfedi's `default_context()`).
pub fn activitystreams_context() -> Value {
    json!([
        "https://www.w3.org/ns/activitystreams",
        "https://w3id.org/security/v1",
        {
            "lemmy": "https://join-lemmy.org/ns#",
            "litepub": "http://litepub.social/ns#",
            "pt": "https://joinpeertube.org/ns#",
            "sc": "http://schema.org/",
            "ChatMessage": "litepub:ChatMessage",
            "commentsEnabled": "pt:commentsEnabled",
            "sensitive": "as:sensitive",
            "matrixUserId": "lemmy:matrixUserId",
            "postingRestrictedToMods": "lemmy:postingRestrictedToMods",
            "removeData": "lemmy:removeData",
            "stickied": "lemmy:stickied",
            "moderators": {
                "@type": "@id",
                "@id": "lemmy:moderators"
            },
            "expires": "as:endTime",
            "distinguished": "lemmy:distinguished",
            "language": "sc:inLanguage",
            "identifier": "sc:identifier",
            "genAI": "lemmy:genAI",
            "answer": "lemmy:answer",
            "flair": "lemmy:flair",
            "repliesEnabled": "lemmy:repliesEnabled",
            "postUrlType": "lemmy:postUrlType",
            "questionAnswer": "lemmy:questionAnswer",
            "defaultPostType": "lemmy:defaultPostType",
            "newModsWanted": "lemmy:newModsWanted",
            "privateMods": "lemmy:privateMods",
            "postingWarning": "lemmy:postingWarning",
            "theme": "lemmy:theme",
            "tagsForPosts": "lemmy:tagsForPosts",
            "searchableBy": "as:searchableBy",
            "interactionPolicy": "as:interactionPolicy",
            "canQuote": "as:canQuote",
            "automaticApproval": "as:automaticApproval",
            "Hashtag": "as:Hashtag",
            "Emoji": "toot:Emoji",
            "featured": "toot:featured",
            "discoverable": "toot:discoverable",
            "indexable": "toot:indexable",
            "acceptPrivateMessages": "toot:acceptPrivateMessages",
            "PropertyValue": "schema:PropertyValue",
            "value": "schema:value"
        }
    ])
}

pub const PUBLIC_COLLECTION: &str = "https://www.w3.org/ns/activitystreams#Public";

// ---------------------------------------------------------------------------
// Domain helper
// ---------------------------------------------------------------------------

pub fn domain() -> String {
    std::env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string())
}

pub fn base_url() -> String {
    // `PUBLIC_URL` is the deployment's own words: it names the scheme, host and port the
    // world reaches this instance on, which is not necessarily the port this process
    // binds. Hardcoding `https://{domain}` here meant a peer could not fetch an actor
    // from an instance whose public URL is plain http or carries a port — and meant the
    // two-node lab could not federate at all, since every id it published was https on
    // a host that serves http. Empty means unset, the same rule `REDIS_URL` follows.
    if let Ok(public_url) = std::env::var("PUBLIC_URL") {
        let trimmed = public_url.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    format!("https://{}", domain())
}

fn ap_datetime(dt: &DateTime<Utc>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Random-ish id fragment (mirrors pyfedi's `gibberish()`).
fn gibberish(length: usize) -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut rng = rand::thread_rng();
    (0..length)
        .map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char)
        .collect()
}

// ---------------------------------------------------------------------------
// Row types
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
pub struct UserActorRow {
    pub id: i64,
    pub user_name: String,
    pub title: Option<String>,
    pub about: Option<String>,
    pub public_key: Option<String>,
    pub ap_preferred_username: Option<String>,
    pub ap_public_url: Option<String>,
    pub ap_followers_url: Option<String>,
    pub ap_inbox_url: Option<String>,
    pub created: Option<DateTime<Utc>>,
    pub searchable: Option<bool>,
    pub indexable: Option<bool>,
    pub ap_manually_approves_followers: Option<bool>,
    pub bot: Option<bool>,
    pub ap_id: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct CommunityActorRow {
    pub id: i64,
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub description_html: Option<String>,
    pub public_key: Option<String>,
    pub ap_preferred_username: Option<String>,
    pub ap_public_url: Option<String>,
    pub ap_inbox_url: Option<String>,
    pub ap_outbox_url: Option<String>,
    pub ap_followers_url: Option<String>,
    pub ap_moderators_url: Option<String>,
    pub nsfw: Option<bool>,
    pub nsfl: Option<bool>,
    pub ai_generated: Option<bool>,
    pub local_only: Option<bool>,
    pub private: Option<bool>,
    pub restricted_to_mods: Option<bool>,
    pub new_mods_wanted: Option<bool>,
    pub question_answer: Option<bool>,
    pub default_post_type: Option<String>,
    /// The community's default hashtag. A field a *remote* instance reads, which is the
    /// whole reason the column exists (`77af2bc5bc3b_community_hashtag`, upstream
    /// `app/activitypub/routes.py:531`).
    pub default_hashtag: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub last_active: Option<DateTime<Utc>>,
    pub ap_id: Option<String>,
    pub banned: Option<bool>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct OutboxPostRow {
    pub id: i64,
    pub title: String,
    pub body: Option<String>,
    pub body_html: Option<String>,
    pub url: Option<String>,
    pub slug: Option<String>,
    pub type_: String,
    pub nsfw: bool,
    pub nsfl: bool,
    pub sticky: bool,
    pub comments_enabled: bool,
    pub ai_generated: bool,
    pub indexable: bool,
    pub posted_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
    pub community_id: i64,
    pub community_name: String,
    pub community_ap_profile_id: Option<String>,
    pub author_ap_public_url: Option<String>,
    pub author_ap_profile_id: Option<String>,
    pub ap_id: Option<String>,
    pub ap_create_id: Option<String>,
    pub ap_announce_id: Option<String>,
    /// The post's author, by local id. Selected where a caller needs it (the document
    /// route, for `post_to_page`'s last-resort author URL); `#[sqlx(default)]` so the
    /// queries that predate it keep decoding.
    #[sqlx(default)]
    pub user_id: Option<i64>,
    /// The post's hashtags, by name. `#[sqlx(default)]` so the three queries that
    /// load this row can opt in: the ones that do select the array, and any other
    /// caller gets an empty list instead of a decode error.
    #[sqlx(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct OutboxReplyRow {
    pub id: i64,
    pub post_id: i64,
    pub body: Option<String>,
    pub body_html: Option<String>,
    pub parent_id: Option<i64>,
    pub post_ap_id: Option<String>,
    pub parent_ap_id: Option<String>,
    pub parent_author_ap_public_url: Option<String>,
    /// The author of what this reply replies to: the parent reply's author when
    /// there is one, the post's author otherwise — `COALESCE(parent.user_id,
    /// p.user_id)`, which is pyfedi's `parent.author`
    /// (`app/shared/tasks/notes.py:89`, `:104-111`). The first recipient of the
    /// mention list, whether or not the body names anyone.
    pub parent_author_id: Option<i64>,
    pub community_ap_profile_id: Option<String>,
    pub author_ap_public_url: Option<String>,
    pub author_ap_profile_id: Option<String>,
    pub author_ap_followers_url: Option<String>,
    pub community_name: String,
    pub created_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
    pub distinguished: bool,
    pub replies_enabled: bool,
    pub ap_id: Option<String>,
    pub ap_create_id: Option<String>,
    pub ap_announce_id: Option<String>,
    /// The reply's author, by local id: the first argument of `mentions::resolve`
    /// (`app/shared/tasks/notes.py:89`). `#[sqlx(default)]` for the same reason.
    #[sqlx(default)]
    pub author_id: Option<i64>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct FollowerRow {
    pub ap_public_url: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct ModeratorRow {
    pub ap_public_url: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct SiteInfoRow {
    site_name: Option<String>,
    site_description: Option<String>,
}

#[derive(Debug, sqlx::FromRow)]
pub struct ActorKeyRow {
    pub actor_url: String,
    pub private_key: String,
    pub public_key: String,
}

// ---------------------------------------------------------------------------
// Key management
// ---------------------------------------------------------------------------

/// Ensure an actor (local user or community) has a keypair, generating one if
/// missing. Returns (private_key, public_key).
pub async fn ensure_actor_keys(
    pool: &PgPool,
    actor_url: &str,
    table: &str,
    actor_ident: i64,
) -> AppResult<(String, String)> {
    // Check the ap_key table first (per-actor key store, created by the
    // federation migration).
    let existing: Option<ActorKeyRow> = sqlx::query_as(
        "SELECT actor_url, private_key, public_key FROM ap_key WHERE actor_url = $1",
    )
    .bind(actor_url)
    .fetch_optional(pool)
    .await?;
    if let Some(row) = existing {
        return Ok((row.private_key, row.public_key));
    }

    let (private_key, public_key) = http_signature::generate_keypair()?;

    let id_col = match table {
        "user" => "id",
        "community" => "id",
        _ => "id",
    };

    let mut txn = pool.begin().await?;
    // Insert into ap_key (dedupes on unique actor_url)
    sqlx::query(
        "INSERT INTO ap_key (actor_url, private_key, public_key, created_at) VALUES ($1, $2, $3, NOW()) ON CONFLICT (actor_url) DO NOTHING",
    )
    .bind(actor_url)
    .bind(&private_key)
    .bind(&public_key)
    .execute(&mut *txn)
    .await?;
    // Mirror the public key onto the actor row. The `table` param for users
    // is passed as "user" from callers (e.g. provision_local_actor), so the
    // reserved word must be quoted here.
    let quoted_table = if table == "user" { "\"user\"" } else { table };
    let sql = format!(
        "UPDATE {} SET public_key = $1 WHERE {} = $2",
        quoted_table, id_col
    );
    sqlx::query(&sql)
        .bind(&public_key)
        .bind(actor_ident)
        .execute(&mut *txn)
        .await?;
    txn.commit().await?;

    // Return the freshly generated keypair
    Ok((private_key, public_key))
}

/// Fetch the keypair for an actor URL from ap_key (None if not present).
pub async fn actor_key(pool: &PgPool, actor_url: &str) -> AppResult<Option<(String, String)>> {
    let row: Option<ActorKeyRow> = sqlx::query_as(
        "SELECT actor_url, private_key, public_key FROM ap_key WHERE actor_url = $1",
    )
    .bind(actor_url)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.private_key, r.public_key)))
}

/// Provision a keypair + AP identity for a newly-created local actor.
/// Kind is "user" or "community". Generates the RSA keypair, stores it in
/// `ap_key`, mirrors the public key onto the actor row, and fills the
/// `ap_profile_id` / `ap_public_url` / `ap_inbox_url` identity fields if
/// they are not already set.
pub async fn provision_local_actor(pool: &PgPool, kind: &str, id: i64) -> AppResult<()> {
    let base = base_url();
    let (actor_url, preferred): (String, String) = if kind == "community" {
        let name: String = sqlx::query_scalar("SELECT name FROM community WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await?;
        (format!("{}/c/{}", base, name), name)
    } else {
        let name: String = sqlx::query_scalar("SELECT user_name FROM \"user\" WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await?;
        (format!("{}/u/{}", base, name), name)
    };

    let table = if kind == "community" {
        "community"
    } else {
        "\"user\""
    };

    // Set identity fields (ap_profile_id etc.) if not already set
    let sql = format!(
        "UPDATE {} SET \
             ap_profile_id = COALESCE(ap_profile_id, $1), \
             ap_public_url = COALESCE(ap_public_url, $1), \
             ap_inbox_url = COALESCE(ap_inbox_url, $2), \
             ap_preferred_username = COALESCE(ap_preferred_username, $3) \
         WHERE id = $4",
        table
    );
    sqlx::query(&sql)
        .bind(&actor_url)
        .bind(format!("{}/inbox", actor_url))
        .bind(&preferred)
        .bind(id)
        .execute(pool)
        .await?;

    // Ensure keypair exists (mirrors the public key onto the actor row)
    ensure_actor_keys(
        pool,
        &actor_url,
        if kind == "community" {
            "community"
        } else {
            "user"
        },
        id,
    )
    .await?;
    Ok(())
}

/// The URL this instance publishes for a local user — `ap_public_url` when the row
/// has one, then `ap_profile_id`, and finally `{base}/u/{user_name}`.
///
/// Three columns can name the same actor and different writers fill different ones
/// (`provision_local_actor` fills all three, a directly-provisioned fixture only the
/// name). An empty string means the user does not exist.
pub async fn user_public_url_for_id(pool: &PgPool, user_id: i64) -> AppResult<String> {
    let row: Option<(Option<String>, Option<String>, String)> = sqlx::query_as(
        "SELECT ap_public_url, ap_profile_id, user_name FROM \"user\" WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some((public_url, profile_id, name)) = row else {
        return Ok(String::new());
    };
    if let Some(url) = public_url.filter(|u| !u.is_empty()) {
        return Ok(url);
    }
    if let Some(url) = profile_id.filter(|u| !u.is_empty()) {
        return Ok(url);
    }
    Ok(format!("{}/u/{}", base_url(), name))
}

/// The `user.id` an actor URL names, local or remote. `ap_profile_id` is the column
/// registration freezes the URL into; `ap_id` is the `name@domain` form a remote actor
/// stores. Both are compared case-insensitively because a peer may publish either
/// case and the column holds what the peer sent.
pub async fn user_id_by_ap_id(pool: &PgPool, ap_id: &str) -> AppResult<Option<i64>> {
    let url = ap_id.trim().to_lowercase();
    Ok(sqlx::query_scalar(
        r#"SELECT id FROM "user"
           WHERE deleted = FALSE AND (LOWER(ap_profile_id) = $1 OR LOWER(ap_id) = $1 OR LOWER(ap_public_url) = $1)
           LIMIT 1"#,
    )
    .bind(&url)
    .fetch_optional(pool)
    .await?)
}

/// Find a local actor row by URL, returning (kind, id, name, ap_profile_id).
pub async fn find_local_actor_by_url(
    pool: &PgPool,
    url: &str,
) -> AppResult<Option<(String, i64, String)>> {
    // users first
    let user: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, user_name FROM \"user\" WHERE ap_profile_id = $1 AND ap_id IS NULL AND deleted = FALSE",
    )
    .bind(url)
    .fetch_optional(pool)
    .await?;
    if let Some((id, name)) = user {
        return Ok(Some(("user".to_string(), id, name)));
    }
    // Also match local actors whose ap_profile_id was set by
    // provision_local_actor (ap_profile_id = ap_public_url, ap_id NULL).
    let local_user: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, user_name FROM \"user\" WHERE ap_profile_id = $1 AND deleted = FALSE",
    )
    .bind(url)
    .fetch_optional(pool)
    .await?;
    if let Some((id, name)) = local_user {
        return Ok(Some(("user".to_string(), id, name)));
    }
    let community: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, name FROM community WHERE ap_profile_id = $1 AND ap_id IS NULL AND banned = FALSE",
    )
    .bind(url)
    .fetch_optional(pool)
    .await?;
    if let Some((id, name)) = community {
        return Ok(Some(("community".to_string(), id, name)));
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Object rendering (pyfedi util.py post_to_page / comment_model_to_json)
// ---------------------------------------------------------------------------

/// A poll as a peer needs it. Loaded by the caller so the renderer stays pure, and so the two
/// list callers (the outbox and a community's featured collection) can load every post's poll in
/// two queries rather than two per post.
///
/// Upstream renders this inline on the Question (`app/activitypub/util.py:184-202`) and keys the
/// branch on `post.type == POST_TYPE_POLL`. This schema has no post-type column: a poll *is* the
/// `poll` row attached to the post, so "the row exists" is the same question asked by another
/// route.
#[derive(Debug, Clone)]
pub struct PollForActivity {
    /// `single` or `multiple` (`poll.mode`, TEXT since `migrations/015_poll_mode_text.sql`):
    /// upstream's `oneOf` is the single case and everything else is `anyOf`.
    pub mode: String,
    pub end_poll: Option<DateTime<Utc>>,
    /// Upstream's `Poll.total_votes()` (`models.py:3738`): the SUM of the choices' counts. For a
    /// multi-choice poll that is votes, not distinct voters — upstream's meaning, kept.
    pub voters_count: i64,
    pub choices: Vec<PollChoiceForActivity>,
}

#[derive(Debug, Clone)]
pub struct PollChoiceForActivity {
    pub body: String,
    /// `poll_choice.vote_count`, which `poll::cast_votes` recomputes from `poll_choice_vote` on
    /// every vote, local or inbound — one writer, one invariant, and it is also what the poll's
    /// own read API returns.
    pub vote_count: i64,
}

/// Every post's poll, keyed by post id: one query for the polls, one for their choices.
///
/// Upstream orders choices by `sort_order`; this schema has no such column (see
/// `migrations/000_clean_schema.sql:996`), and `id` is the insertion order, which is the order
/// the creator gave — the same sequence by another name.
pub async fn polls_for_posts(pool: &PgPool, post_ids: &[i64]) -> AppResult<HashMap<i64, PollForActivity>> {
    if post_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let polls: Vec<(i64, String, Option<DateTime<Utc>>)> =
        sqlx::query_as("SELECT post_id, mode, end_poll FROM poll WHERE post_id = ANY($1)")
            .bind(post_ids)
            .fetch_all(pool)
            .await?;
    if polls.is_empty() {
        return Ok(HashMap::new());
    }
    let choices: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT post_id, body, vote_count::bigint AS vote_count FROM poll_choice WHERE post_id = ANY($1) ORDER BY post_id, id",
    )
    .bind(post_ids)
    .fetch_all(pool)
    .await?;

    let mut polls_by_post: HashMap<i64, PollForActivity> = HashMap::new();
    for (post_id, mode, end_poll) in polls {
        let mine: Vec<PollChoiceForActivity> = choices
            .iter()
            .filter(|(pid, _, _)| *pid == post_id)
            .map(|(_, body, vote_count)| PollChoiceForActivity {
                body: body.clone(),
                vote_count: *vote_count,
            })
            .collect();
        let voters_count = mine.iter().map(|choice| choice.vote_count).sum();
        polls_by_post.insert(
            post_id,
            PollForActivity { mode, end_poll, voters_count, choices: mine },
        );
    }
    Ok(polls_by_post)
}

/// Render a post as an ActivityStreams Page (pyfedi's `post_to_page`), or — when the post has a
/// poll — as the Question upstream renders for one (`app/activitypub/util.py:184-202`).
pub fn post_to_page(
    post: &OutboxPostRow,
    author_ap_url: &str,
    community_ap_url: &str,
    poll: Option<&PollForActivity>,
) -> Value {
    let base = base_url();
    let content = post.body_html.clone().unwrap_or_default();
    let mut page = json!({
        "type": "Page",
        "id": document_id(post.ap_id.as_deref(), post.id, "post", &base),
        "context": format!("{}/post/{}/context", base, post.id),
        "attributedTo": author_ap_url,
        "to": [
            community_ap_url,
            PUBLIC_COLLECTION
        ],
        "name": post.title,
        "cc": [],
        "content": content,
        "mediaType": "text/html",
        "source": {"content": post.body.clone().unwrap_or_default(), "mediaType": "text/markdown"},
        "attachment": [],
        "commentsEnabled": post.comments_enabled,
        "sensitive": post.nsfw || post.nsfl,
        "published": ap_datetime(&post.posted_at),
        "stickied": post.sticky,
        "audience": community_ap_url,
        "tag": post.tags.iter()
            .map(|name| json!({"type": "Hashtag", "name": format!("#{}", name)}))
            .collect::<Vec<_>>(),
        "replies": format!("{}/post/{}/replies", base, post.id),
        "interactionPolicy": {
            "canQuote": {
                "automaticApproval": [PUBLIC_COLLECTION]
            }
        },
        // Upstream mutates the built dict for a poll (`util.py:184-202`), and so does this: the
        // Question keeps every other field a Page carries, including the `replies` collection.
        "url": format!("{}/post/{}", base, post.id),
    });
    if let Some(edited) = post.edited_at {
        page["updated"] = json!(ap_datetime(&edited));
    }
    if post.indexable {
        page["searchableBy"] = json!(PUBLIC_COLLECTION);
    }
    if let Some(url) = &post.url {
        page["attachment"] = json!([{"href": url, "type": "Link"}]);
    }
    if let Some(poll) = poll {
        // A Question's content is the title and then the body, and its `name` is *removed*
        // (`util.py:187`) — upstream's choice, kept as-is.
        page["type"] = json!("Question");
        if let Some(object) = page.as_object_mut() {
            object.remove("name");
        }
        page["content"] = json!(format!("<p>{}</p>{}", post.title, content));
        if let Some(end_poll) = &poll.end_poll {
            page["endTime"] = json!(ap_datetime(end_poll));
        }
        page["votersCount"] = json!(poll.voters_count);
        // The vote count lives in `replies.totalItems` of each choice (`util.py:192-199`): the
        // shape Lemmy and Mastodon read a vote from.
        let choices = poll
            .choices
            .iter()
            .map(|choice| {
                json!({
                    "type": "Note",
                    "name": choice.body,
                    "replies": {"type": "Collection", "totalItems": choice.vote_count}
                })
            })
            .collect::<Vec<_>>();
        if poll.mode == "single" {
            page["oneOf"] = json!(choices);
        } else {
            page["anyOf"] = json!(choices);
        }
    }
    page
}

/// Render an outbound Create/Announce activity wrapping a post
/// (pyfedi's `post_to_activity`).
pub fn post_to_activity(
    post: &OutboxPostRow,
    community_ap_url: &str,
    author_ap_url: &str,
    poll: Option<&PollForActivity>,
) -> Value {
    let base = base_url();
    let create_id = post
        .ap_create_id
        .clone()
        .unwrap_or_else(|| format!("{}/activities/create/{}", base, gibberish(15)));
    let announce_id = post
        .ap_announce_id
        .clone()
        .unwrap_or_else(|| format!("{}/activities/announce/{}", base, gibberish(15)));

    let page = post_to_page(post, author_ap_url, community_ap_url, poll);

    json!({
        "@context": activitystreams_context(),
        "actor": community_ap_url,
        "to": [PUBLIC_COLLECTION],
        "object": {
            "id": create_id,
            "actor": author_ap_url,
            "to": [PUBLIC_COLLECTION],
            "object": page,
            "cc": [community_ap_url],
            "type": "Create",
            "audience": community_ap_url
        },
        "cc": [format!("{}/followers", community_ap_url)],
        "type": "Announce",
        "id": announce_id
    })
}

/// The ActivityStreams Note for a comment.
///
/// `mentions` is the recipient list — pyfedi's `send_reply` builds it from the
/// parent's author plus every `@name@server` the body names
/// (`app/shared/tasks/notes.py:89-111`) and then uses it twice: one `Mention` per
/// recipient in `tag`, and every recipient's `public_url` appended to `cc`
/// (`:150-158`). It is a parameter because resolving it needs the database, and
/// this function is pure — `enqueue_comment_create` is the caller that resolves.
pub fn reply_to_note(reply: &OutboxReplyRow, mentions: &[MentionRecipient]) -> Value {
    let base = base_url();
    let community_ap_url = reply
        .community_ap_profile_id
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}", base, reply.community_name));
    // Where this Note belongs in the tree, in the order that answers what a peer asks:
    //
    //   * a parent that has a published id — a remote reply — is named by that id;
    //   * a *local* parent has no `ap_id` column (nothing sets one for a local reply), so it is
    //     named by the id this file publishes for it, `{base}/comment/{parent_id}` — through the
    //     same `document_id` that writes this Note's own id, so the two cannot disagree;
    //   * no parent at all means a top-level reply, and it answers the post.
    //
    // Before this the middle case fell through to the post, so every nested reply reached the
    // network as a child of the post: a peer nesting by `inReplyTo` flattened the thread to one
    // level however deep it was here. Measured on the live instance earlier: `"inReplyTo": ""`,
    // on both replies of the first thread.
    let in_reply_to = match (reply.parent_ap_id.as_deref(), reply.parent_id) {
        (Some(parent_ap_id), _) => parent_ap_id.to_string(),
        (None, Some(parent_id)) => document_id(None, parent_id, "comment", &base),
        (None, None) => document_id(reply.post_ap_id.as_deref(), reply.post_id, "post", &base),
    };
    let to = reply
        .parent_author_ap_public_url
        .clone()
        .unwrap_or_else(|| PUBLIC_COLLECTION.to_string());

    // The community and the author's followers are this port's own addressing
    // (upstream's reply Note carries `[community] + recipients`); the mentioned
    // recipients are appended to whichever set is already here.
    //
    // `ap_followers_url` is nullable and local users do not carry it, so it is derived the way
    // the four actor/collection builders in this file already derive it
    // (`:1145`, `:1789`, `:1773`): `{public_url}/followers`. Empty entries are dropped rather
    // than left in `cc`, where an unknown actor used to appear as `""`.
    let author_followers_url = reply
        .author_ap_followers_url
        .clone()
        .or_else(|| {
            reply
                .author_ap_public_url
                .as_ref()
                .map(|url| format!("{url}/followers"))
        })
        .unwrap_or_default();
    let mut cc: Vec<String> = vec![community_ap_url.clone(), author_followers_url];
    cc.extend(mentions.iter().map(|m| m.href.clone()));
    cc.retain(|url| !url.is_empty());

    let mention_tags: Vec<Value> = mentions
        .iter()
        .map(|m| json!({"type": "Mention", "href": m.href, "name": m.name}))
        .collect();

    let mut note = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            "https://w3id.org/security/v1"
        ],
        "type": "Note",
        "id": document_id(reply.ap_id.as_deref(), reply.id, "comment", &base),
        "context": format!("{}/post/{}/context", base, reply.post_id),
        // Same chain `post_page_for` uses for a post's author, and for the same reason: a
        // document that names nobody is worse than one naming a URL that may not resolve.
        "attributedTo": reply
            .author_ap_profile_id
            .clone()
            .or_else(|| reply.author_ap_public_url.clone())
            .unwrap_or_else(|| {
                format!("{}/u/{}", base, reply.author_id.unwrap_or_default())
            }),
        "inReplyTo": in_reply_to,
        "to": [PUBLIC_COLLECTION, to],
        "cc": cc,
        "content": reply.body_html.clone().unwrap_or_default(),
        "mediaType": "text/html",
        "source": {"content": reply.body.clone().unwrap_or_default(), "mediaType": "text/markdown"},
        "published": ap_datetime(&reply.created_at),
        "distinguished": reply.distinguished,
        "audience": community_ap_url,
        "repliesEnabled": reply.replies_enabled,
        "interactionPolicy": {
            "canQuote": {
                "automaticApproval": [PUBLIC_COLLECTION]
            }
        },
        "tag": mention_tags
    });
    if let Some(edited) = reply.edited_at {
        note["updated"] = json!(ap_datetime(&edited));
    }
    note
}

/// The full Note + Create activity for a comment (used by outboxes and when
/// announcing new comments to followers).
pub fn reply_to_activity(reply: &OutboxReplyRow, mentions: &[MentionRecipient]) -> Value {
    let base = base_url();
    let create_id = reply
        .ap_create_id
        .clone()
        .unwrap_or_else(|| format!("{}/activities/create/{}", base, gibberish(15)));
    let note = reply_to_note(reply, mentions);
    json!({
        "@context": activitystreams_context(),
        "id": create_id,
        "type": "Create",
        "actor": reply.author_ap_public_url.clone().unwrap_or_default(),
        "to": [PUBLIC_COLLECTION],
        "object": note,
        "cc": [reply.community_ap_profile_id.clone().unwrap_or_default()]
    })
}

// ── Enqueue helpers — called from local handlers so new content and
//    interactions are federated out. Each renders the appropriate activity
//    and enqueues it to the author's followers' inboxes via send_queue. ──

/// Enqueue a Create/Announce activity for a newly-created post. The activity
/// is delivered to all remote followers of the post's community.
pub async fn post_row_by_id(pool: &PgPool, post_id: i64) -> AppResult<Option<OutboxPostRow>> {
    Ok(sqlx::query_as::<_, OutboxPostRow>(
        r#"
        SELECT
            p.id, p.title, p.body, p.body_html, p.url, p.slug,
            p.type AS type_, p.nsfw, p.nsfl, p.sticky, p.comments_enabled,
            p.ai_generated, p.indexable, p.posted_at, p.edited_at,
            p.community_id, c.name AS community_name,
            c.ap_profile_id AS community_ap_profile_id,
            u.ap_public_url AS author_ap_public_url,
            u.ap_profile_id AS author_ap_profile_id,
            p.user_id,
            p.ap_id, p.ap_create_id, p.ap_announce_id,
            COALESCE((SELECT array_agg(t.name ORDER BY t.name)
                      FROM post_tag pt JOIN tag t ON t.id = pt.tag_id
                      WHERE pt.post_id = p.id), ARRAY[]::text[]) AS tags
        FROM post p
        JOIN community c ON c.id = p.community_id
        LEFT JOIN "user" u ON u.id = p.user_id
        WHERE p.id = $1 AND p.deleted = FALSE
        "#,
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?)
}

/// The Page this instance publishes for a post, with the author and community URLs resolved.
///
/// One definition, for the delivery path, the outbox and `GET /post/{id}`: the document a peer
/// receives must be byte-identical to the document it can fetch, and the only way to keep that
/// true is for both to render the same row through the same function.
pub fn post_page_for(
    post: &OutboxPostRow,
    fallback_author_id: i64,
    poll: Option<&PollForActivity>,
) -> Value {
    let base = base_url();
    // The author's canonical actor URL, then the id form: `{base}/u/{id}` is a last resort
    // that a live post cannot reach (a local author always has `ap_profile_id`).
    let author_ap_url = post
        .author_ap_profile_id
        .clone()
        .or_else(|| post.author_ap_public_url.clone())
        .unwrap_or_else(|| format!("{}/u/{}", base, post.user_id.unwrap_or(fallback_author_id)));
    let community_ap_url = post
        .community_ap_profile_id
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}", base, post.community_name));
    post_to_page(post, &author_ap_url, &community_ap_url, poll)
}

/// Enqueue a Create/Announce activity for a newly-created post. The activity
/// is delivered to all remote followers of the post's community.
pub async fn enqueue_post_create(pool: &PgPool, author_id: i64, post_id: i64) -> AppResult<()> {
    let Some(post) = post_row_by_id(pool, post_id).await? else {
        return Ok(());
    };

    let base = base_url();
    let community_ap_url = post
        .community_ap_profile_id
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}", base, post.community_name));
    let author_ap_url = post
        .author_ap_profile_id
        .clone()
        .or_else(|| post.author_ap_public_url.clone())
        .unwrap_or_else(|| format!("{}/u/{}", base, author_id));

    // Deliver to the community's remote followers (posting into a community
    // announces to the community's followers, matching pyfedi).
    let polls = polls_for_posts(pool, &[post.id]).await?;
    let activity = post_to_activity(&post, &community_ap_url, &author_ap_url, polls.get(&post.id));
    enqueue_to_community_followers(pool, post.community_id, &activity).await?;
    Ok(())
}

/// Enqueue a Create activity for a newly-created comment to the author's
/// followers.
/// The id an object is published and served under: its own `ap_id` when it has one, else
/// `{base}/{kind}/{id}`.
///
/// One definition, because three callers must agree on it: the document builders write it into
/// the object (`post_to_page` `:434`, `reply_to_note` `:566`), the routes serve it
/// (`GET /post/{id}`, `GET /comment/{id}`) and the `/context` collection lists it. When the
/// fragments disagreed, the instance published ids it could not serve — which is exactly the
/// defect Round 55 closed, in one line.
pub fn document_id(ap_id: Option<&str>, local_id: i64, kind: &str, base: &str) -> String {
    match ap_id {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => format!("{}/{}/{}", base, kind, local_id),
    }
}

/// The reply row both loaders decode: one column list, so a `/replies` item and the document at
/// `/comment/{id}` cannot be built from different projections.
const REPLY_ROW_SELECT: &str = r#"
        SELECT
            pr.id, pr.post_id, pr.body, pr.body_html, pr.parent_id,
            p.ap_id AS post_ap_id,
            parent.ap_id AS parent_ap_id,
            pu.ap_public_url AS parent_author_ap_public_url,
            COALESCE(parent.user_id, p.user_id) AS parent_author_id,
            c.ap_profile_id AS community_ap_profile_id,
            u.ap_public_url AS author_ap_public_url,
            u.ap_profile_id AS author_ap_profile_id,
            u.ap_followers_url AS author_ap_followers_url,
            c.name AS community_name,
            pr.created_at, pr.edited_at, pr.distinguished, pr.replies_enabled,
            pr.ap_id, pr.ap_create_id, pr.ap_announce_id,
            pr.user_id AS author_id
        FROM post_reply pr
        JOIN post p ON p.id = pr.post_id
        JOIN community c ON c.id = pr.community_id
        LEFT JOIN "user" u ON u.id = pr.user_id
        LEFT JOIN post_reply parent ON parent.id = pr.parent_id
        LEFT JOIN "user" pu ON pu.id = parent.user_id
"#;

pub async fn reply_row_by_id(pool: &PgPool, reply_id: i64) -> AppResult<Option<OutboxReplyRow>> {
    let sql = format!("{} WHERE pr.id = $1 AND pr.deleted = FALSE", REPLY_ROW_SELECT);
    Ok(sqlx::query_as::<_, OutboxReplyRow>(&sql)
        .bind(reply_id)
        .fetch_optional(pool)
        .await?)
}

/// A post's live replies, oldest first, capped the way upstream caps them
/// (`app/activitypub/util.py:227`: `.limit(2000)`).
pub async fn reply_rows_for_post(pool: &PgPool, post_id: i64) -> AppResult<Vec<OutboxReplyRow>> {
    let sql = format!(
        "{} WHERE pr.post_id = $1 AND pr.deleted = FALSE ORDER BY pr.created_at LIMIT 2000",
        REPLY_ROW_SELECT
    );
    Ok(sqlx::query_as::<_, OutboxReplyRow>(&sql)
        .bind(post_id)
        .fetch_all(pool)
        .await?)
}

/// The recipients of a reply, resolved once: the parent's author plus every handle the body
/// names. pyfedi's `send_reply` resolves them before it renders anything
/// (`app/shared/tasks/notes.py:89-117`) and then uses the list twice — one `Mention` per
/// recipient and every recipient in `cc` — so the Note's renderer takes it as an argument.
pub async fn resolve_reply_mentions(
    pool: &PgPool,
    reply: &OutboxReplyRow,
    fallback_author_id: i64,
) -> AppResult<Vec<MentionRecipient>> {
    crate::mentions::resolve(
        pool,
        reply.body.as_deref().unwrap_or(""),
        reply.author_id.unwrap_or(fallback_author_id),
        reply.parent_author_id,
    )
    .await
}

/// Enqueue a Create activity for a newly-created comment to the author's
/// followers.
pub async fn enqueue_comment_create(pool: &PgPool, author_id: i64, reply_id: i64) -> AppResult<()> {
    let Some(reply) = reply_row_by_id(pool, reply_id).await? else {
        return Ok(());
    };

    // Fills the Note's `Mention` tags and its `cc`, and — below — the extra inboxes the
    // followers delivery does not necessarily reach.
    let mentions = resolve_reply_mentions(pool, &reply, author_id).await?;

    let activity = reply_to_activity(&reply, &mentions);
    enqueue_reply_recipients(pool, author_id, &activity, &mentions).await
}

/// Who holds a reply: the author's remote followers, and a copy to each *remote* mentioned
/// recipient, whose inbox the followers delivery does not necessarily reach
/// (`notes.py:224-227`: "send copy of the Create to anyone else Mentioned in reply, but not on
/// an instance that's already sent to"). Upstream skips instances it has already addressed by
/// domain; this dedupes by inbox within the call, so a mentioned user who also follows the
/// author may receive the activity twice. A receiver treats the repeat as the same object, not
/// as a second comment.
///
/// One definition for the create, the edit and the delete: all three must reach exactly the
/// people who hold the original, or an edited reply is stale on one instance and deleted on
/// another.
async fn enqueue_reply_recipients(
    pool: &PgPool,
    author_id: i64,
    activity: &Value,
    mentions: &[MentionRecipient],
) -> AppResult<()> {
    enqueue_to_user_followers(pool, author_id, activity).await?;

    let mut delivered: Vec<&str> = Vec::new();
    for recipient in mentions {
        if recipient.is_local {
            continue; // a local recipient is notified in-process, never POSTed to
        }
        let Some(inbox) = recipient.inbox_url.as_deref() else {
            continue; // a remote actor whose inbox this instance has never seen
        };
        if inbox.is_empty() || delivered.contains(&inbox) {
            continue;
        }
        delivered.push(inbox);
        enqueue_to_inbox(pool, inbox, activity).await?;
    }
    Ok(())
}

fn new_activity_id(kind: &str) -> String {
    format!("{}/activities/{}/{}", base_url(), kind, gibberish(15))
}

/// `Update` for an edited post. The object is the Page document the original was announced with,
/// so the object id is unchanged and a peer replaces its copy. The actor is the post's author —
/// the `Update` is theirs — while the recipients are the community's remote followers, exactly
/// the set the `Create` reached.
pub async fn enqueue_post_update(pool: &PgPool, post_id: i64) -> AppResult<()> {
    let Some(post) = post_row_by_id(pool, post_id).await? else {
        return Ok(());
    };
    let base = base_url();
    let author_ap_url = post
        .author_ap_profile_id
        .clone()
        .or_else(|| post.author_ap_public_url.clone())
        .unwrap_or_default();
    let community_ap_url = post
        .community_ap_profile_id
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}", base, post.community_name));

    let polls = polls_for_posts(pool, &[post.id]).await?;
    let page = post_to_page(&post, &author_ap_url, &community_ap_url, polls.get(&post.id));
    let activity = json!({
        "@context": activitystreams_context(),
        "id": new_activity_id("update"),
        "type": "Update",
        "actor": author_ap_url,
        "to": [PUBLIC_COLLECTION],
        "cc": [community_ap_url],
        "object": page
    });
    enqueue_to_community_followers(pool, post.community_id, &activity).await
}

/// `Delete` for a removed post: the object is the id the peer holds.
///
/// Called while the row is still live — `delete_post` soft-deletes after it — because this reads
/// the post through the same row query the `Create` used. The author's and the community's
/// published URLs come from that query's joins and are not columns of `post`: a hand-written
/// SELECT of them is a column that does not exist, and the route answers 500 "Database error".
pub async fn enqueue_post_delete(pool: &PgPool, post_id: i64) -> AppResult<()> {
    let Some(post) = post_row_by_id(pool, post_id).await? else {
        return Ok(());
    };
    let base = base_url();
    let author_ap_url = post
        .author_ap_profile_id
        .clone()
        .or_else(|| post.author_ap_public_url.clone())
        .unwrap_or_default();
    let community_ap_url = post
        .community_ap_profile_id
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}", base, post.community_name));
    let activity = json!({
        "@context": activitystreams_context(),
        "id": new_activity_id("delete"),
        "type": "Delete",
        "actor": author_ap_url,
        "to": [PUBLIC_COLLECTION],
        "cc": [community_ap_url],
        "object": document_id(post.ap_id.as_deref(), post.id, "post", &base)
    });
    enqueue_to_community_followers(pool, post.community_id, &activity).await
}

/// `Update` for an edited reply, to the same recipients the `Create` reached.
pub async fn enqueue_comment_update(pool: &PgPool, author_id: i64, reply_id: i64) -> AppResult<()> {
    let Some(reply) = reply_row_by_id(pool, reply_id).await? else {
        return Ok(());
    };
    let mentions = resolve_reply_mentions(pool, &reply, author_id).await?;
    let note = reply_to_note(&reply, &mentions);
    let activity = json!({
        "@context": activitystreams_context(),
        "id": new_activity_id("update"),
        "type": "Update",
        "actor": reply.author_ap_public_url.clone().unwrap_or_default(),
        "to": [PUBLIC_COLLECTION],
        "cc": [reply.community_ap_profile_id.clone().unwrap_or_default()],
        "object": note
    });
    enqueue_reply_recipients(pool, author_id, &activity, &mentions).await
}

/// `Delete` for a removed reply: the Note's own id goes to the same recipients the `Create`
/// reached, mentions included — recomputed from the body while it is still there, because
/// `delete_comment` soft-deletes after this runs. Same reason as `enqueue_post_delete` for reading
/// through `reply_row_by_id` rather than a hand-written SELECT.
pub async fn enqueue_comment_delete(pool: &PgPool, author_id: i64, reply_id: i64) -> AppResult<()> {
    let Some(reply) = reply_row_by_id(pool, reply_id).await? else {
        return Ok(());
    };
    let mentions = resolve_reply_mentions(pool, &reply, author_id).await?;
    let base = base_url();
    let activity = json!({
        "@context": activitystreams_context(),
        "id": new_activity_id("delete"),
        "type": "Delete",
        "actor": reply.author_ap_public_url.clone().unwrap_or_default(),
        "to": [PUBLIC_COLLECTION],
        "cc": [reply.community_ap_profile_id.clone().unwrap_or_default()],
        "object": document_id(reply.ap_id.as_deref(), reply.id, "comment", &base)
    });
    enqueue_reply_recipients(pool, author_id, &activity, &mentions).await
}

/// The local community with this id, or none: a community mirrored from a peer is not ours to
/// announce changes for, and an edit of one is applied by its own instance.
pub async fn local_community_by_id(
    pool: &PgPool,
    community_id: i64,
) -> AppResult<Option<CommunityActorRow>> {
    sqlx::query_as::<_, CommunityActorRow>("SELECT * FROM community WHERE id = $1 AND ap_id IS NULL")
        .bind(community_id)
        .fetch_optional(pool)
        .await
        .map_err(Into::into)
}

/// `Update` for an edited community — signed as the community itself, because that is the actor a
/// peer follows, and carrying the same Group document `GET /c/{name}` serves.
pub async fn enqueue_community_update(pool: &PgPool, community_id: i64) -> AppResult<()> {
    let Some(community) = local_community_by_id(pool, community_id).await? else {
        return Ok(());
    };
    let base = base_url();
    let actor = community
        .ap_public_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}", base, community.name));
    let group = community_actor_document(pool, &community).await?;
    let activity = json!({
        "@context": activitystreams_context(),
        "id": new_activity_id("update"),
        "type": "Update",
        "actor": actor,
        "to": [PUBLIC_COLLECTION],
        "object": group
    });
    enqueue_to_community_followers(pool, community_id, &activity).await
}

/// `Delete` for a removed community: the object is the id its followers hold it under. No liveness
/// filter for the reason `enqueue_post_delete` gives — the deletion is why it is being sent.
pub async fn enqueue_community_delete(pool: &PgPool, community_id: i64) -> AppResult<()> {
    let row: Option<(Option<String>, String)> =
        sqlx::query_as("SELECT ap_public_url, name FROM community WHERE id = $1")
            .bind(community_id)
            .fetch_optional(pool)
            .await?;
    let Some((ap_public_url, name)) = row else {
        return Ok(());
    };
    let base = base_url();
    let object = ap_public_url.unwrap_or_else(|| format!("{}/c/{}", base, name));
    let activity = json!({
        "@context": activitystreams_context(),
        "id": new_activity_id("delete"),
        "type": "Delete",
        "actor": object,
        "to": [PUBLIC_COLLECTION],
        "object": object
    });
    enqueue_to_community_followers(pool, community_id, &activity).await
}

/// Enqueue a Like or Undo-Like activity for a post vote.
pub async fn enqueue_post_vote(
    pool: &PgPool,
    voter_id: i64,
    post_id: i64,
    value: i32,
) -> AppResult<()> {
    let post: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        r#"
        SELECT COALESCE(u.ap_inbox_url, ''), p.ap_id
        FROM post p
        LEFT JOIN "user" u ON u.id = p.user_id
        WHERE p.id = $1
        "#,
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?;
    let Some((target_ap, object_ap)) = post else {
        return Ok(());
    };
    let target_ap = target_ap.unwrap_or_default();
    let object_ap = object_ap.unwrap_or_default();
    if target_ap.is_empty() || object_ap.is_empty() {
        return Ok(());
    }
    let actor_url = local_actor_url(pool, voter_id).await?;
    let activity = if value > 0 {
        json!({
            "@context": activitystreams_context(),
            "id": format!("{}/activities/like/{}", base_url(), gibberish(15)),
            "type": "Like",
            "actor": actor_url,
            "to": [target_ap],
            "object": object_ap
        })
    } else {
        json!({
            "@context": activitystreams_context(),
            "id": format!("{}/activities/undo/{}", base_url(), gibberish(15)),
            "type": "Undo",
            "actor": actor_url,
            "to": [target_ap],
            "object": {
                "type": "Like",
                "actor": actor_url,
                "object": object_ap
            }
        })
    };
    enqueue_to_inbox(pool, &target_ap, &activity).await?;
    Ok(())
}

/// Enqueue a Like or Undo-Like activity for a comment vote.
pub async fn enqueue_comment_vote(
    pool: &PgPool,
    voter_id: i64,
    comment_id: i64,
    value: i32,
) -> AppResult<()> {
    let comment: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        r#"
        SELECT COALESCE(u.ap_inbox_url, ''), pr.ap_id
        FROM post_reply pr
        LEFT JOIN "user" u ON u.id = pr.user_id
        WHERE pr.id = $1
        "#,
    )
    .bind(comment_id)
    .fetch_optional(pool)
    .await?;
    let Some((target_ap, object_ap)) = comment else {
        return Ok(());
    };
    let target_ap = target_ap.unwrap_or_default();
    let object_ap = object_ap.unwrap_or_default();
    if target_ap.is_empty() || object_ap.is_empty() {
        return Ok(());
    }
    let actor_url = local_actor_url(pool, voter_id).await?;
    let activity = if value > 0 {
        json!({
            "@context": activitystreams_context(),
            "id": format!("{}/activities/like/{}", base_url(), gibberish(15)),
            "type": "Like",
            "actor": actor_url,
            "to": [target_ap],
            "object": object_ap
        })
    } else {
        json!({
            "@context": activitystreams_context(),
            "id": format!("{}/activities/undo/{}", base_url(), gibberish(15)),
            "type": "Undo",
            "actor": actor_url,
            "to": [target_ap],
            "object": {
                "type": "Like",
                "actor": actor_url,
                "object": object_ap
            }
        })
    };
    enqueue_to_inbox(pool, &target_ap, &activity).await?;
    Ok(())
}

/// Enqueue a Follow activity when a local user follows a remote actor.
pub async fn enqueue_follow(pool: &PgPool, user_id: i64, target: &str) -> AppResult<()> {
    enqueue_follow_to(pool, user_id, target, TargetKind::User).await
}

/// What kind of remote actor a Follow names.
///
/// Upstream has two different Follows and they are not the same message:
///
/// * a **user** follow — `app/activitypub/routes.py:912`, sent to the user's
///   inbox, object is the user's own actor url;
/// * a **community** follow — `app/community/routes.py:884-893`, sent to the
///   *community's* inbox, object is the *community's* actor url.
///
/// Both name the same local user as `actor` and are signed with that user's
/// key, but they go to different inboxes and name different objects. A single
/// helper that guessed the target kind would send a community follow to the
/// user's personal inbox, where nobody is listening for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    User,
    Community,
}

/// The remote actor a Follow/Undo names: where to deliver it, and what the
/// `object` is.
struct FollowTarget {
    inbox: String,
    object_url: String,
}

/// Resolve the inbox and actor url of a remote target by its actor url.
///
/// **Two columns hold the peer's identity and they are not interchangeable.**
/// `ap_profile_id` is the port's *matching key*: every insert lowercases it
/// (`upsert_remote_actor` binds `actor_id.to_lowercase()` into `ap_id` and
/// `ap_profile_id`), which is why every lookup in this file lowercases the url it
/// searches for. `ap_public_url` is the url **the peer published**, case intact —
/// it is the only column holding the peer's own words, and the `object` of a
/// Follow has to be that, or a peer with a case-sensitive id will not recognise
/// the relationship it is being asked to accept.
///
/// So: match on the lowercased key, name the original.
async fn resolve_follow_target(
    pool: &PgPool,
    target: &str,
    kind: TargetKind,
) -> Option<FollowTarget> {
    let key = target.to_lowercase();
    let (inbox, object_url): (Option<String>, Option<String>) = match kind {
        TargetKind::User => sqlx::query_as(
            r#"
            SELECT ap_inbox_url, COALESCE(ap_public_url, ap_profile_id) FROM "user"
            WHERE ap_profile_id = $1 AND ap_id IS NOT NULL
            "#,
        )
        .bind(&key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()?,
        TargetKind::Community => sqlx::query_as(
            r#"
            SELECT ap_inbox_url, COALESCE(ap_public_url, ap_profile_id) FROM community
            WHERE ap_profile_id = $1 AND ap_id IS NOT NULL
            "#,
        )
        .bind(&key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()?,
    };
    let inbox = inbox?;
    if inbox.is_empty() {
        return None;
    }
    // The object of the Follow is the target's own actor url. Fall back to what
    // the caller asked us to follow, which is the same string the peer
    // published in every case we have seen.
    Some(FollowTarget {
        inbox,
        object_url: object_url.unwrap_or_else(|| target.to_string()),
    })
}

/// Enqueue a `Follow` of a remote user or community, as a local user.
///
/// Upstream's shape (community follow, `app/community/routes.py:884-893`):
///
/// ```json
/// {"actor": <user>, "to": [<community>], "object": <community>, "type": "Follow",
///  "id": "<base>/activities/follow/<uuid>"}
/// ```
///
/// The `id` must be **stable for the lifetime of the relationship**: upstream
/// reuses the join request's uuid so that the later `Undo{Follow}` can name the
/// same `Follow` it is undoing, and a peer that has already accepted the Follow
/// can match the Undo to it. A fresh random id per call would leave the peer
/// holding a Follow it cannot later retract.
pub async fn enqueue_follow_to(
    pool: &PgPool,
    user_id: i64,
    target: &str,
    kind: TargetKind,
) -> AppResult<()> {
    let Some(t) = resolve_follow_target(pool, target, kind).await else {
        // Not a remote actor of that kind, or it has no inbox. Nothing to say.
        return Ok(());
    };
    let actor_url = local_actor_url(pool, user_id).await?;
    let activity = json!({
        "@context": activitystreams_context(),
        "id": format!("{}/activities/follow/{}", base_url(), gibberish(15)),
        "type": "Follow",
        "actor": actor_url,
        "to": [t.object_url],
        "object": t.object_url
    });
    enqueue_to_inbox(pool, &t.inbox, &activity).await?;
    Ok(())
}

/// Enqueue an `Undo` of a Follow, as a local user.
///
/// Upstream sends one when a user leaves a community
/// (`app/community/routes.py:953`) and when a user unfollows
/// (`app/shared/tasks/follows.py:145`). The shape nests the **original
/// Follow** as the `object` — not the target's url — so the peer can tell
/// *which* relationship is being withdrawn:
///
/// ```json
/// {"id": "<base>/activities/undo/<uuid>", "type": "Undo",
///  "actor": <user>, "object": {<the Follow activity>},
///  "@context": ..., "to": [<community>]}
/// ```
///
/// The nested Follow carries its own `id`. Upstream's is the join request's
/// uuid (`app/community/routes.py:145` in `follows.py`); the port has no join
/// request row for a *user* follow, so the id is derived from the relationship
/// itself — deterministic, so the same Undo for the same pair has the same id
/// and the peer sees one retraction rather than a stream of them.
pub async fn enqueue_undo_follow(
    pool: &PgPool,
    user_id: i64,
    target: &str,
    kind: TargetKind,
) -> AppResult<()> {
    let Some(t) = resolve_follow_target(pool, target, kind).await else {
        return Ok(());
    };
    let actor_url = local_actor_url(pool, user_id).await?;
    let follow = json!({
        "id": format!("{}/activities/follow/{}", base_url(), follow_id_slug(&actor_url, &t.object_url)),
        "type": "Follow",
        "actor": actor_url,
        "to": [t.object_url],
        "object": t.object_url
    });
    let undo = json!({
        "@context": activitystreams_context(),
        "id": format!("{}/activities/undo/{}", base_url(), gibberish(15)),
        "type": "Undo",
        "actor": actor_url,
        "to": [t.object_url],
        "object": follow
    });
    enqueue_to_inbox(pool, &t.inbox, &undo).await?;
    Ok(())
}

/// A short, deterministic slug for a (actor, object) pair.
///
/// Used for the `id` of the nested Follow inside an Undo: the same pair must
/// always produce the same id, so that a peer holding the Follow can match the
/// Undo to it, and so that a retried Undo is recognisable as the same one.
/// `gibberish(15)` cannot be used here — it is random per call, so two Undos
/// for the same relationship would name two different Follows, and the peer
/// would keep a Follow it was told to withdraw.
fn follow_id_slug(actor: &str, object: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    actor.hash(&mut h);
    object.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// The AP URL of a local user by id.
async fn local_actor_url(pool: &PgPool, user_id: i64) -> AppResult<String> {
    let base = base_url();
    let name: String = sqlx::query_scalar("SELECT user_name FROM \"user\" WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await?;
    Ok(format!("{}/u/{}", base, name))
}

/// The actor an outbound activity will be signed as, keyed and ready.
///
/// The rule is the activity's **own** `actor`, not the local caller: that is
/// what upstream signs with (a post's Announce carries the community and is
/// signed with the community's key, a reply's Create carries its author and is
/// signed with the author's — `app/shared/tasks/notes.py:218-229`), and it is
/// what a receiver verifies, because the signature's `keyId` names the actor.
///
/// The key is stored under **exactly** this URL, since that is the URL the
/// drain looks up; a remote actor URL is never a signer here and returns empty.
pub async fn ensure_signer_for_activity(pool: &PgPool, activity: &Value) -> AppResult<String> {
    let actor_url = activity
        .get("actor")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if actor_url.is_empty() {
        return Ok(actor_url);
    }
    let base = base_url();
    if !actor_url.starts_with(&base) {
        return Ok(String::new());
    }
    let resolved = match find_local_actor_by_url(pool, &actor_url).await? {
        Some((kind, id, _name)) => Some((kind, id)),
        None => {
            // `find_local_actor_by_url` matches on `ap_profile_id`, which an actor
            // provisioned without federation does not have; the activity's URL is
            // still the one a receiver will look up, so resolve by its shape.
            let rest = actor_url.trim_start_matches(&base).to_string();
            if let Some(name) = rest.strip_prefix("/c/") {
                sqlx::query_scalar::<_, i64>("SELECT id FROM community WHERE name = $1")
                    .bind(name)
                    .fetch_optional(pool)
                    .await?
                    .map(|id| ("community".to_string(), id))
            } else if let Some(name) = rest.strip_prefix("/u/") {
                sqlx::query_scalar::<_, i64>("SELECT id FROM \"user\" WHERE user_name = $1")
                    .bind(name)
                    .fetch_optional(pool)
                    .await?
                    .map(|id| ("user".to_string(), id))
            } else {
                None
            }
        }
    };
    if let Some((kind, id)) = resolved {
        let _ = ensure_actor_keys(pool, &actor_url, &kind, id).await?;
    }
    Ok(actor_url)
}

/// Enqueue an activity to a specific remote inbox, signed as the activity's own
/// actor.
async fn enqueue_to_inbox(pool: &PgPool, inbox_url: &str, activity: &Value) -> AppResult<()> {
    if send_queue::is_self_target(inbox_url) {
        // An activity about a local object is already applied here; posting it back
        // to ourselves is a request that can only fail and retry.
        return Ok(());
    }
    let actor_url = ensure_signer_for_activity(pool, activity).await?;
    send_queue::enqueue_activity(pool, inbox_url, activity, &actor_url).await?;
    Ok(())
}

/// Enqueue an activity to all remote followers of a community (dedupe inboxes
/// by instance sharedInbox where possible).
async fn enqueue_to_community_followers(
    pool: &PgPool,
    community_id: i64,
    activity: &Value,
) -> AppResult<()> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        r#"
        SELECT COALESCE(u.ap_inbox_url, ''), i.shared_inbox
        FROM community_member cm
        JOIN "user" u ON u.id = cm.user_id
        LEFT JOIN instance i ON i.id = u.instance_id
        WHERE cm.community_id = $1 AND u.ap_public_url IS NOT NULL
        "#,
    )
    .bind(community_id)
    .fetch_all(pool)
    .await?;
    // Every one of these is signed: an unsigned POST is refused by any peer that
    // checks signatures, which is all of them (this port's own inbox answers
    // 400 "No signature header present"). The actor is the activity's own.
    let signer = ensure_signer_for_activity(pool, activity).await?;
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (inbox, shared) in rows {
        let target = shared
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| inbox.clone());
        if target.is_empty() || send_queue::is_self_target(&target) || !seen.insert(target.clone()) {
            continue;
        }
        let _ = send_queue::enqueue_activity(pool, &target, activity, &signer).await;
    }
    Ok(())
}

/// Enqueue an activity to the author's own remote followers.
///
/// The follower set is resolved through `user_follower.user_id` rather than by
/// matching the author's `ap_followers_url`: that column is nullable, and the
/// old call site passed `unwrap_or("")`, so an author whose URL was never set
/// delivered to nobody and nothing anywhere said so.
async fn enqueue_to_user_followers(
    pool: &PgPool,
    author_id: i64,
    activity: &Value,
) -> AppResult<()> {
    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        r#"
        SELECT COALESCE(u2.ap_inbox_url, ''), i.shared_inbox
        FROM user_follower uf
        JOIN "user" u2 ON u2.id = uf.follower_id
        LEFT JOIN instance i ON i.id = u2.instance_id
        WHERE uf.user_id = $1 AND u2.ap_public_url IS NOT NULL
        "#,
    )
    .bind(author_id)
    .fetch_all(pool)
    .await?;
    let signer = ensure_signer_for_activity(pool, activity).await?;
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (inbox, shared) in rows {
        let target = shared
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| inbox.clone());
        if target.is_empty() || send_queue::is_self_target(&target) || !seen.insert(target.clone()) {
            continue;
        }
        let _ = send_queue::enqueue_activity(pool, &target, activity, &signer).await;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. GET /u/:username — User actor endpoint
// ---------------------------------------------------------------------------

pub async fn actor(
    State(pool): State<PgPool>,
    Path(username): Path<String>,
) -> AppResult<impl IntoResponse> {
    let user = sqlx::query_as::<_, UserActorRow>(
        r#"
        SELECT
            id,
            user_name,
            title,
            about,
            public_key,
            ap_preferred_username,
            ap_public_url,
            ap_followers_url,
            ap_inbox_url,
            created,
            searchable,
            indexable,
            ap_manually_approves_followers,
            bot,
            ap_id
        FROM "user"
        WHERE user_name = $1 AND deleted = FALSE AND banned = FALSE
        "#,
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User '{}' not found", username)))?;

    let base = base_url();
    let ap_username = user
        .ap_preferred_username
        .as_deref()
        .unwrap_or(&user.user_name);
    let actor_id = user
        .ap_public_url
        .unwrap_or_else(|| format!("{}/u/{}", base, user.user_name));
    let inbox_url = user
        .ap_inbox_url
        .unwrap_or_else(|| format!("{}/u/{}/inbox", base, user.user_name));
    let outbox_url = format!("{}/u/{}/outbox", base, user.user_name);
    let followers_url = user
        .ap_followers_url
        .unwrap_or_else(|| format!("{}/u/{}/followers", base, user.user_name));
    let following_url = format!("{}/u/{}/following", base, user.user_name);
    let key_id = format!("{}#main-key", actor_id);

    let public_key = match &user.public_key {
        Some(pk) if !pk.is_empty() => pk.clone(),
        _ => {
            // generate keys on demand so the actor document is always complete
            let (_priv, pubk) = ensure_actor_keys(&pool, &actor_id, "user", user.id).await?;
            pubk
        }
    };
    // ensure_actor_keys stores the key in ap_key and mirrors the public key
    // onto the user row; re-read in case the row was updated concurrently.
    let public_key = if public_key.is_empty() {
        sqlx::query_scalar("SELECT public_key FROM ap_key WHERE actor_url = $1")
            .bind(&actor_id)
            .fetch_optional(&pool)
            .await?
            .unwrap_or_default()
    } else {
        public_key
    };

    let mut person = json!({
        "@context": activitystreams_context(),
        "type": if user.bot.unwrap_or(false) { "Service" } else { "Person" },
        "id": actor_id,
        "preferredUsername": ap_username,
        "name": user.title.clone().unwrap_or_else(|| user.user_name.clone()),
        "inbox": inbox_url,
        "outbox": outbox_url,
        "following": following_url,
        "followers": followers_url,
        "discoverable": user.searchable.unwrap_or(true),
        "indexable": user.indexable.unwrap_or(true),
        "manuallyApprovesFollowers": user.ap_manually_approves_followers.unwrap_or(false),
        "publicKey": {
            "id": key_id,
            "owner": actor_id,
            "publicKeyPem": public_key
        },
        "endpoints": {
            "sharedInbox": format!("{}/inbox", base)
        },
        "published": user.created.as_ref().map(ap_datetime).unwrap_or_else(|| "2023-01-01T00:00:00Z".to_string()),
        "attachment": [],
        "tag": [],
        "icon": null,
        "image": null
    });
    if let Some(about) = &user.about {
        if !about.is_empty() {
            person["summary"] = json!(about);
            person["source"] = json!({"content": about, "mediaType": "text/markdown"});
        }
    }

    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(person),
    ))
}

// ---------------------------------------------------------------------------
// 2. GET /c/:name — Community actor endpoint
// ---------------------------------------------------------------------------

/// The community's actor document — what a peer holds a copy of.
///
/// Shared by `GET /c/{name}` and by the `Update` an edited community sends, so the document a
/// peer already has and the document it is told to replace it with are the same rendering.
pub async fn community_actor_document(
    pool: &PgPool,
    community: &CommunityActorRow,
) -> AppResult<Value> {
    let base = base_url();
    let ap_username = community
        .ap_preferred_username
        .as_deref()
        .unwrap_or(&community.name);
    let actor_id = community
        .ap_public_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}", base, community.name));
    let inbox_url = community
        .ap_inbox_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}/inbox", base, community.name));
    let outbox_url = community
        .ap_outbox_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}/outbox", base, community.name));
    let followers_url = community
        .ap_followers_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}/followers", base, community.name));
    let moderators_url = community
        .ap_moderators_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}/moderators", base, community.name));
    let featured_url = format!("{}/c/{}/featured", base, community.name);
    let key_id = format!("{}#main-key", actor_id);

    let public_key = match &community.public_key {
        Some(pk) if !pk.is_empty() => pk.clone(),
        _ => {
            let (_priv, pubk) =
                ensure_actor_keys(pool, &actor_id, "community", community.id).await?;
            pubk
        }
    };

    let mut group = json!({
        "@context": activitystreams_context(),
        "type": "Group",
        "id": actor_id,
        "preferredUsername": ap_username,
        "name": community.title.clone().unwrap_or_else(|| community.name.clone()),
        "inbox": inbox_url,
        "outbox": outbox_url,
        "followers": followers_url,
        "moderators": moderators_url,
        "featured": featured_url,
        "attributedTo": moderators_url,
        "postingRestrictedToMods": community.restricted_to_mods.unwrap_or(false),
        "newModsWanted": community.new_mods_wanted.unwrap_or(false),
        "questionAnswer": community.question_answer.unwrap_or(false),
        "defaultPostType": community.default_post_type.clone().unwrap_or_else(|| "link".to_string()),
        // Upstream sends this key unconditionally, with `''` when the community has not
        // set a hashtag (`app/activitypub/routes.py:531`, and the model's `default=''`),
        // so a remote instance can tell "no hashtag" from "an instance that does not
        // send this field" — which is what its inbound handler acts on.
        "defaultHashtag": community.default_hashtag.clone().unwrap_or_default(),
        "sensitive": community.nsfw.unwrap_or(false) || community.nsfw.unwrap_or(false),
        "url": actor_id.clone(),
        "manuallyApprovesFollowers": false,
        "discoverable": true,
        "publicKey": {
            "id": key_id,
            "owner": actor_id.clone(),
            "publicKeyPem": public_key
        },
        "endpoints": {
            "sharedInbox": format!("{}/inbox", base)
        },
        "published": community.created_at.as_ref().map(ap_datetime).unwrap_or_else(|| "2023-01-01T00:00:00Z".to_string()),
        "attachment": [],
        "tag": [],
        "icon": null,
        "image": null
    });
    if let Some(desc) = &community.description_html {
        if !desc.is_empty() {
            group["summary"] = json!(desc);
            if let Some(md) = &community.description {
                group["source"] = json!({"content": md, "mediaType": "text/markdown"});
            }
        }
    }

    Ok(group)
}

pub async fn community_actor(
    State(pool): State<PgPool>,
    Path(name): Path<String>,
) -> AppResult<impl IntoResponse> {
    let community = sqlx::query_as::<_, CommunityActorRow>(
        r#"
        SELECT
            id,
            name,
            title,
            description,
            description_html,
            public_key,
            ap_preferred_username,
            ap_public_url,
            ap_inbox_url,
            ap_outbox_url,
            ap_followers_url,
            ap_moderators_url,
            nsfw,
            nsfl,
            ai_generated,
            local_only,
            private,
            restricted_to_mods,
            new_mods_wanted,
            question_answer,
            default_post_type,
            default_hashtag,
            created_at,
            last_active,
            ap_id,
            banned
        FROM community
        WHERE name = $1 AND ap_id IS NULL
        "#,
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Community '{}' not found", name)))?;

    if community.local_only.unwrap_or(false) || community.private.unwrap_or(false) {
        return Err(AppError::Forbidden("Community is not federated".into()));
    }

    let group = community_actor_document(&pool, &community).await?;

    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(group),
    ))
}


// ---------------------------------------------------------------------------
// 3. GET /u/:username/outbox — user outbox (pyfedi returns an empty
//    OrderedCollection for users; communities render their posts)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// 3b. GET /post/:id and GET /comment/:id — the documents this instance publishes
// ---------------------------------------------------------------------------

/// The Notes for a page of replies, with every recipient resolved in one pass.
///
/// `reply_to_note` is pure and takes the mention list as an argument because resolving it needs
/// the database (`:515-520`); this is the one place a caller gets both, for one reply or for a
/// thread — so the document at `/comment/{id}` and the same reply inside `/replies` cannot be
/// rendered differently.
pub async fn reply_notes_for(pool: &PgPool, replies: &[OutboxReplyRow]) -> AppResult<Vec<Value>> {
    let queries: Vec<crate::mentions::MentionQuery> = replies
        .iter()
        .map(|reply| crate::mentions::MentionQuery {
            body: reply.body.as_deref().unwrap_or(""),
            author_id: reply.author_id.unwrap_or_default(),
            parent_author_id: reply.parent_author_id,
        })
        .collect();
    let mentions = crate::mentions::resolve_many(pool, &queries).await?;
    Ok(replies
        .iter()
        .zip(mentions.iter())
        .map(|(reply, mentions)| reply_to_note(reply, mentions))
        .collect())
}

/// The Note this instance publishes for one reply: the one-element case of `reply_notes_for`.
pub async fn reply_note_for(pool: &PgPool, reply: &OutboxReplyRow) -> AppResult<Value> {
    let mut notes = reply_notes_for(pool, std::slice::from_ref(reply)).await?;
    Ok(notes.pop().expect("reply_notes_for returns one note per row"))
}

/// The object a peer finds when it dereferences the id this instance published for a post.
///
/// `post_to_page` writes that id itself — `{base}/post/{id}` (`:434`) — so a peer holding one
/// of our posts, from the outbox or from the Create delivered to its inbox, will fetch exactly
/// this URL. Until this route existed the SPA fallback answered there with `text/html`: the id
/// resolved *inbound* (`handle_like` and `handle_flag` accept it) while the document was not
/// fetchable at all. A browser still gets the app shell — `negotiate_html` in `main.rs` serves
/// it for this path when the request accepts `text/html`.
pub async fn post_document(
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> AppResult<impl IntoResponse> {
    let Some(post) = post_row_by_id(&pool, id).await? else {
        // pyfedi v1.9.8: a local deleted post is still served, as a Tombstone
        // with the same document id, not 404. Deleted remote rows are not.
        let deleted: Option<(Option<String>, bool)> = sqlx::query_as(
            "SELECT ap_id, COALESCE(deleted, FALSE) FROM post WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&pool)
        .await?;
        if let Some((ap_id, true)) = deleted {
            let base = base_url();
            let doc_id = document_id(ap_id.as_deref(), id, "post", &base);
            return Ok((
                StatusCode::OK,
                [("content-type", "application/activity+json; charset=utf-8")],
                Json(json!({
                    "@context": [
                        "https://join-lemmy.org/context.json",
                        "https://www.w3.org/ns/activitystreams"
                    ],
                    "id": doc_id,
                    "type": "Tombstone"
                })),
            ));
        }
        return Err(AppError::NotFound(format!("Post {} not found", id)));
    };
    // A poll makes this a Question, and the vote counts in it are the current ones: the document
    // a peer fetches must agree with the document it was delivered (one renderer, one row).
    let polls = polls_for_posts(&pool, &[post.id]).await?;
    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(post_page_for(&post, post.user_id.unwrap_or_default(), polls.get(&post.id))),
    ))
}

/// The object a peer finds at `{base}/comment/{id}`, the id `reply_to_note` publishes (`:566`)
/// and the inbound resolvers accept.
pub async fn comment_document(
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> AppResult<impl IntoResponse> {
    let Some(reply) = reply_row_by_id(&pool, id).await? else {
        // pyfedi v1.9.8: deleted comments are served as Tombstones.
        let deleted: Option<(Option<String>, bool)> = sqlx::query_as(
            "SELECT ap_id, COALESCE(deleted, FALSE) FROM post_reply WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&pool)
        .await?;
        if let Some((ap_id, true)) = deleted {
            let base = base_url();
            let doc_id = document_id(ap_id.as_deref(), id, "comment", &base);
            return Ok((
                StatusCode::OK,
                [("content-type", "application/activity+json; charset=utf-8")],
                Json(json!({
                    "@context": [
                        "https://join-lemmy.org/context.json",
                        "https://www.w3.org/ns/activitystreams"
                    ],
                    "id": doc_id,
                    "type": "Tombstone"
                })),
            ));
        }
        return Err(AppError::NotFound(format!("Comment {} not found", id)));
    };
    let note = reply_note_for(&pool, &reply).await?;
    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(note),
    ))
}

// ---------------------------------------------------------------------------
// 3c. GET /post/:id/replies and GET /post/:id/context — a thread, for a peer
// ---------------------------------------------------------------------------

/// A post with its live replies, for the two thread collections.
///
/// `ap_id` is the id the post is published and served under (`document_id`), which is what the
/// `/context` collection lists first; `community_ap_url` is the community's actor URL, the
/// collection's `attributedTo`/`audience`.
pub struct PostThread {
    pub post_id: i64,
    pub ap_id: String,
    pub title: String,
    pub community_ap_url: String,
    pub replies: Vec<OutboxReplyRow>,
}

/// Load a post and its live replies for the collection routes, applying the two guards they
/// share: 404 for an unknown or deleted post, 403 for a community that is not federated.
///
/// Upstream checks `post.deleted` in `/context` (`app/activitypub/routes.py:2177`) and not in
/// `/replies`; both routes here answer 404 for a deleted post — upstream's own rule, applied to
/// both halves, because a thread collection nobody can dereference is not a document. The 403
/// carries the wording the community routes already use (`:1226`).
pub async fn post_thread(pool: &PgPool, post_id: i64) -> AppResult<PostThread> {
    let row: Option<(
        Option<String>,
        String,
        Option<String>,
        String,
        bool,
        bool,
    )> = sqlx::query_as(
        r#"
        SELECT p.ap_id, p.title, c.ap_profile_id, c.name,
               COALESCE(c.local_only, FALSE), COALESCE(c.private, FALSE)
        FROM post p
        JOIN community c ON c.id = p.community_id
        WHERE p.id = $1 AND p.deleted = FALSE
        "#,
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?;
    let Some((ap_id, title, community_ap_profile_id, community_name, local_only, private)) = row
    else {
        return Err(AppError::NotFound(format!("Post {} not found", post_id)));
    };
    if local_only || private {
        return Err(AppError::Forbidden("Community is not federated".into()));
    }

    let base = base_url();
    Ok(PostThread {
        post_id,
        ap_id: document_id(ap_id.as_deref(), post_id, "post", &base),
        title,
        community_ap_url: community_ap_profile_id
            .unwrap_or_else(|| format!("{}/c/{}", base, community_name)),
        replies: reply_rows_for_post(pool, post_id).await?,
    })
}

/// `GET /post/{id}/replies` — the URL `post_to_page` advertises for a post's replies (`:464`),
/// as upstream serves it (`routes.py:2151`): an `OrderedCollection` whose items are the full
/// `Note` documents, so a peer that does not want to walk the thread one fetch at a time does
/// not have to.
pub async fn post_replies_document(
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> AppResult<impl IntoResponse> {
    let thread = post_thread(&pool, id).await?;
    let items = reply_notes_for(&pool, &thread.replies).await?;
    let body = json!({
        "@context": activitystreams_context(),
        "id": format!("{}/post/{}/replies", base_url(), id),
        "type": "OrderedCollection",
        "totalItems": items.len(),
        "orderedItems": items,
    });
    Ok((
        StatusCode::OK,
        AP_COLLECTION_HEADERS,
        Json(body),
    ))
}

/// `GET /post/{id}/context` — the ids in a thread, the post's first (`routes.py:2170`).
///
/// The items are URL strings rather than documents, and every one of them is an id this instance
/// serves (Round 55's document routes), which is what makes the collection walkable: a peer reads
/// the list and dereferences each entry.
pub async fn post_context_document(
    State(pool): State<PgPool>,
    Path(id): Path<i64>,
) -> AppResult<impl IntoResponse> {
    let thread = post_thread(&pool, id).await?;
    let base = base_url();
    let mut items = vec![thread.ap_id.clone()];
    items.extend(thread.replies.iter().map(|reply| {
        document_id(reply.ap_id.as_deref(), reply.id, "comment", &base)
    }));
    let body = json!({
        "@context": activitystreams_context(),
        "id": format!("{}/post/{}/context", base, id),
        "name": thread.title,
        "type": "OrderedCollection",
        "totalItems": items.len(),
        "orderedItems": items,
        "attributedTo": thread.community_ap_url,
        "audience": thread.community_ap_url,
    });
    Ok((
        StatusCode::OK,
        AP_COLLECTION_HEADERS,
        Json(body),
    ))
}

/// Upstream sets both on these collections (`routes.py:2164-2167`): `Vary` because the answer to
/// an ActivityPub client differs from the answer to a browser, and a short public lifetime
/// because a thread changes.
const AP_COLLECTION_HEADERS: [(&str, &str); 3] = [
    ("content-type", "application/activity+json; charset=utf-8"),
    ("vary", "Accept"),
    ("cache-control", "public, max-age=15"),
];

pub async fn user_outbox(
    State(pool): State<PgPool>,
    Path(username): Path<String>,
) -> AppResult<impl IntoResponse> {
    let base = base_url();
    let outbox = json!({
        "@context": activitystreams_context(),
        "type": "OrderedCollection",
        "id": format!("{}/u/{}/outbox", base, username),
        "orderedItems": [],
        "totalItems": 0
    });
    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(outbox),
    ))
}

// ---------------------------------------------------------------------------
// 4. GET /c/:name/outbox — community outbox (sticky first, then recent)
// ---------------------------------------------------------------------------

pub async fn community_outbox(
    State(pool): State<PgPool>,
    Path(name): Path<String>,
) -> AppResult<impl IntoResponse> {
    let community = sqlx::query_as::<_, CommunityActorRow>(
        r#"
        SELECT
            id, name, title, description, description_html, public_key,
            ap_preferred_username, ap_public_url, ap_inbox_url, ap_outbox_url,
            ap_followers_url, ap_moderators_url, nsfw, nsfl, ai_generated,
            local_only, private, restricted_to_mods, new_mods_wanted,
            question_answer, default_post_type, default_hashtag, created_at, last_active,
            ap_id, banned
        FROM community
        WHERE name = $1 AND ap_id IS NULL
        "#,
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Community '{}' not found", name)))?;

    let base = base_url();
    let community_ap_url = community
        .ap_public_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}", base, community.name));

    let posts = sqlx::query_as::<_, OutboxPostRow>(
        r#"
        SELECT
            p.id,
            p.title,
            p.body,
            p.body_html,
            p.url,
            p.slug,
            p.type AS type_,
            p.nsfw,
            p.nsfl,
            p.sticky,
            p.comments_enabled,
            p.ai_generated,
            p.indexable,
            p.posted_at,
            p.edited_at,
            p.community_id,
            c.name AS community_name,
            c.ap_profile_id AS community_ap_profile_id,
            u.ap_public_url AS author_ap_public_url,
            u.ap_profile_id AS author_ap_profile_id,
            p.ap_id,
            p.ap_create_id,
            p.ap_announce_id,
            COALESCE((SELECT array_agg(t.name ORDER BY t.name)
                      FROM post_tag pt JOIN tag t ON t.id = pt.tag_id
                      WHERE pt.post_id = p.id), ARRAY[]::text[]) AS tags
        FROM post p
        JOIN community c ON c.id = p.community_id
        LEFT JOIN "user" u ON u.id = p.user_id
        WHERE p.community_id = $1 AND p.deleted = FALSE
        ORDER BY p.sticky DESC, p.posted_at DESC
        LIMIT 50
        "#,
    )
    .bind(community.id)
    .fetch_all(&pool)
    .await?;

    // Two queries for the whole page's polls, not two per post: this renders up to fifty.
    let polls = polls_for_posts(&pool, &posts.iter().map(|post| post.id).collect::<Vec<_>>()).await?;
    let mut ordered_items = Vec::new();
    for post in &posts {
        let author_ap_url = post
            .author_ap_public_url
            .clone()
            .unwrap_or_else(|| format!("{}/u/unknown", base));
        ordered_items.push(post_to_activity(post, &community_ap_url, &author_ap_url, polls.get(&post.id)));
    }

    let outbox = json!({
        "@context": activitystreams_context(),
        "type": "OrderedCollection",
        "id": format!("{}/c/{}/outbox", base, community.name),
        "totalItems": ordered_items.len(),
        "orderedItems": ordered_items
    });

    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(outbox),
    ))
}

// ---------------------------------------------------------------------------
// 5. Followers / following / featured / moderators collections
// ---------------------------------------------------------------------------

fn collection(base: &str, id: &str, items: Vec<Value>, total: i64) -> Value {
    json!({
        "@context": activitystreams_context(),
        "id": id,
        "type": "Collection",
        "totalItems": total,
        "items": items
    })
}

fn ordered_collection(base: &str, id: &str, items: Vec<Value>, total: i64) -> Value {
    json!({
        "@context": activitystreams_context(),
        "id": id,
        "type": "OrderedCollection",
        "totalItems": total,
        "orderedItems": items
    })
}

/// GET /c/:name/followers — remote and local members of a community
pub async fn community_followers(
    State(pool): State<PgPool>,
    Path(name): Path<String>,
) -> AppResult<impl IntoResponse> {
    let community = sqlx::query_as::<_, CommunityActorRow>(
        r#"
        SELECT id, name, title, description, description_html, public_key,
            ap_preferred_username, ap_public_url, ap_inbox_url, ap_outbox_url,
            ap_followers_url, ap_moderators_url, nsfw, nsfl, ai_generated,
            local_only, private, restricted_to_mods, new_mods_wanted,
            question_answer, default_post_type, default_hashtag, created_at, last_active,
            ap_id, banned
        FROM community
        WHERE name = $1 AND ap_id IS NULL
        "#,
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Community '{}' not found", name)))?;

    let base = base_url();
    let followers_url = community
        .ap_followers_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}/followers", base, community.name));

    // remote members (users with an ap_public_url) plus local members
    let remote: Vec<FollowerRow> = sqlx::query_as(
        r#"
        SELECT u.ap_public_url
        FROM community_member cm
        JOIN "user" u ON u.id = cm.user_id
        WHERE cm.community_id = $1 AND u.ap_public_url IS NOT NULL
        "#,
    )
    .bind(community.id)
    .fetch_all(&pool)
    .await?;

    let local: Vec<FollowerRow> = sqlx::query_as(
        r#"
        SELECT u.ap_public_url
        FROM community_member cm
        JOIN "user" u ON u.id = cm.user_id
        WHERE cm.community_id = $1 AND u.ap_id IS NULL
        "#,
    )
    .bind(community.id)
    .fetch_all(&pool)
    .await?;

    let mut items: Vec<Value> = Vec::new();
    for f in &remote {
        if let Some(url) = &f.ap_public_url {
            items.push(json!(url));
        }
    }
    for f in &local {
        let url = f
            .ap_public_url
            .clone()
            .unwrap_or_else(|| format!("{}/u/{}", base, "unknown"));
        items.push(json!(url));
    }
    let total = items.len() as i64;
    let body = collection(&base, &followers_url, items, total);
    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(body),
    ))
}

/// GET /u/:username/followers
pub async fn user_followers(
    State(pool): State<PgPool>,
    Path(username): Path<String>,
) -> AppResult<impl IntoResponse> {
    let user = sqlx::query_as::<_, UserActorRow>(
        r#"
        SELECT id, user_name, title, about, public_key, ap_preferred_username,
            ap_public_url, ap_followers_url, ap_inbox_url, created, searchable,
            indexable, ap_manually_approves_followers, bot, ap_id
        FROM "user"
        WHERE user_name = $1 AND ap_id IS NULL AND deleted = FALSE AND banned = FALSE
        "#,
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User '{}' not found", username)))?;

    let base = base_url();
    let followers_url = user
        .ap_followers_url
        .unwrap_or_else(|| format!("{}/u/{}/followers", base, user.user_name));

    let rows: Vec<FollowerRow> = sqlx::query_as(
        r#"
        SELECT u2.ap_public_url
        FROM user_follower uf
        JOIN "user" u2 ON u2.id = uf.follower_id
        WHERE uf.user_id = $1 AND u2.ap_public_url IS NOT NULL
        "#,
    )
    .bind(user.id)
    .fetch_all(&pool)
    .await?;

    let items: Vec<Value> = rows
        .into_iter()
        .filter_map(|r| r.ap_public_url.map(|u| json!(u)))
        .collect();
    let total = items.len() as i64;
    let body = collection(&base, &followers_url, items, total);
    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(body),
    ))
}

/// GET /u/:username/following
pub async fn user_following(
    State(pool): State<PgPool>,
    Path(username): Path<String>,
) -> AppResult<impl IntoResponse> {
    let user = sqlx::query_as::<_, UserActorRow>(
        r#"
        SELECT id, user_name, title, about, public_key, ap_preferred_username,
            ap_public_url, ap_followers_url, ap_inbox_url, created, searchable,
            indexable, ap_manually_approves_followers, bot, ap_id
        FROM "user"
        WHERE user_name = $1 AND ap_id IS NULL AND deleted = FALSE AND banned = FALSE
        "#,
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User '{}' not found", username)))?;

    let base = base_url();
    let following_url = format!("{}/u/{}/following", base, user.user_name);

    let rows: Vec<FollowerRow> = sqlx::query_as(
        r#"
        SELECT u2.ap_public_url
        FROM user_follower uf
        JOIN "user" u2 ON u2.id = uf.user_id
        WHERE uf.follower_id = $1 AND u2.ap_public_url IS NOT NULL
        "#,
    )
    .bind(user.id)
    .fetch_all(&pool)
    .await?;

    let items: Vec<Value> = rows
        .into_iter()
        .filter_map(|r| r.ap_public_url.map(|u| json!(u)))
        .collect();
    let total = items.len() as i64;
    let body = collection(&base, &following_url, items, total);
    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(body),
    ))
}

/// GET /c/:name/featured — sticky posts as Pages
pub async fn community_featured(
    State(pool): State<PgPool>,
    Path(name): Path<String>,
) -> AppResult<impl IntoResponse> {
    let community = sqlx::query_as::<_, CommunityActorRow>(
        r#"
        SELECT id, name, title, description, description_html, public_key,
            ap_preferred_username, ap_public_url, ap_inbox_url, ap_outbox_url,
            ap_followers_url, ap_moderators_url, nsfw, nsfl, ai_generated,
            local_only, private, restricted_to_mods, new_mods_wanted,
            question_answer, default_post_type, default_hashtag, created_at, last_active,
            ap_id, banned
        FROM community
        WHERE name = $1 AND ap_id IS NULL
        "#,
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Community '{}' not found", name)))?;

    let base = base_url();
    let community_ap_url = community
        .ap_public_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}", base, community.name));

    let posts = sqlx::query_as::<_, OutboxPostRow>(
        r#"
        SELECT
            p.id, p.title, p.body, p.body_html, p.url, p.slug,
            p.type AS type_, p.nsfw, p.nsfl, p.sticky, p.comments_enabled,
            p.ai_generated, p.indexable, p.posted_at, p.edited_at,
            p.community_id, c.name AS community_name,
            c.ap_profile_id AS community_ap_profile_id,
            u.ap_public_url AS author_ap_public_url,
            u.ap_profile_id AS author_ap_profile_id,
            p.ap_id, p.ap_create_id, p.ap_announce_id,
            COALESCE((SELECT array_agg(t.name ORDER BY t.name)
                      FROM post_tag pt JOIN tag t ON t.id = pt.tag_id
                      WHERE pt.post_id = p.id), ARRAY[]::text[]) AS tags
        FROM post p
        JOIN community c ON c.id = p.community_id
        LEFT JOIN "user" u ON u.id = p.user_id
        WHERE p.community_id = $1 AND p.deleted = FALSE AND p.sticky = TRUE
        ORDER BY p.posted_at DESC
        LIMIT 50
        "#,
    )
    .bind(community.id)
    .fetch_all(&pool)
    .await?;

    let polls = polls_for_posts(&pool, &posts.iter().map(|post| post.id).collect::<Vec<_>>()).await?;
    let mut items: Vec<Value> = Vec::new();
    for post in &posts {
        let author_ap_url = post
            .author_ap_public_url
            .clone()
            .unwrap_or_else(|| format!("{}/u/unknown", base));
        items.push(post_to_page(post, &author_ap_url, &community_ap_url, polls.get(&post.id)));
    }
    let total = items.len() as i64;
    let body = ordered_collection(
        &base,
        &format!("{}/c/{}/featured", base, community.name),
        items,
        total,
    );
    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(body),
    ))
}

/// GET /quote_boost_auth?stamp=<local_post_url>;<their_post_url> — the FEP-044f
/// quote authorization document.
///
/// Upstream's `quote_boost_auth` (`app/activitypub/routes.py:2809-2842`) is the
/// URL an `Accept` of a `QuoteRequest` points at: the peer dereferences it and
/// gets a `QuoteAuthorization` naming the two objects — the local one being
/// quoted (`interactionTarget`) and the peer's one doing the quoting
/// (`interactingObject`).
///
/// The two ids travel in one `stamp` parameter, separated by `;`, and each is
/// percent-encoded. Upstream splits on the **first** `;` and takes the rest as
/// the second value.
///
/// The split has to happen on the RAW query string, before any decoding.
/// Axum's `Query` extractor percent-decodes each value, so a `;` inside a
/// url-encoded id (`%3B`) is already a literal `;` by the time the handler
/// sees it — and the split lands in the middle of an id instead of between the
/// two of them. The round trip then reports the wrong object, silently.
///
/// The raw string is read here and decoded by hand, once, per half.
///
/// A missing `stamp` is a 404, as upstream aborts 404 for it.
pub async fn quote_boost_auth(RawQuery(query): RawQuery) -> impl IntoResponse {
    let base = base_url();
    let not_found = || {
        (
            StatusCode::NOT_FOUND,
            [("content-type", "application/activity+json; charset=utf-8")],
            Json(json!({ "error": "Not found" })),
        )
    };
    // The raw `stamp` value, still percent-encoded. A `+` in a query string is
    // a space, and an id may legitimately carry one, so it is kept as a space
    // rather than left alone.
    let stamp = query.as_deref().and_then(|q| raw_query_param(q, "stamp"));
    let Some(stamp) = stamp else {
        return not_found();
    };
    // Upstream: `local_post_id = stamp[:stamp.index(';')]`,
    // `remote_post_id = stamp[stamp.index(';')+1:]` — split on the FIRST `;`.
    let Some((local_raw, remote_raw)) = stamp.split_once(';') else {
        return not_found();
    };
    let local_post_id = percent_decode(local_raw);
    let remote_post_id = percent_decode(remote_raw);

    let body = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            {
                "gts": "https://gotosocial.org/ns#",
                "QuoteAuthorization": {
                    "@id": "https://w3id.org/fep/044f#QuoteAuthorization",
                    "@type": "@id",
                },
                "interactingObject": {
                    "@id": "gts:interactingObject",
                },
                "interactionTarget": {
                    "@id": "gts:interactionTarget",
                },
            },
        ],
        "id": format!("{}/quote_boost_auth?stamp={};{}", base, url_encode(&local_post_id), url_encode(&remote_post_id)),
        "type": "QuoteAuthorization",
        "attributedTo": base,
        "interactionTarget": local_post_id,
        "interactingObject": remote_post_id,
    });
    (
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(body),
    )
}

/// Read one parameter out of a RAW query string, still percent-encoded.
///
/// The value is returned exactly as it appeared on the wire, minus the
/// `name=` part. A `+` is left as a `+` — it is a space only after the
/// standard form-decoding, which [`percent_decode`] does.
fn raw_query_param(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let (key, value) = match pair.split_once('=') {
            Some(kv) => kv,
            None => (pair, ""),
        };
        if key == name {
            return Some(value.to_string());
        }
    }
    None
}

/// Percent-decode a value, leaving it as-is when it is not valid percent-encoding.
///
/// A `+` is a space, as in form encoding. Upstream's own `quote(url, safe='')`
/// never produces one (it writes a space as `%20`), but a peer that form-encodes
/// would, and an id with a space in it is what the `+` stands for.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Percent-encode a value the way upstream's `urllib.parse.quote(url, safe='')`
/// does: everything except the unreserved set `A-Za-z0-9_.-~` is escaped, and
/// a space becomes `%20` (not `+`).
fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// GET /c/:name/moderators — moderator actor URLs
pub async fn community_moderators(
    State(pool): State<PgPool>,
    Path(name): Path<String>,
) -> AppResult<impl IntoResponse> {
    let community = sqlx::query_as::<_, CommunityActorRow>(
        r#"
        SELECT id, name, title, description, description_html, public_key,
            ap_preferred_username, ap_public_url, ap_inbox_url, ap_outbox_url,
            ap_followers_url, ap_moderators_url, nsfw, nsfl, ai_generated,
            local_only, private, restricted_to_mods, new_mods_wanted,
            question_answer, default_post_type, default_hashtag, created_at, last_active,
            ap_id, banned
        FROM community
        WHERE name = $1 AND ap_id IS NULL
        "#,
    )
    .bind(&name)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Community '{}' not found", name)))?;

    let base = base_url();
    let moderators_url = community
        .ap_moderators_url
        .clone()
        .unwrap_or_else(|| format!("{}/c/{}/moderators", base, community.name));

    let rows: Vec<ModeratorRow> = sqlx::query_as(
        r#"
        SELECT u.ap_public_url
        FROM community_member cm
        JOIN "user" u ON u.id = cm.user_id
        WHERE cm.community_id = $1 AND cm.role >= 2
        "#,
    )
    .bind(community.id)
    .fetch_all(&pool)
    .await?;

    let mut items: Vec<Value> = Vec::new();
    for m in &rows {
        if let Some(url) = &m.ap_public_url {
            items.push(json!(url));
        }
    }
    let total = items.len() as i64;
    let body = ordered_collection(&base, &moderators_url, items, total);
    Ok((
        StatusCode::OK,
        [("content-type", "application/activity+json; charset=utf-8")],
        Json(body),
    ))
}

// ---------------------------------------------------------------------------
// 6. /.well-known — webfinger / host-meta / nodeinfo
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct WebFingerParams {
    pub resource: Option<String>,
}

pub async fn webfinger(
    State(pool): State<PgPool>,
    Query(params): Query<WebFingerParams>,
) -> AppResult<impl IntoResponse> {
    let resource = params
        .resource
        .ok_or_else(|| AppError::BadRequest("Missing 'resource' query parameter".into()))?;

    if !resource.starts_with("acct:") {
        return Err(AppError::BadRequest(
            "Resource must start with 'acct:'".into(),
        ));
    }

    let acct_body = &resource[5..];
    let parts: Vec<&str> = acct_body.split('@').collect();
    if parts.len() != 2 {
        return Err(AppError::BadRequest(
            "Invalid acct format, expected 'acct:user@domain'".into(),
        ));
    }

    let username = parts[0].trim().to_lowercase();
    let request_domain = parts[1];
    let my_domain = domain();
    if request_domain != my_domain {
        return Err(AppError::NotFound(
            "Resource not found on this instance".into(),
        ));
    }

    let base = base_url();

    // `acct:%name@host` is a shared blocklist, not a person: the `%` prefix is
    // upstream's discriminator and is what lets a list and a user share a name
    // (`app/activitypub/routes.py:78-88`). Checked first, or a list named after a user
    // would answer with the user's actor and a peer would subscribe to the wrong thing.
    if let Some(name) = username.strip_prefix('%') {
        let blocklist: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM blocklist WHERE LOWER(machine_name) = $1 AND ap_id IS NULL",
        )
        .bind(name)
        .fetch_optional(&pool)
        .await?;
        if blocklist.is_none() {
            return Err(AppError::NotFound("Resource not found".into()));
        }
        let actor_url = format!("{}/b/{}", base, name);
        let href = format!("{}/b/{}", base, name);
        let webfinger_response = json!({
            "subject": format!("acct:%{}@{}", name, my_domain),
            "aliases": [actor_url],
            "links": [
                {
                    "rel": "self",
                    "type": "application/activity+json",
                    "href": format!("{}/b/{}", base, name),
                    "properties": {
                        "https://www.w3.org/ns/activitystreams#type": "Blocklist"
                    }
                },
                {
                    "rel": "http://webfinger.net/rel/profile-page",
                    "type": "text/html",
                    "href": href
                }
            ]
        });
        return Ok((
            StatusCode::OK,
            [("content-type", "application/jrd+json; charset=utf-8")],
            Json(webfinger_response),
        ));
    }

    // Try a user first, then a community
    let user: Option<(i64,)> = sqlx::query_as(
        r#"SELECT id FROM "user" WHERE LOWER(user_name) = $1 AND ap_id IS NULL AND deleted = FALSE AND banned = FALSE"#,
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await?;

    let (actor_url, actor_type, profile_href) = if user.is_some() {
        (
            format!("{}/u/{}", base, username),
            "Person".to_string(),
            format!("{}/u/{}", base, username),
        )
    } else {
        let community: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM community WHERE LOWER(name) = $1 AND ap_id IS NULL AND banned = FALSE",
        )
        .bind(&username)
        .fetch_optional(&pool)
        .await?;
        if community.is_some() {
            (
                format!("{}/c/{}", base, username),
                "Group".to_string(),
                format!("{}/c/{}", base, username),
            )
        } else {
            return Err(AppError::NotFound("Resource not found".into()));
        }
    };

    let webfinger_response = json!({
        "subject": resource,
        "aliases": [actor_url],
        "links": [
            {
                "rel": "self",
                "type": "application/activity+json",
                "href": actor_url,
                "properties": {
                    "https://www.w3.org/ns/activitystreams#type": actor_type
                }
            },
            {
                "rel": "http://webfinger.net/rel/profile-page",
                "type": "text/html",
                "href": profile_href
            }
        ]
    });

    Ok((
        StatusCode::OK,
        [("content-type", "application/jrd+json; charset=utf-8")],
        Json(webfinger_response),
    ))
}

/// GET /.well-known/host-meta (XRD XML)
pub async fn host_meta() -> impl IntoResponse {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<XRD xmlns=\"http://docs.oasis-open.org/ns/xrd-1.0\">\n<Link rel=\"lrdd\" template=\"https://{}/.well-known/webfinger?resource={{uri}}\"/>\n</XRD>",
        domain()
    );
    (
        StatusCode::OK,
        [("content-type", "application/xrd+xml; charset=utf-8")],
        body,
    )
}

pub async fn nodeinfo_discovery() -> impl IntoResponse {
    let base = base_url();
    let response = json!({
        "links": [
            {
                "rel": "http://nodeinfo.diaspora.software/ns/schema/2.0",
                "href": format!("{}/nodeinfo/2.0", base),
                "mediaType": "application/json"
            },
            {
                "rel": "http://nodeinfo.diaspora.software/ns/schema/2.1",
                "href": format!("{}/nodeinfo/2.1", base),
                "mediaType": "application/json"
            }
        ]
    });
    (
        StatusCode::OK,
        [("content-type", "application/jrd+json; charset=utf-8")],
        Json(response),
    )
}

async fn nodeinfo_counts(pool: &PgPool) -> AppResult<(i64, i64, i64, i64)> {
    // One definition of "this instance's users", shared with `/api/v3/site` and
    // `/api/alpha/site`: local (no `ap_id`), not banned, not deleted.
    let user_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM "user"
           WHERE ap_id IS NULL AND banned = FALSE AND deleted = FALSE"#,
    )
    .fetch_one(pool)
    .await?;
    let post_count: i64 = sqlx::query_scalar(r#"SELECT COUNT(*) FROM post WHERE deleted = FALSE"#)
        .fetch_one(pool)
        .await?;
    let comment_count: i64 =
        sqlx::query_scalar(r#"SELECT COUNT(*) FROM post_reply WHERE deleted = FALSE"#)
            .fetch_one(pool)
            .await?;
    let community_count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM community WHERE banned = FALSE AND ap_id IS NULL"#,
    )
    .fetch_one(pool)
    .await?;
    Ok((user_count, post_count, comment_count, community_count))
}

async fn nodeinfo_usage(pool: &PgPool) -> AppResult<Value> {
    let (users, posts, comments, _) = nodeinfo_counts(pool).await?;
    Ok(json!({
        "users": {
            "total": users,
            "activeHalfyear": 0,
            "activeMonth": 0
        },
        "localPosts": posts,
        "localComments": comments
    }))
}

pub async fn nodeinfo2(pool_state: State<PgPool>) -> AppResult<impl IntoResponse> {
    let usage = nodeinfo_usage(&pool_state.0).await?;
    let open: bool =
        sqlx::query_scalar("SELECT (registration_mode = 'open') FROM settings WHERE id = 1")
            .fetch_optional(&pool_state.0)
            .await?
            .unwrap_or(true);
    let nodeinfo = json!({
        "version": "2.0",
        "software": {
            "name": "piefed",
            "version": env!("CARGO_PKG_VERSION")
        },
        "protocols": ["activitypub"],
        "usage": usage,
        "openRegistrations": open
    });
    Ok((
        StatusCode::OK,
        [("content-type", "application/json; charset=utf-8")],
        Json(nodeinfo),
    ))
}

pub async fn nodeinfo(pool_state: State<PgPool>) -> AppResult<impl IntoResponse> {
    let usage = nodeinfo_usage(&pool_state.0).await?;
    let (_, _, _, community_count) = nodeinfo_counts(&pool_state.0).await?;
    let open: bool =
        sqlx::query_scalar("SELECT (registration_mode = 'open') FROM settings WHERE id = 1")
            .fetch_optional(&pool_state.0)
            .await?
            .unwrap_or(true);
    let site_info = sqlx::query_as::<_, SiteInfoRow>(
        r#"SELECT site_name, site_description FROM settings WHERE id = 1"#,
    )
    .fetch_optional(&pool_state.0)
    .await?;
    let site_name = site_info
        .as_ref()
        .and_then(|s| s.site_name.clone())
        .unwrap_or_else(|| "PieFed".to_string());
    let site_description = site_info
        .as_ref()
        .and_then(|s| s.site_description.clone())
        .unwrap_or_else(|| "A federated link aggregator".to_string());

    let nodeinfo = json!({
        "version": "2.1",
        "software": {
            "name": "piefed",
            "version": env!("CARGO_PKG_VERSION"),
            "repository": "https://codeberg.org/rimu/pyfedi",
            "homepage": "https://join.piefed.social"
        },
        "protocols": ["activitypub"],
        "services": {
            "outbound": [],
            "inbound": []
        },
        "usage": usage,
        "openRegistrations": open,
        "metadata": {
            "nodeName": site_name,
            "nodeDescription": site_description,
            "theme": "default",
            "adminContact": format!("mailto:admin@{}", domain()),
            "registration": if open { "open" } else { "closed" },
            "communityCount": community_count
        }
    });
    Ok((
        StatusCode::OK,
        [("content-type", "application/json; charset=utf-8")],
        Json(nodeinfo),
    ))
}

// ---------------------------------------------------------------------------
// 7. Inbox processing
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
pub struct RemoteActorRow {
    pub id: i64,
    pub user_name: String,
    pub public_key: Option<String>,
    pub ap_profile_id: Option<String>,
    pub ap_public_url: Option<String>,
    pub ap_inbox_url: Option<String>,
    pub ap_followers_url: Option<String>,
    pub ap_id: Option<String>,
    pub instance_id: Option<i64>,
}

/// Insert a remote actor (user or community) from its actor JSON.
/// Ported from pyfedi's `actor_json_to_model`.
pub async fn upsert_remote_actor(
    pool: &PgPool,
    actor_json: &Value,
) -> AppResult<(String, i64, Option<String>)> {
    let actor_id = actor_json
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::BadRequest("Actor has no id".into()))?
        .to_string();
    let actor_type = actor_json
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("Person")
        .to_string();
    let preferred = actor_json
        .get("preferredUsername")
        .and_then(|v| v.as_str())
        .unwrap_or("remote")
        .to_string();
    let domain = actor_id
        .strip_prefix("https://")
        .or_else(|| actor_id.strip_prefix("http://"))
        .and_then(|s| s.split('/').next())
        .unwrap_or("remote")
        .to_string();

    // Instance lookup/create
    let instance_id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO instance (domain, shared_inbox, inbox, software) VALUES ($1, $2, $3, 'unknown') ON CONFLICT (domain) DO UPDATE SET domain = EXCLUDED.domain RETURNING id",
    )
    .bind(&domain)
    .bind(actor_json.get("endpoints").and_then(|e| e.get("sharedInbox")).and_then(|v| v.as_str()))
    .bind(actor_json.get("inbox").and_then(|v| v.as_str()))
    .fetch_optional(pool)
    .await?;

    let public_key = actor_json
        .get("publicKey")
        .and_then(|k| k.get("publicKeyPem"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    let inbox_url = actor_json
        .get("endpoints")
        .and_then(|e| e.get("sharedInbox"))
        .and_then(|v| v.as_str())
        .or_else(|| actor_json.get("inbox").and_then(|v| v.as_str()))
        .unwrap_or_default()
        .to_string();
    let followers_url = actor_json
        .get("followers")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let outbox_url = actor_json
        .get("outbox")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let title = actor_json
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let summary = actor_json
        .get("summary")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    // Upstream reads this one as `... if 'defaultHashtag' in activity_json else ''`
    // (`app/activitypub/util.py:761`) — the absent case **clears** the stored value
    // rather than preserving it. That is not the usual upsert shape and it is easy to
    // write the other way round, so it is what the test below pins.
    // Clamped by characters, not rejected, and this is a DELIBERATE DIVERGENCE from
    // upstream, which stores it unchecked. The column is `VARCHAR(75)`, so a remote actor
    // whose `defaultHashtag` is longer than that makes the *receiving* instance fail the
    // whole actor update — a cosmetic field taking a federation handler down. Truncating
    // keeps the row consistent and never fails for a hashtag; the same limit is enforced on
    // the local edit route (`community::DEFAULT_HASHTAG_MAX`), so the two directions agree.
    let default_hashtag: String = actor_json
        .get("defaultHashtag")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .chars()
        .take(crate::community::DEFAULT_HASHTAG_MAX)
        .collect();

    if actor_type == "Group" {
        // remote community
        let community = sqlx::query_as::<_, (i64,)>(
            r#"
            INSERT INTO community (
                name, title, description, description_html, public_key, instance_id,
                ap_id, ap_profile_id, ap_public_url, ap_inbox_url, ap_outbox_url,
                ap_followers_url, ap_preferred_username, ap_fetched_at, ap_domain,
                first_federated_at, last_active, default_hashtag
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, NOW(), $14, NOW(), NOW(), $15)
            ON CONFLICT (ap_profile_id) DO UPDATE SET
                title = EXCLUDED.title,
                description = EXCLUDED.description,
                description_html = EXCLUDED.description_html,
                public_key = EXCLUDED.public_key,
                ap_inbox_url = EXCLUDED.ap_inbox_url,
                ap_outbox_url = EXCLUDED.ap_outbox_url,
                ap_followers_url = EXCLUDED.ap_followers_url,
                default_hashtag = EXCLUDED.default_hashtag,
                ap_fetched_at = NOW(),
                banned = FALSE
            RETURNING id
            "#,
        )
        .bind(format!("c{}", preferred))
        .bind(title.clone())
        .bind(summary.clone())
        .bind(summary.clone())
        .bind(&public_key)
        .bind(instance_id)
        .bind(actor_id.to_lowercase())
        .bind(actor_id.to_lowercase())
        .bind(&actor_id)
        .bind(&inbox_url)
        .bind(outbox_url)
        .bind(followers_url)
        .bind(&preferred)
        .bind(&domain)
        .bind(&default_hashtag)
        .fetch_optional(pool)
        .await?;
        if let Some((id,)) = community {
            return Ok(("community".into(), id, Some(actor_id)));
        }
    } else {
        // remote user
        let user = sqlx::query_as::<_, (i64,)>(
            r#"
            INSERT INTO "user" (
                user_name, title, about, about_html, public_key, instance_id,
                ap_id, ap_profile_id, ap_public_url, ap_inbox_url, ap_followers_url,
                ap_preferred_username, ap_fetched_at, ap_domain, created, last_seen
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, NOW(), $13, NOW(), NOW())
            ON CONFLICT (ap_profile_id) DO UPDATE SET
                title = EXCLUDED.title,
                about = EXCLUDED.about,
                about_html = EXCLUDED.about_html,
                public_key = EXCLUDED.public_key,
                ap_inbox_url = EXCLUDED.ap_inbox_url,
                ap_followers_url = EXCLUDED.ap_followers_url,
                ap_fetched_at = NOW(),
                deleted = FALSE,
                banned = FALSE
            RETURNING id
            "#,
        )
        .bind(format!("u{}", preferred))
        .bind(title)
        .bind(summary.clone())
        .bind(summary)
        .bind(&public_key)
        .bind(instance_id)
        .bind(format!(
            "{}@{}",
            preferred.to_lowercase(),
            domain.to_lowercase()
        ))
        .bind(actor_id.to_lowercase())
        .bind(&actor_id)
        .bind(&inbox_url)
        .bind(followers_url)
        .bind(&preferred)
        .bind(&domain)
        .fetch_optional(pool)
        .await?;
        if let Some((id,)) = user {
            return Ok(("user".into(), id, Some(actor_id)));
        }
    }

    Err(AppError::BadRequest("Could not store remote actor".into()))
}

/// Find an actor row by its ap_profile_id (remote), creating it from the
/// provided actor JSON if necessary.
async fn find_or_create_remote_actor(
    pool: &PgPool,
    actor_url: &str,
    actor_json: Option<&Value>,
) -> AppResult<Option<RemoteActorRow>> {
    let row = sqlx::query_as::<_, RemoteActorRow>(
        r#"
        SELECT id, user_name, public_key, ap_profile_id, ap_public_url,
               ap_inbox_url, ap_followers_url, ap_id, instance_id
        FROM "user"
        WHERE ap_profile_id = $1
        "#,
    )
    .bind(actor_url.to_lowercase())
    .fetch_optional(pool)
    .await?;
    if row.is_some() {
        return Ok(row);
    }
    let community = sqlx::query_as::<_, RemoteActorRow>(
        r#"
        SELECT id, name AS user_name, public_key, ap_profile_id, ap_public_url,
               ap_inbox_url, ap_followers_url, ap_id, instance_id
        FROM community
        WHERE ap_profile_id = $1
        "#,
    )
    .bind(actor_url.to_lowercase())
    .fetch_optional(pool)
    .await?;
    if community.is_some() {
        return Ok(community);
    }
    if let Some(json) = actor_json {
        let (kind, id, _) = upsert_remote_actor(pool, json).await?;
        let table = if kind == "community" {
            "community"
        } else {
            "user"
        };
        let row = sqlx::query_as::<_, RemoteActorRow>(&format!(
            r#"
            SELECT id, name AS user_name, public_key, ap_profile_id, ap_public_url,
                   ap_inbox_url, ap_followers_url, ap_id, instance_id
            FROM {}
            WHERE id = $1
            "#,
            table
        ))
        .bind(id)
        .fetch_optional(pool)
        .await?;
        return Ok(row);
    }
    Ok(None)
}

async fn log_activity(
    pool: &PgPool,
    ap_id: &str,
    activity_type: &str,
    source_instance_id: Option<i64>,
    local: bool,
    payload: Option<&Value>,
    status: &str,
) -> AppResult<()> {
    sqlx::query(
        r#"
        INSERT INTO activity_pub_log (ap_id, status, activity_type, source_instance_id, local, payload, created_at)
        VALUES ($1, $2, $3, $4, $5, $6, NOW())
        "#,
    )
    .bind(ap_id)
    .bind(status)
    .bind(activity_type)
    .bind(source_instance_id)
    .bind(local)
    .bind(payload)
    .execute(pool)
    .await?;
    Ok(())
}

/// Extract the (first) string value of a JSON field which may be a string
/// or an array of strings.
fn first_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(arr) => arr.iter().find_map(|v| v.as_str().map(|s| s.to_string())),
        _ => None,
    }
}

/// Find the community a remote post belongs to (pyfedi's `find_community`):
/// checks audience/cc/to/target on the outer and inner object, then
/// inReplyTo.
async fn find_community_for_activity(
    pool: &PgPool,
    activity: &Value,
) -> AppResult<Option<(i64, String, String)>> {
    let locations = ["audience", "cc", "to", "target"];
    let objects: Vec<&Value> = if activity
        .get("object")
        .map(|o| o.is_object())
        .unwrap_or(false)
    {
        vec![activity, activity.get("object").unwrap()]
    } else {
        vec![activity]
    };
    for rj in &objects {
        for location in locations {
            if let Some(potential) = rj.get(location) {
                let candidates: Vec<String> = match potential {
                    Value::String(s) => vec![s.clone()],
                    Value::Array(arr) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect(),
                    _ => vec![],
                };
                for c in candidates {
                    if c.starts_with("https://www.w3.org") || c.ends_with("/followers") {
                        continue;
                    }
                    let community: Option<(i64, String, String)> = sqlx::query_as(
                        r#"
                        SELECT id, name, ap_profile_id FROM community
                        WHERE ap_profile_id = $1 AND ap_id IS NULL
                        "#,
                    )
                    .bind(c.to_lowercase())
                    .fetch_optional(pool)
                    .await?;
                    if community.is_some() {
                        return Ok(community);
                    }
                }
            }
        }
    }

    // inReplyTo → the local post's community
    if let Some(inner) = activity.get("object") {
        if let Some(in_reply_to) = inner.get("inReplyTo").and_then(|v| v.as_str()) {
            let via_post: Option<(i64, String, String)> = sqlx::query_as(
                r#"
                SELECT c.id, c.name, c.ap_profile_id
                FROM post p JOIN community c ON c.id = p.community_id
                WHERE p.ap_id = $1 OR p.id = $2
                "#,
            )
            .bind(in_reply_to)
            .bind(local_id_from(in_reply_to, "/post/"))
            .fetch_optional(pool)
            .await?;
            if via_post.is_some() {
                return Ok(via_post);
            }
            let via_reply: Option<(i64, String, String)> = sqlx::query_as(
                r#"
                SELECT c.id, c.name, c.ap_profile_id
                FROM post_reply pr JOIN community c ON c.id = pr.community_id
                WHERE pr.ap_id = $1 OR pr.id = $2
                "#,
            )
            .bind(in_reply_to)
            .bind(local_id_from(in_reply_to, "/comment/"))
            .fetch_optional(pool)
            .await?;
            if via_reply.is_some() {
                return Ok(via_reply);
            }
        }
    }
    Ok(None)
}

/// Handle a Follow activity: create the membership/follow in the DB and
/// enqueue an Accept reply (pyfedi's Follow handler).
async fn handle_follow(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let target_ap_id = activity
        .get("object")
        .and_then(|o| o.as_str())
        .ok_or_else(|| AppError::BadRequest("Follow has no object id".into()))?
        .to_string();

    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // A Follow of a shared blocklist is a subscription to the list, not to a person
    // or a community (pyfedi v1.9.0, `app/activitypub/routes.py:1027-1046`). It is
    // checked before the local-actor lookup because a blocklist actor is not in the
    // `user` or `community` table at all.
    if let Some(blocklist) =
        crate::blocklist::blocklist_actor_for_url(pool, &target_ap_id).await?
    {
        let follower = remote_actor
            .ap_profile_id
            .clone()
            .or_else(|| remote_actor.ap_public_url.clone())
            .unwrap_or_default();
        crate::blocklist::handle_follow(
            pool,
            &blocklist,
            &follower,
            &activity_id,
            remote_actor.ap_inbox_url.clone(),
        )
        .await?;
        log_activity(
            pool,
            &activity_id,
            "Follow",
            remote_actor.instance_id,
            false,
            Some(activity),
            "processed",
        )
        .await?;
        return Ok(());
    }

    let target = find_local_actor_by_url(pool, &target_ap_id).await?;
    let Some((kind, target_id, _name)) = target else {
        return Err(AppError::BadRequest(
            "Could not find target of Follow".into(),
        ));
    };

    match kind.as_str() {
        "community" => {
            // community membership
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM community_member WHERE user_id = $1 AND community_id = $2)",
            )
            .bind(remote_actor.id)
            .bind(target_id)
            .fetch_one(pool)
            .await?;
            if !exists {
                sqlx::query(
                    "INSERT INTO community_member (user_id, community_id, role, joined) VALUES ($1, $2, 1, NOW())",
                )
                .bind(remote_actor.id)
                .bind(target_id)
                .execute(pool)
                .await?;
                sqlx::query("UPDATE community SET subscriptions_count = subscriptions_count + 1, last_active = NOW() WHERE id = $1")
                    .bind(target_id)
                    .execute(pool)
                    .await?;
            }
        }
        "user" => {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM user_follower WHERE user_id = $1 AND follower_id = $2)",
            )
            .bind(target_id)
            .bind(remote_actor.id)
            .fetch_one(pool)
            .await?;
            if !exists {
                sqlx::query(
                    "INSERT INTO user_follower (user_id, follower_id, approved, created_at) VALUES ($1, $2, TRUE, NOW())",
                )
                .bind(target_id)
                .bind(remote_actor.id)
                .execute(pool)
                .await?;
            }
        }
        _ => {}
    }

    // Send Accept back to the follower's inbox
    let accept_id = format!("{}/activities/accept/{}", base_url(), gibberish(32));
    let accept = json!({
        "@context": activitystreams_context(),
        "actor": target_ap_id,
        "to": [remote_actor.ap_public_url.clone().unwrap_or_default()],
        "object": {
            "actor": remote_actor.ap_public_url.clone().unwrap_or_default(),
            "to": Value::Null,
            "object": target_ap_id,
            "type": "Follow",
            "id": activity_id
        },
        "type": "Accept",
        "id": accept_id
    });

    let follower_inbox = remote_actor.ap_inbox_url.clone().unwrap_or_default();
    let target_actor_url = target_ap_id.clone();

    // Signed as the local target actor, whose key is created here if it does not
    // exist yet (a directly-provisioned actor has no `ap_key` row). Signing is not
    // optional: a peer refuses an unsigned Accept, so the follow would never
    // complete — which is what the previous fallback to an unsigned enqueue
    // produced. The key is ensured under exactly the URL the drain will sign as.
    if !follower_inbox.is_empty() {
        ensure_signer_for_activity(pool, &accept).await?;
        let _ = send_queue::enqueue_activity(pool, &follower_inbox, &accept, &target_actor_url)
            .await;
    }

    log_activity(
        pool,
        &activity_id,
        "Follow",
        remote_actor.instance_id,
        false,
        Some(activity),
        "processed",
    )
    .await?;
    Ok(())
}

/// Handle an inbound `QuoteRequest` (FEP-044f) — a remote actor asking to quote
/// one of our posts.
///
/// Upstream's `process_quote_boost` (`app/activitypub/util.py:3441-3464`):
///
/// ```python
/// post = Post.get_by_ap_id(post_ap)
/// if post is None:
///     post = PostReply.get_by_ap_id(post_ap)
/// if post is not None and post.author.is_local():
///     accept_activity = { ... "type": "Accept", "to": core_activity['actor'],
///                          "object": core_activity,
///                          "result": f"{SERVER_URL}/quote_boost_auth?stamp={quote(post.public_url())};{quote(their_post_ap)}" }
///     to = find_actor_or_create_cached(core_activity['actor'])
///     if to and to.instance.inbox:
///         send_post_request(to.instance.inbox, accept_activity, post.author.private_key, ...)
/// ```
///
/// Two details this port has to get right, because upstream's are easy to miss:
///
/// * **The quoted object is looked up by AP id, and a LOCAL post's AP id is a
///   computed URL, not a stored one.** Upstream sets `post.ap_id =
///   {SERVER_URL}/post/{id}` and `reply.ap_id = {SERVER_URL}/comment/{id}`
///   (`app/models.py:2499, 2504, 3008`) and `Post.get_by_ap_id` matches on that
///   column. This port publishes the same ids (`post_to_page` writes
///   `{base}/post/{id}`) but does not store them in `post.ap_id` for a local
///   post, so a lookup on that column alone can never find it — the same
///   defect `handle_announce` had to work around for boosts. The lookup below
///   therefore matches the column OR the id computed from the URL, and the
///   computed form is what upstream's `get_by_ap_id` would have matched.
/// * **The Accept is signed as the post's AUTHOR**, not as the community and
///   not as the instance: the author is the one whose quote is being
///   authorized. `ensure_signer_for_activity` signs as the activity's own
///   `actor`, so the Accept's `actor` is the author's URL.
///
/// The `result` is the `QuoteAuthorization` document's URL — the peer
/// dereferences it to learn which two objects the authorization is about. That
/// route is [`quote_boost_auth`].
async fn handle_quote_request(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Upstream: `post_ap = core_activity['object']` — a bare string, the id of
    // the post being quoted. `instrument['id']` is the REMOTE actor's own post,
    // the one doing the quoting.
    let quoted_ap_id = first_string(activity.get("object").unwrap_or(&Value::Null))
        .unwrap_or_default();
    let their_post_ap = activity
        .get("instrument")
        .and_then(|i| i.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if quoted_ap_id.is_empty() || their_post_ap.is_empty() {
        log_activity(
            pool,
            &activity_id,
            "QuoteRequest",
            remote_actor.instance_id,
            false,
            Some(activity),
            "missing_fields",
        )
        .await?;
        return Ok(());
    }

    // Find the quoted object: a post, or failing that a reply. The local id is
    // derived from the URL as well as the column, because a local post's
    // `ap_id` column is not populated with the id this instance publishes.
    let post: Option<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, user_id FROM post WHERE (ap_id = $1 OR id = $2) AND deleted = FALSE",
    )
    .bind(&quoted_ap_id)
    .bind(local_id_from(&quoted_ap_id, "/post/"))
    .fetch_optional(pool)
    .await?;
    let reply: Option<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, user_id FROM post_reply WHERE ap_id = $1 OR id = $2",
    )
    .bind(&quoted_ap_id)
    .bind(local_id_from(&quoted_ap_id, "/comment/"))
    .fetch_optional(pool)
    .await?;

    let (kind, object_id, author_id) = match (post, reply) {
        (Some((id, author)), None) => ("post", id, author),
        (None, Some((id, author))) => ("reply", id, author),
        // A post and a reply cannot share an id, so this is unreachable in
        // practice; prefer the post, as upstream's `Post.get_by_ap_id` does.
        (Some((id, author)), Some(_)) => ("post", id, author),
        (None, None) => {
            // Upstream: no post, no reply, no Accept — the activity is simply
            // not about anything we hold.
            log_activity(
                pool,
                &activity_id,
                "QuoteRequest",
                remote_actor.instance_id,
                false,
                Some(activity),
                "ignored",
            )
            .await?;
            return Ok(());
        }
    };

    let Some(author_id) = author_id else {
        log_activity(
            pool,
            &activity_id,
            "QuoteRequest",
            remote_actor.instance_id,
            false,
            Some(activity),
            "ignored",
        )
        .await?;
        return Ok(());
    };

    // The author must be LOCAL: upstream's `post.author.is_local()`. Upstream's
    // rule is `self.ap_id is None or self.ap_id.startswith(SERVER_URL)`
    // (`app/models.py:3127`). This port's own equivalent — the one
    // `find_local_actor_by_url` already uses — is `ap_id IS NULL`: a local
    // actor's `ap_id` is empty and a remote actor's holds its own URL. The
    // `instance_id` column is NOT the test: a local user's instance_id points
    // at this instance's own row, so "has an instance" is true of every
    // account, local or remote.
    let author: Option<(String, Option<String>, Option<String>)> = sqlx::query_as(
        r#"SELECT user_name, ap_public_url, ap_id FROM "user" WHERE id = $1"#,
    )
    .bind(author_id)
    .fetch_optional(pool)
    .await?;
    let Some((author_name, author_ap_url, author_ap_id)) = author else {
        log_activity(
            pool,
            &activity_id,
            "QuoteRequest",
            remote_actor.instance_id,
            false,
            Some(activity),
            "ignored",
        )
        .await?;
        return Ok(());
    };
    if author_ap_id.is_some() {
        log_activity(
            pool,
            &activity_id,
            "QuoteRequest",
            remote_actor.instance_id,
            false,
            Some(activity),
            "ignored",
        )
        .await?;
        return Ok(());
    }

    let base = base_url();
    let author_actor = author_ap_url
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| format!("{}/u/{}", base, author_name));

    // The local object's own published id — the one the peer quoted and the one
    // the authorization is about. A post is `{base}/post/{id}`, a reply
    // `{base}/comment/{id}` (upstream's `profile_id()` for each).
    let local_object_url = match kind {
        "post" => format!("{}/post/{}", base, object_id),
        _ => format!("{}/comment/{}", base, object_id),
    };

    // Upstream: `"result": f"{SERVER_URL}/quote_boost_auth?stamp={quote(post.public_url(), safe='')};{quote(their_post_ap, safe='')}"`
    let stamp = format!(
        "{};{}",
        url_encode(&local_object_url),
        url_encode(&their_post_ap)
    );

    let accept = json!({
        "@context": [
            "https://www.w3.org/ns/activitystreams",
            {
                "QuoteRequest": "https://w3id.org/fep/044f#QuoteRequest"
            }
        ],
        "type": "Accept",
        "to": remote_actor.ap_public_url.clone().unwrap_or_default(),
        "id": format!("{}/activities/{}", base, gibberish(15)),
        "actor": author_actor,
        "object": activity,
        "result": format!("{}/quote_boost_auth?stamp={}", base, stamp),
    });

    // Upstream: `to = find_actor_or_create_cached(core_activity['actor'])` then
    // `to.instance.inbox` — the INSTANCE's inbox, not the actor's personal one.
    // This port's `instance` row holds both, and the shared inbox is the one a
    // peer expects for an activity about its actor; the actor's own inbox is
    // the fallback for an instance with no shared inbox.
    let requestor_domain = remote_actor
        .ap_public_url
        .as_deref()
        .unwrap_or("")
        .strip_prefix("https://")
        .or_else(|| remote_actor.ap_public_url.as_deref().unwrap_or("").strip_prefix("http://"))
        .and_then(|s| s.split('/').next())
        .unwrap_or("")
        .to_string();
    let inbox: Option<String> = if requestor_domain.is_empty() {
        None
    } else {
        sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(shared_inbox, ''), NULLIF(inbox, '')) FROM instance WHERE domain = $1",
        )
        .bind(&requestor_domain)
        .fetch_optional(pool)
        .await?
    };
    let inbox = inbox
        .or_else(|| remote_actor.ap_inbox_url.clone())
        .unwrap_or_default();

    if !inbox.is_empty() {
        // Signed as the author: the Accept's `actor` IS the author, and
        // `ensure_signer_for_activity` signs as the activity's own actor.
        ensure_signer_for_activity(pool, &accept).await?;
        let _ = send_queue::enqueue_activity(pool, &inbox, &accept, &author_actor).await;
    }

    log_activity(
        pool,
        &activity_id,
        "QuoteRequest",
        remote_actor.instance_id,
        false,
        Some(activity),
        "processed",
    )
    .await?;
    Ok(())
}

/// Handle Undo (Follow → remove membership; Like → remove vote; Lock → reopen what was closed).
async fn handle_undo(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let inner = activity.get("object");
    let inner_type = inner
        .and_then(|o| o.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Whether the branch that ran refused. A nested handler must not write its own log row:
    // `handle_undo` writes one per activity, and a second row for the same id saying
    // "processed" beside the first saying "ignored" is worse than either. `false` here means
    // "no branch claimed the activity", which has always been logged as processed.
    let mut refused = false;

    if inner_type == "Follow" {
        let target_ap_id = inner
            .and_then(|o| o.get("object"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        // Undoing a Follow of a shared blocklist is an unsubscribe: the membership row
        // goes and the blocks it gave this user come back (`app/activitypub/routes.py:1214`).
        if let Some(blocklist) =
            crate::blocklist::blocklist_actor_for_url(pool, target_ap_id).await?
        {
            let follower = remote_actor
                .ap_profile_id
                .clone()
                .or_else(|| remote_actor.ap_public_url.clone())
                .unwrap_or_default();
            crate::blocklist::handle_undo_follow(pool, &blocklist, &follower).await?;
            log_activity(
                pool,
                &activity_id,
                "Undo",
                remote_actor.instance_id,
                false,
                Some(activity),
                "processed",
            )
            .await?;
            return Ok(());
        }
        if let Some((kind, target_id, _)) = find_local_actor_by_url(pool, target_ap_id).await? {
            match kind.as_str() {
                "community" => {
                    sqlx::query(
                        "DELETE FROM community_member WHERE user_id = $1 AND community_id = $2",
                    )
                    .bind(remote_actor.id)
                    .bind(target_id)
                    .execute(pool)
                    .await?;
                    sqlx::query(
                        "UPDATE community SET subscriptions_count = GREATEST(subscriptions_count - 1, 0) WHERE id = $1",
                    )
                    .bind(target_id)
                    .execute(pool)
                    .await?;
                }
                "user" => {
                    sqlx::query(
                        "DELETE FROM user_follower WHERE user_id = $1 AND follower_id = $2",
                    )
                    .bind(target_id)
                    .bind(remote_actor.id)
                    .execute(pool)
                    .await?;
                }
                _ => {}
            }
        }
    } else if inner_type == "Lock" {
        refused = !handle_undo_lock(pool, activity, inner.unwrap_or(&Value::Null), remote_actor)
            .await?;
    } else if inner_type == "Block" {
        // A ban a peer imposed, lifted by that same peer — and only by it (see `handle_undo_block`).
        refused = !handle_undo_block(pool, activity, inner.unwrap_or(&Value::Null), remote_actor)
            .await?;
    } else if matches!(inner_type, "Like" | "Dislike" | "EmojiReact") {
        // The vote row is only half of a vote: `score`, `up_votes`, `down_votes` and (for a
        // post) the ranking are derived from the rows, and every one of them is read by the
        // listing's ordering and by the collapse and hide rules. Deleting the row and walking
        // away left all of them counting a vote that no longer existed — a remote upvote that
        // was later taken back inflated a score for ever. `handle_like`, `handle_dislike` and
        // the local vote paths all recompute through the same two functions, which is the
        // reason the removal does too.
        let ap_id = object_ap_id(inner.unwrap_or(&Value::Null));
        match remove_like(pool, remote_actor.id, &ap_id).await? {
            Some((is_post, id)) => {
                if is_post {
                    crate::voting::update_post_vote_counts(pool, id).await?;
                } else {
                    crate::voting::update_comment_vote_counts(pool, id).await?;
                }
            }
            None => {
                tracing::debug!(ap_id = %ap_id, "Undo of a vote this actor had not cast");
            }
        }
    }

    log_activity(
        pool,
        &activity_id,
        "Undo",
        remote_actor.instance_id,
        false,
        Some(activity),
        if refused { "ignored" } else { "processed" },
    )
    .await?;
    Ok(())
}

/// Handle a Dislike (downvote) activity.
///
/// Upstream's `process_downvote` (`app/activitypub/routes.py:2376`). Its guards are the
/// substance: it refuses when the receiving community does not accept downvotes, when the
/// sender's instance is banned, when the author has blocked the sender, or when the sender is
/// over the daily vote quota. All of those exist here and are *the same functions a local
/// downvote goes through* — `voting::check_downvote_allowed` (the community's
/// `downvote_accept_mode`), `voting::check_vote_quota`, `admin::instance_is_banned` — so the
/// two doors cannot disagree about who may downvote what. The one narrowing: upstream also
/// consults a per-user block list, which this port does not keep, and that is named here
/// rather than approximated.
///
/// Unlike `handle_like`, an unaccepted downvote is *ignored* rather than an error: the sender
/// is a stranger and the activity is theirs, so a refusal is logged and the request still
/// succeeds — upstream's shape too (`APLOG_IGNORED`, 'Cannot downvote this').
async fn handle_dislike(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let ap_id = object_ap_id(activity);
    let refused = |reason: &str| format!("Dislike ignored: {}", reason);

    let mut target: Option<(bool, i64, i64)> = None; // (is_post, id, community_id)
    if let Some((id, community_id)) = sqlx::query_as::<_, (i64, Option<i64>)>(
        "SELECT id, community_id FROM post WHERE ap_id = $1 OR id = $2",
    )
    .bind(&ap_id)
    .bind(local_id_from(&ap_id, "/post/"))
    .fetch_optional(pool)
    .await?
    {
        if let Some(cid) = community_id {
            target = Some((true, id, cid));
        }
    } else if let Some((id, community_id)) = sqlx::query_as::<_, (i64, Option<i64>)>(
        "SELECT pr.id, p.community_id FROM post_reply pr JOIN post p ON p.id = pr.post_id \
         WHERE pr.ap_id = $1 OR pr.id = $2",
    )
    .bind(&ap_id)
    .bind(local_id_from(&ap_id, "/comment/"))
    .fetch_optional(pool)
    .await?
    {
        if let Some(cid) = community_id {
            target = Some((false, id, cid));
        }
    }

    let Some((is_post, id, community_id)) = target else {
        log_activity(pool, &activity_id, "Dislike", remote_actor.instance_id, false,
                     Some(activity), "ignored").await?;
        return Ok(());
    };

    let banned = crate::instance_health::instance_is_banned(pool, remote_actor.instance_id).await?;
    let allowed = crate::voting::check_downvote_allowed(pool, remote_actor.id, community_id)
        .await
        .is_ok();
    let within_quota = crate::voting::check_vote_quota(pool, remote_actor.id)
        .await
        .is_ok();
    if banned || !allowed || !within_quota {
        let why = if banned {
            "sender's instance is banned".to_string()
        } else if !allowed {
            refused("community does not accept this downvote")
        } else {
            refused("sender is over the daily vote quota")
        };
        tracing::debug!(ap_id = %ap_id, reason = %why, "inbound Dislike ignored");
        log_activity(pool, &activity_id, "Dislike", remote_actor.instance_id, false,
                     Some(activity), "ignored").await?;
        return Ok(());
    }

    if is_post {
        sqlx::query(
            r#"INSERT INTO post_vote (user_id, post_id, value, created_at, ap_id)
               VALUES ($1, $2, -1, NOW(), $3)
               ON CONFLICT (user_id, post_id) DO UPDATE SET value = -1"#,
        )
        .bind(remote_actor.id)
        .bind(id)
        .bind(&activity_id)
        .execute(pool)
        .await?;
        crate::voting::update_post_vote_counts(pool, id).await?;
    } else {
        sqlx::query(
            r#"INSERT INTO post_reply_vote (user_id, post_reply_id, value, created_at, ap_id)
               VALUES ($1, $2, -1, NOW(), $3)
               ON CONFLICT (user_id, post_reply_id) DO UPDATE SET value = -1"#,
        )
        .bind(remote_actor.id)
        .bind(id)
        .bind(&activity_id)
        .execute(pool)
        .await?;
        crate::voting::update_comment_vote_counts(pool, id).await?;
    }

    log_activity(pool, &activity_id, "Dislike", remote_actor.instance_id, false,
                 Some(activity), "processed").await?;
    Ok(())
}

/// Handle a PollVote activity.
///
/// Upstream's `process_poll_vote` (`app/activitypub/routes.py:2399`): the activity names the
/// *post* and carries `choice_text`, and the choice is found by matching that text within that
/// post. The write goes through `poll::cast_votes`, the same function the local
/// `POST /api/polls/vote` endpoint calls, so a remote vote counts exactly like one cast here —
/// including its single-choice behaviour (a voter's earlier choice on that post is replaced)
/// and the recount of every choice's `vote_count`.
///
/// An unresolvable post or choice is ignored and logged, an activity for a banned instance is
/// ignored, and there is no quota check because upstream has none here (its poll branch checks
/// only the ban).
async fn handle_poll_vote(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let ap_id = object_ap_id(activity);
    let choice_text = activity
        .get("choice_text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let post_id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM post WHERE ap_id = $1 OR id = $2")
        .bind(&ap_id)
        .bind(local_id_from(&ap_id, "/post/"))
        .fetch_optional(pool)
        .await?;
    let choice_id: Option<i64> = match post_id {
        Some(pid) if !choice_text.is_empty() => {
            sqlx::query_scalar("SELECT id FROM poll_choice WHERE post_id = $1 AND body = $2")
                .bind(pid)
                .bind(&choice_text)
                .fetch_optional(pool)
                .await?
        }
        _ => None,
    };

    let status = match choice_id {
        Some(cid) if !crate::instance_health::instance_is_banned(pool, remote_actor.instance_id).await? => {
            crate::poll::cast_votes(pool, remote_actor.id, &[cid], true).await?;
            "processed"
        }
        _ => "ignored",
    };

    log_activity(pool, &activity_id, "PollVote", remote_actor.instance_id, false,
                 Some(activity), status).await?;
    Ok(())
}

/// Remove a remote actor's vote from whichever object an `ap_id` names, and say which.
///
/// The return value exists because the caller has to recompute the object's derived counters
/// and cannot know which table to touch otherwise. It finds the row first rather than
/// `DELETE … USING`, which reports only how many rows went and not which object they belonged
/// to — and it now also covers `EmojiReact` and `Dislike`, which live in the same row as a
/// `Like` with a different `value`.
/// Handle a Flag (report) activity.
///
/// Upstream resolves the reported object and calls `process_report`
/// (`app/activitypub/routes.py:1320`), whose whole purpose is that a report from a peer lands in
/// the moderators' queue as the same `report` row a local report creates — not in a log. This
/// port's `report` table already carries `source_instance_id` for exactly that reason, and the
/// type constants are upstream's (`app/models.py:3670`): 0 user, 1 post, 2 reply, 3 community,
/// 4 conversation. The reason text follows `process_report` (`util.py:3278`) too: `summary`
/// when the sender sends one, otherwise `content` — PeerTube sends no summary — with upstream's
/// 255 cap (taken by characters here, not bytes, so a multi-byte reason cannot split).
///
/// Narrower than upstream, named: upstream also resolves a *user*, a *community* or a
/// *conversation* as the reported object, and re-announces the Flag to the reported community's
/// followers. This resolves the two objects the id resolver can name — a post and a reply —
/// and does not re-announce.
///
/// One deliberate divergence: a second identical report from the same actor while the first is
/// still open is ignored, where upstream would add another row. Once the first is resolved, a
/// new report is accepted.
async fn handle_flag(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let ap_id = object_ap_id(activity);
    let reasons: String = activity
        .get("summary")
        .and_then(|v| v.as_str())
        .or_else(|| activity.get("content").and_then(|v| v.as_str()))
        .unwrap_or("")
        .trim()
        .chars()
        .take(255)
        .collect();

    // (report type, suspect id, community id, author id, whether it is a post)
    let mut target: Option<(i32, i64, i64, i64, bool)> = None;
    if let Some((id, community_id, author_id)) =
        sqlx::query_as::<_, (i64, Option<i64>, i64)>(
            "SELECT id, community_id, user_id FROM post WHERE ap_id = $1 OR id = $2",
        )
        .bind(&ap_id)
        .bind(local_id_from(&ap_id, "/post/"))
        .fetch_optional(pool)
        .await?
    {
        if let Some(cid) = community_id {
            target = Some((1, id, cid, author_id, true));
        }
    } else if let Some((id, community_id, author_id)) = sqlx::query_as::<_, (i64, Option<i64>, i64)>(
        "SELECT pr.id, p.community_id, pr.user_id FROM post_reply pr JOIN post p ON p.id = pr.post_id \
         WHERE pr.ap_id = $1 OR pr.id = $2",
    )
    .bind(&ap_id)
    .bind(local_id_from(&ap_id, "/comment/"))
    .fetch_optional(pool)
    .await?
    {
        if let Some(cid) = community_id {
            target = Some((2, id, cid, author_id, false));
        }
    }

    // Upstream implements two kinds here besides a post and a reply: `User`
    // (`util.py:3288`), and `Community`/`Conversation` as literal `...` no-ops (`:3435-3438`).
    // The user arm runs when the id named no post or reply.
    if target.is_none()
        && handle_flag_user(pool, activity, &activity_id, &ap_id, remote_actor, &reasons).await?
    {
        return Ok(());
    }

    let Some((report_type, suspect_id, community_id, author_id, is_post)) = target else {
        log_activity(pool, &activity_id, "Flag", remote_actor.instance_id, false,
                     Some(activity), "ignored").await?;
        return Ok(());
    };

    // Already reported by this actor and not yet resolved → the queue already has it.
    let column = if is_post {
        "suspect_post_id"
    } else {
        "suspect_post_reply_id"
    };
    let already: bool = sqlx::query_scalar(&format!(
        "SELECT EXISTS(SELECT 1 FROM report WHERE reporter_id = $1 AND {} = $2 AND status = 0)",
        column
    ))
    .bind(remote_actor.id)
    .bind(suspect_id)
    .fetch_one(pool)
    .await?;
    if already {
        tracing::debug!(ap_id = %ap_id, "inbound Flag ignored: already open from this reporter");
        log_activity(pool, &activity_id, "Flag", remote_actor.instance_id, false,
                     Some(activity), "ignored").await?;
        return Ok(());
    }

    // Upstream's `targets` blob: what the moderator's UI reads to describe a remote report.
    let targets = json!({
        "gen": "0",
        "suspect_post_id": if is_post { json!(suspect_id) } else { Value::Null },
        "suspect_post_reply_id": if is_post { Value::Null } else { json!(suspect_id) },
        "reporter_id": remote_actor.id,
        // Upstream writes `user.ap_id if user.ap_id else user.user_name` (`util.py:3297`).
        "reporter_user_name": remote_actor
            .ap_profile_id
            .clone()
            .unwrap_or_else(|| remote_actor.user_name.clone()),
        "source_instance_id": remote_actor.instance_id,
        "reasons": reasons,
        "description": "",
    });

    let report_id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO report (reasons, description, type, reporter_id,
                            suspect_post_id, suspect_post_reply_id,
                            suspect_user_id, suspect_community_id, in_community_id,
                            source_instance_id, targets, created_at, updated)
        VALUES ($1, '', $2, $3, $4, $5, $6, $7, $7, $8, $9, NOW(), NOW())
        RETURNING id
        "#,
    )
    .bind(&reasons)
    .bind(report_type)
    .bind(remote_actor.id)
    .bind(if is_post { Some(suspect_id) } else { None })
    .bind(if is_post { None } else { Some(suspect_id) })
    .bind(author_id)
    .bind(community_id)
    .bind(remote_actor.instance_id)
    .bind(sqlx::types::Json(&targets))
    .fetch_one(pool)
    .await?;

    // A report from a peer reached nobody in this port before: route it exactly as a
    // local one, so one rule decides who hears about a report.
    if let Err(e) = crate::community::notify_report(pool, report_id).await {
        tracing::warn!(report_id, error = %e, "inbound report stored, but notifying its readers failed");
    }

    // The counter the community's own report badge reads, exactly as the local path bumps it.
    if is_post {
        sqlx::query("UPDATE post SET reports = COALESCE(reports, 0) + 1 WHERE id = $1")
            .bind(suspect_id)
            .execute(pool)
            .await?;
    } else {
        sqlx::query("UPDATE post_reply SET reports = COALESCE(reports, 0) + 1 WHERE id = $1")
            .bind(suspect_id)
            .execute(pool)
            .await?;
    }

    log_activity(pool, &activity_id, "Flag", remote_actor.instance_id, false,
                 Some(activity), "processed").await?;
    Ok(())
}


/// The `User` arm of a `Flag`: a peer reporting a person rather than a post or a comment
/// (upstream `app/activitypub/util.py:3288-3323`).
///
/// A report about a user names no community, which is the difference that matters here: the
/// community moderators have nothing to do with it, so it goes to the instance's admins alone.
/// Returns whether the activity named a user this instance knows — `false` leaves the caller's
/// own "ignored" arm to log it, so an unknown id is still recorded rather than dropped silently.
async fn handle_flag_user(
    pool: &PgPool,
    activity: &Value,
    activity_id: &str,
    ap_id: &str,
    remote_actor: &RemoteActorRow,
    reasons: &str,
) -> AppResult<bool> {
    let Some((suspect_id, suspect_name)) = sqlx::query_as::<_, (i64, String)>(
        r#"SELECT id, COALESCE(ap_profile_id, user_name) FROM "user"
           WHERE (ap_profile_id = $1 OR ap_profile_id = LOWER($1)) AND deleted = FALSE"#,
    )
    .bind(ap_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(false);
    };

    // Upstream's `targets` blob for this kind (`util.py:3293-3302`), which is what the admin
    // queue's row reads to describe a remote report.
    let targets = json!({
        "gen": "0",
        "suspect_user_id": suspect_id,
        "suspect_user_user_name": suspect_name,
        "reporter_id": remote_actor.id,
        "reporter_user_name": remote_actor
            .ap_profile_id
            .clone()
            .unwrap_or_else(|| remote_actor.user_name.clone()),
        "source_instance_id": remote_actor.instance_id,
        "reasons": reasons,
        "description": "",
    });

    let report_id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO report (reasons, description, type, reporter_id, suspect_user_id,
                            source_instance_id, targets, created_at, updated)
        VALUES ($1, '', 0, $2, $3, $4, $5, NOW(), NOW())
        RETURNING id
        "#,
    )
    .bind(reasons)
    .bind(remote_actor.id)
    .bind(suspect_id)
    .bind(remote_actor.instance_id)
    .bind(sqlx::types::Json(&targets))
    .fetch_one(pool)
    .await?;

    // The counter upstream bumps on the reported object (`util.py:3323`).
    sqlx::query("UPDATE \"user\" SET reports = COALESCE(reports, 0) + 1 WHERE id = $1")
        .bind(suspect_id)
        .execute(pool)
        .await?;

    if let Err(e) = crate::community::notify_report(pool, report_id).await {
        tracing::warn!(report_id, error = %e, "inbound report stored, but notifying its readers failed");
    }

    log_activity(
        pool,
        activity_id,
        "Flag",
        remote_actor.instance_id,
        false,
        Some(activity),
        "processed",
    )
    .await?;
    Ok(true)
}


// ---------------------------------------------------------------------------
// Move: a peer moving a post from one community into another
// ---------------------------------------------------------------------------
//
// Upstream (`app/activitypub/routes.py:1547`) takes a `Move` whose `object` is a post, whose
// `origin` and `target` are two communities' actor URLs, and moves it if the sender is the
// post's author or a moderator of the origin community; when the origin community is one this
// instance hosts, it then re-announces the move to that community's followers.
//
// What is expressed here, and where this port is deliberately narrower, named rather than
// approximated:
//
// * The `object` must be a post **this instance hosts**. A mirrored post's URL belongs to the
//   peer that wrote it, and moving somebody else's copy of it is not something this port can
//   make sense of; the activity is logged as ignored.
// * Upstream asks only that the mover moderates the community NAMED as the origin. This port
//   requires the named origin to be the community the post is actually in, so a peer cannot
//   nominate a community they moderate and pull another community's post out of its home.
// * Upstream also accepts an instance admin; this schema has no instance-role table, so the
//   admin branch is not expressible. That is narrower than upstream, not different.

/// Resolve a community named by an inbound `Move`, and say whether it is one of ours.
async fn community_by_actor_url(pool: &PgPool, url: &str) -> AppResult<Option<(i64, bool)>> {
    let local = base_url();
    let prefix = format!("{}/c/", local.trim_end_matches('/'));
    if let Some(name) = url.strip_prefix(&prefix) {
        let name = name.trim_end_matches('/');
        let id: Option<i64> =
            sqlx::query_scalar("SELECT id FROM community WHERE name = $1 AND banned = FALSE")
                .bind(name)
                .fetch_optional(pool)
                .await?;
        if let Some(id) = id {
            return Ok(Some((id, true)));
        }
    }

    // A community mirrored here from a peer publishes this URL as its `ap_profile_id` — and so
    // does a LOCAL community, so which branch matched says nothing about locality. The row
    // itself does: `ap_id IS NULL` is this crate's definition of a community that lives here.
    let mirrored: Option<(i64, bool)> = sqlx::query_as(
        "SELECT id, (ap_id IS NULL) FROM community \
         WHERE LOWER(ap_profile_id) = LOWER($1) AND banned = FALSE",
    )
    .bind(url)
    .fetch_optional(pool)
    .await?;
    Ok(mirrored)
}

/// Log an inbound `Move` this instance does not act on.
///
/// A named helper rather than a closure: the first attempt was a closure capturing the
/// activity, and it could not name its own lifetime (`lifetime may not live long enough`).
async fn log_move_ignored(
    pool: &PgPool,
    activity_id: &str,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    log_activity(
        pool,
        activity_id,
        "Move",
        remote_actor.instance_id,
        false,
        Some(activity),
        "ignored",
    )
    .await
}

async fn handle_move(
    pool: &PgPool,
    activity_id: &str,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<bool> {
    let object = activity.get("object").and_then(|v| v.as_str()).unwrap_or("");
    let origin = activity.get("origin").and_then(|v| v.as_str()).unwrap_or("");
    let target = activity.get("target").and_then(|v| v.as_str()).unwrap_or("");

    // The post, as this instance publishes it: `{base}/post/{id}` (the single-id form Round 55
    // settled on).
    let prefix = format!("{}/post/", base_url().trim_end_matches('/'));
    let post_id: Option<i64> = object
        .strip_prefix(&prefix)
        .and_then(|rest| rest.split(['/', '#', '?']).next())
        .and_then(|s| s.parse::<i64>().ok());

    let Some(post_id) = post_id else {
        // Not a post this instance hosts — see the note above.
        log_move_ignored(pool, activity_id, activity, remote_actor).await?;
        return Ok(true);
    };

    let post: Option<(i64, i64)> =
        sqlx::query_as("SELECT community_id, user_id FROM post WHERE id = $1")
            .bind(post_id)
            .fetch_optional(pool)
            .await?;
    let Some((current_community_id, author_id)) = post else {
        log_move_ignored(pool, activity_id, activity, remote_actor).await?;
        return Ok(true);
    };

    let origin_resolved = community_by_actor_url(pool, origin).await?;
    let target_resolved = community_by_actor_url(pool, target).await?;
    let (Some((origin_id, origin_is_local)), Some((target_id, _))) =
        (origin_resolved, target_resolved)
    else {
        log_move_ignored(pool, activity_id, activity, remote_actor).await?;
        return Ok(true);
    };

    if origin_id == target_id {
        log_move_ignored(pool, activity_id, activity, remote_actor).await?;
        return Ok(true);
    }

    let allowed = author_id == remote_actor.id
        || (current_community_id == origin_id
            && crate::community::is_community_mod(pool, remote_actor.id, origin_id).await?);

    if !allowed {
        tracing::debug!(
            actor = %remote_actor.user_name,
            post_id,
            "inbound Move refused: the sender is neither the post's author nor a moderator of the community the post is in"
        );
        log_move_ignored(pool, activity_id, activity, remote_actor).await?;
        return Ok(true);
    }

    crate::post::move_post_to_community(
        pool,
        post_id,
        origin_id,
        target_id,
        remote_actor.id,
        true,
    )
    .await?;

    // Upstream re-announces when the ORIGIN community is local: the move is news to its
    // followers. A community mirrored from a peer has its own home to announce from, and this
    // instance has no standing to speak for it.
    if origin_is_local {
        enqueue_to_community_followers(pool, origin_id, activity).await?;
    }

    log_activity(
        pool,
        activity_id,
        "Move",
        remote_actor.instance_id,
        false,
        Some(activity),
        "processed",
    )
    .await?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// Add / Remove: who is a moderator here, and what is stuck at the top
// ---------------------------------------------------------------------------
//
// Upstream (`app/activitypub/routes.py:1372`, `:1445`) reads one activity type with three
// targets each: a community's **featured** collection (a sticky post), its **moderators**
// collection (a moderator), or a **feed**. This port handled none of them — both types fell to
// the "ignored" arm — which had a consequence two rounds deep: a remote moderator appointed by
// their own instance could never satisfy the `Lock` permission check written in Round 56, so
// remote moderation could not work however correct the check was.
//
// What this port can express, and what it cannot, named rather than approximated:
//
// * **featured** → `post.sticky`, which the port already publishes (`GET /c/{name}/featured`
//   serves sticky posts, and the outbox orders them first). Portable.
// * **moderators** → a `community_member` row with `role >= 2`, the same predicate as the
//   crate's one moderator check. Portable — and it is what makes a remote moderator able to
//   moderate here.
// * **a feed** → `feed_item` rows exist, but this port has no federated feed *actor*: a peer
//   cannot name one of its feeds in an `Add` because there is no local row it could match, and
//   upstream's feed branch also auto-subscribes and auto-unsubscribes `FeedMember`s, a table
//   this schema does not have (`feed.rs`'s own note). Not expressed, and not pretended.
//
// Permission is upstream's rule (`:1403`): the sender must already be a moderator of that
// community here, or an instance admin. An unknown target is logged as a failure rather than
// silently accepted.

/// What an `Add`/`Remove` names: the collection it points at, and the community that owns it.
struct CollectionTarget {
    community_id: i64,
    community_name: String,
    /// `true` for the community's featured collection, `false` for its moderators.
    featured: bool,
}

/// Resolve the community a collection URL belongs to, and which collection it is.
///
/// Upstream resolves the community from the activity's context and then compares the target
/// against `{ap_profile_id}/featured` and `ap_moderators_url` (`routes.py:1403-1414`). The
/// port does the same comparison and works out the community from the URL the same way, which
/// covers both a community here (`/c/{name}/…`) and a mirrored one (whose `ap_profile_id` is
/// the remote's base). Compared case-insensitively: upstream lowercases one side of the
/// featured comparison and not the moderators one, which is a coin toss, not a rule.
async fn collection_change_target(
    pool: &PgPool,
    target: &str,
) -> Result<Option<CollectionTarget>, sqlx::Error> {
    let target = target.trim();
    // Suffix first: `/featured` or `/moderators` is what decides what the collection IS.
    let lowered = target.to_lowercase();
    let featured = if lowered.ends_with("/featured") {
        true
    } else if lowered.ends_with("/moderators") {
        false
    } else {
        // A feed, an unknown collection, or something else entirely.
        return Ok(None);
    };
    let owner_url = target[..target.len() - "/featured".len()].trim_end_matches('/');

    // A community here, by the URL this instance publishes for it.
    let local = base_url();
    if let Some(rest) = owner_url.strip_prefix(&format!("{local}/c/")) {
        let name = rest.split('/').next().unwrap_or("");
        if !name.is_empty() {
            let found: Option<(i64, String)> = sqlx::query_as(
                "SELECT id, name FROM community WHERE name = $1 AND ap_id IS NULL AND banned = FALSE",
            )
            .bind(name)
            .fetch_optional(pool)
            .await?;
            if let Some((community_id, community_name)) = found {
                return Ok(Some(CollectionTarget {
                    community_id,
                    community_name,
                    featured,
                }));
            }
        }
    }

    // A community mirrored here from a peer: the URL it publishes is its `ap_profile_id`.
    let mirrored: Option<(i64, String)> = sqlx::query_as(
        "SELECT id, name FROM community WHERE LOWER(ap_profile_id) = LOWER($1) AND banned = FALSE",
    )
    .bind(owner_url)
    .fetch_optional(pool)
    .await?;
    Ok(mirrored.map(|(community_id, community_name)| CollectionTarget {
        community_id,
        community_name,
        featured,
    }))
}

/// The object of an `Add`/`Remove` that names a post, resolved among posts this instance knows.
///
/// Upstream resolves the post by `ap_id` (`routes.py:1414`); a post this instance has never
/// seen cannot be stickied here, and this port does not fetch unknown objects inside an inbox
/// handler (the rule `mentions` states for actors).
async fn post_id_from_object(pool: &PgPool, object: &str) -> Result<Option<i64>, sqlx::Error> {
    let ap_id = object.trim();
    sqlx::query_scalar("SELECT id FROM post WHERE ap_id = $1 OR id = $2 AND ap_id IS NULL")
        .bind(ap_id)
        .bind(local_id_from(ap_id, "/post/"))
        .fetch_optional(pool)
        .await
}

/// The `Add`/`Remove` handler: one decision per target, upstream's permission rule, and a log
/// line that says which of the three it was.
async fn handle_collection_change(
    pool: &PgPool,
    activity_id: &str,
    activity: &Value,
    remote_actor: &RemoteActorRow,
    add: bool,
) -> AppResult<()> {
    let verb = if add { "Add" } else { "Remove" };
    // `target` may be a bare URL or an object with an id, as everywhere else here.
    let target = url_of(activity, "target");
    let object = url_of(activity, "object");

    let Some(collection) = collection_change_target(pool, &target).await? else {
        log_activity(pool, activity_id, verb, remote_actor.instance_id, false, Some(activity),
                     "ignored").await?;
        return Ok(());
    };

    // Upstream's permission rule (`routes.py:1403`): a moderator of that community here, or an
    // instance admin. `is_community_mod` is the crate's ONE moderator check.
    let allowed = crate::community::is_community_mod(pool, remote_actor.id, collection.community_id)
        .await?
        || crate::post::is_admin_or_staff(pool, remote_actor.id).await?;
    if !allowed {
        tracing::debug!(
            community = %collection.community_name,
            actor = %remote_actor.user_name,
            "inbound {verb} refused: not a moderator here"
        );
        log_activity(pool, activity_id, verb, remote_actor.instance_id, false, Some(activity),
                     "ignored").await?;
        return Ok(());
    }

    if collection.featured {
        let Some(post_id) = post_id_from_object(pool, &object).await? else {
            log_activity(pool, activity_id, verb, remote_actor.instance_id, false, Some(activity),
                         "ignored").await?;
            return Ok(());
        };
        sqlx::query("UPDATE post SET sticky = $1 WHERE id = $2")
            .bind(add)
            .bind(post_id)
            .execute(pool)
            .await?;
        // Upstream logs nothing for a sticky (`routes.py:1416-1425`), but the mod log is the
        // only place a peer's action becomes visible to this instance's moderators, and the
        // table has a `via_ap` column for exactly this.
        crate::modlog::add_modlog_entry(
            pool,
            if add { "sticky_post" } else { "unstick_post" },
            Some(post_id),
            None,
            Some(collection.community_id),
            Some(remote_actor.id),
            None,
            None,
            true,
        )
        .await?;
        log_activity(pool, activity_id, verb, remote_actor.instance_id, false, Some(activity),
                     "processed").await?;
        return Ok(());
    }

    // The moderators collection: the object is the actor being (un)made a moderator here.
    let Some(target_user) = user_id_by_actor_url(pool, &object).await? else {
        log_activity(pool, activity_id, verb, remote_actor.instance_id, false, Some(activity),
                     "ignored").await?;
        return Ok(());
    };

    if add {
        sqlx::query(
            r#"
            INSERT INTO community_member (user_id, community_id, role, joined)
            VALUES ($1, $2, 2, NOW())
            ON CONFLICT (user_id, community_id) DO UPDATE SET role = GREATEST(community_member.role, 2)
            "#,
        )
        .bind(target_user)
        .bind(collection.community_id)
        .execute(pool)
        .await?;
    } else {
        // Never the owner: the local route refuses that too (`community.rs::remove_moderator`).
        // moderator-check: allowed — this is a demotion (role 2 -> 1), not a permission test, and the
        // exact match is the point: an owner holds role 3 and must not be demoted by a remote Remove.
        sqlx::query(
            "UPDATE community_member SET role = 1 \
             WHERE user_id = $1 AND community_id = $2 AND role = 2",
        )
        .bind(target_user)
        .bind(collection.community_id)
        .execute(pool)
        .await?;
    }
    crate::modlog::add_modlog_entry(
        pool,
        if add { "add_mod" } else { "remove_mod" },
        None,
        None,
        Some(collection.community_id),
        Some(remote_actor.id),
        Some(target_user),
        None,
        true,
    )
    .await?;
    log_activity(pool, activity_id, verb, remote_actor.instance_id, false, Some(activity),
                 "processed").await?;
    Ok(())
}

/// The `ChooseAnswer` handler: mark one reply as the answer to a question.
///
/// Upstream `process_question_answer` (`routes.py:2426`): the object is the *reply*, and the
/// sender must be the question's author, a moderator of the community, or an instance admin.
/// The replier is told when they are local (`NOTIF_ANSWER = 12`).
async fn handle_choose_answer(
    pool: &PgPool,
    activity_id: &str,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let object = url_of(activity, "object");
    // The object is the *reply*: by the id a peer publishes, or by the id this instance
    // publishes for it (a local reply has no `ap_id`).
    let reply = sqlx::query_as::<_, (i64, i64, i64, Option<i64>, i64)>(
        "SELECT pr.id, pr.post_id, pr.user_id, p.community_id, p.user_id \
         FROM post_reply pr JOIN post p ON p.id = pr.post_id \
         WHERE pr.ap_id = $1 OR pr.id = $2",
    )
    .bind(&object)
    .bind(local_id_from(&object, "/comment/"))
    .fetch_optional(pool)
    .await?;
    let Some((reply_id, post_id, answerer_id, community_id, question_author_id)) = reply else {
        log_activity(pool, activity_id, "ChooseAnswer", remote_actor.instance_id, false,
                     Some(activity), "ignored").await?;
        return Ok(());
    };
    let allowed = remote_actor.id == question_author_id
        || match community_id {
            Some(cid) => {
                crate::community::is_community_mod(pool, remote_actor.id, cid).await?
            }
            None => false,
        }
        || crate::post::is_admin_or_staff(pool, remote_actor.id).await?;
    if !allowed {
        log_activity(pool, activity_id, "ChooseAnswer", remote_actor.instance_id, false,
                     Some(activity), "ignored").await?;
        return Ok(());
    }

    sqlx::query("UPDATE post_reply SET answer = TRUE WHERE id = $1")
        .bind(reply_id)
        .execute(pool)
        .await?;

    // Nobody to notify if the replier is elsewhere: this instance only writes local rows.
    let answerer_is_local: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM \"user\" WHERE id = $1 AND ap_id IS NULL)")
            .bind(answerer_id)
            .fetch_one(pool)
            .await?;
    if answerer_is_local && answerer_id != remote_actor.id {
        let targets = json!({
            "gen": "0",
            "post_id": post_id,
            "reply_id": reply_id,
            "requestor_id": remote_actor.id,
        });
        sqlx::query(
            r#"
            INSERT INTO notification (user_id, author_id, title, url, notif_type, subtype, targets, read)
            VALUES ($1, $2, 'Answer was chosen', $3, 12, 'answer_chosen', $4, FALSE)
            "#,
        )
        .bind(answerer_id)
        .bind(remote_actor.id)
        .bind(format!("{}/post/{}", base_url(), post_id))
        .bind(&targets)
        .execute(pool)
        .await?;
        sqlx::query("UPDATE \"user\" SET unread_notifications = unread_notifications + 1 WHERE id = $1")
            .bind(answerer_id)
            .execute(pool)
            .await?;
    }

    log_activity(pool, activity_id, "ChooseAnswer", remote_actor.instance_id, false,
                 Some(activity), "processed").await?;
    Ok(())
}

/// A user this instance knows, by the actor URL they publish.
async fn user_id_by_actor_url(pool: &PgPool, actor_url: &str) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM \"user\" WHERE (ap_profile_id = $1 OR ap_profile_id = LOWER($1)) \
         AND deleted = FALSE",
    )
    .bind(actor_url.trim())
    .fetch_optional(pool)
    .await
}

/// The post or reply a `Lock`/`Undo(Lock)` names, with what the permission check and the log need.
struct LockTarget {
    is_post: bool,
    id: i64,
    community_id: i64,
    author_id: i64,
}

/// Resolve a lockable target from the id the activity carries.
///
/// One resolver for both directions: upstream decides by looking for `/post/` or `/comment/` in
/// the id and falling back to trying a post and then a reply (`app/activitypub/routes.py:1740`),
/// which is what `local_id_from` does here — so a peer's `Lock` and the same peer's `Undo(Lock)`
/// cannot disagree about *what* they aimed at. (Upstream's own `/post/ in core_activity['object']`
/// test is a key-membership check on a dict and never matches; its fallback covers it.)
async fn resolve_lock_target(pool: &PgPool, ap_id: &str) -> AppResult<Option<LockTarget>> {
    if ap_id.contains("/post/") {
        let row: Option<(i64, i64, i64)> = sqlx::query_as(
            "SELECT id, community_id, user_id FROM post WHERE ap_id = $1 OR id = $2",
        )
        .bind(ap_id)
        .bind(local_id_from(ap_id, "/post/"))
        .fetch_optional(pool)
        .await?;
        return Ok(row.map(|(id, community_id, author_id)| LockTarget {
            is_post: true,
            id,
            community_id,
            author_id,
        }));
    }
    let row: Option<(i64, i64, i64)> = sqlx::query_as(
        "SELECT pr.id, p.community_id, pr.user_id FROM post_reply pr JOIN post p ON p.id = pr.post_id \
         WHERE pr.ap_id = $1 OR pr.id = $2",
    )
    .bind(ap_id)
    .bind(local_id_from(ap_id, "/comment/"))
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, community_id, author_id)| LockTarget {
        is_post: false,
        id,
        community_id,
        author_id,
    }))
}

/// Close or open a target's replies and record it in the moderators' log.
///
/// The effect is one function because the two inbox directions are one rule with a sign: a `Lock`
/// and an `Undo(Lock)` differ only in the state they set and the two log kinds the moderators'
/// log already uses for the local doors (`lock_post`/`unlock_post`,
/// `lock_post_reply`/`unlock_post_reply`). `crate::post::lock_reply_subtree` carries the
/// whole-branch rule for both, so "locked" means the same thing whichever door it came through.
async fn set_lock_state(
    pool: &PgPool,
    target: &LockTarget,
    locked: bool,
    actor_id: i64,
    reason: Option<&str>,
) -> AppResult<()> {
    if target.is_post {
        sqlx::query("UPDATE post SET comments_enabled = $1 WHERE id = $2")
            .bind(!locked)
            .bind(target.id)
            .execute(pool)
            .await?;
    } else {
        crate::post::lock_reply_subtree(pool, target.id, !locked).await?;
    }

    crate::modlog::add_modlog_entry(
        pool,
        match (target.is_post, locked) {
            (true, true) => "lock_post",
            (true, false) => "unlock_post",
            (false, true) => "lock_post_reply",
            (false, false) => "unlock_post_reply",
        },
        if target.is_post { Some(target.id) } else { None },
        if target.is_post { None } else { Some(target.id) },
        Some(target.community_id),
        Some(actor_id),
        Some(target.author_id),
        reason,
        true,
    )
    .await
    .map_err(AppError::Database)?;
    Ok(())
}

/// The `summary` a Lock or its Undo carries: upstream reads it from the outer activity it is
/// handling and passes it to the log, and this reads the outer one first and the wrapped one
/// second (a superset: a peer that put the reason on the `Lock` alone still gets it recorded).
fn activity_reason<'a>(activity: &'a Value, inner: Option<&'a Value>) -> Option<String> {
    [Some(activity), inner]
        .into_iter()
        .flatten()
        .find_map(|value| value.get("summary").and_then(|v| v.as_str()))
        .map(|s| s.trim().chars().take(255).collect::<String>())
        .filter(|s| !s.is_empty())
}

/// The activity type upstream calls a "user ban" (`app/activitypub/routes.py:1566`).
///
/// Three different things arrive under this one type, and upstream separates them by `target`:
///
///  * **A community ban** — `target` names a community (`target.count('/') >= 4`, upstream's own
///    test) the signer moderates. The effect here is `community_ban` through
///    `community::ban_user_from_community`, the same call the local moderation route makes, so the
///    peers' bans and ours are one shape and the target stops being able to post there.
///  * **A site ban** — `target` names an instance. Recorded in `instance_ban`, keyed by
///    *(user, instance)*, which is the table that can carry it: a ban of *our* user by a peer's
///    site is not a ban of them here, and setting this port's own `"user".banned` flag would refuse
///    their login on their own instance (`auth.rs`) — the opposite of what the peer said. Upstream
///    uses the same table for the local half (`app/activitypub/util.py:2170`) and the flag for the
///    peer half; one rule for both is a **named divergence**, and it is what makes the `Undo` exact.
///  * **A personal block** — no `target` at all, which is what Mastodon sends: a row in
///    `user_block`, the same table the local `/user/block` route writes and the block list reads.
///
/// The blocked actor is looked up **case-folded** over `ap_profile_id`, as upstream does
/// (`blocked_ap_id = core_activity['object'].lower()`), and a user this instance has never met is
/// **not created**: upstream logs `Does not exist here` and returns, because a ban of somebody we
/// hold no row for is a fact about another instance's moderation rather than about ours.
///
/// Named, not done: `removeData` (upstream deletes the banned user's content with it) and the
/// instance-admin half of the site-ban authority. Upstream requires the signer to be an admin *of
/// their own instance* (`blocker.is_instance_admin()`); this port has no writer for `instance_role`,
/// so it keeps the structural protections instead — a site ban applies only to a user on the
/// signer's own instance, a community ban only to a community the signer moderates *here*, and no
/// arrival may overwrite a ban somebody else imposed.
async fn handle_block(
    pool: &PgPool,
    ap_id: &str,
    payload: &Value,
    actor: &RemoteActorRow,
) -> AppResult<()> {
    let blocked_ap_id = payload
        .get("object")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if blocked_ap_id.is_empty() {
        log_activity(pool, ap_id, "Block", actor.instance_id, false, Some(payload), "ignored").await?;
        return Ok(());
    }

    let blocked: Option<(i64, bool, bool, Option<i64>)> = sqlx::query_as(
        r#"
        SELECT id, COALESCE(banned, FALSE), (ap_id IS NULL) AS is_local, instance_id
        FROM "user" WHERE LOWER(ap_profile_id) = $1 AND deleted = FALSE
        "#,
    )
    .bind(&blocked_ap_id)
    .fetch_optional(pool)
    .await?;
    let Some((blocked_id, _already_banned, blocked_is_local, blocked_instance_id)) = blocked else {
        tracing::debug!(object = %blocked_ap_id, "inbound Block ignored: no such user here");
        log_activity(pool, ap_id, "Block", actor.instance_id, false, Some(payload), "ignored").await?;
        return Ok(());
    };

    let reason = payload
        .get("summary")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let banned_until = payload
        .get("expires")
        .or_else(|| payload.get("endTime"))
        .and_then(|v| v.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    if payload.get("removeData").and_then(|v| v.as_bool()).unwrap_or(false) {
        // Upstream deletes the banned user's content when this is set. Named, not done: it is a
        // destructive operation over somebody else's content and none of the port's delete paths
        // are reachable from an inbound activity yet.
        tracing::info!(user_id = blocked_id, "inbound Block asks for removeData; content is not removed here");
    }

    let target = payload
        .get("target")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match target {
        // Mastodon's shape: no target, just the object. A personal block, in the table the local
        // route writes and the block list reads.
        None => {
            sqlx::query(
                "INSERT INTO user_block (user_id, blocked_id) VALUES ($1, $2) ON CONFLICT (user_id, blocked_id) DO NOTHING",
            )
            .bind(actor.id)
            .bind(blocked_id)
            .execute(pool)
            .await?;
            tracing::debug!(blocker = actor.id, blocked = blocked_id, "inbound personal Block recorded");
        }

        // Upstream: `if target.count('/') < 4:  # site ban`
        Some(site) if site.matches('/').count() < 4 => {
            let Some(blocker_instance_id) = actor.instance_id else {
                log_activity(pool, ap_id, "Block", actor.instance_id, false, Some(payload), "ignored").await?;
                return Ok(());
            };
            // A site ban is about the signer's own site: it is a statement that *their* users are
            // unwelcome there. A user of a third instance is neither ours nor theirs to ban from
            // here (upstream logs the same and returns), and a ban of one of ours is recorded
            // against their instance rather than applied to us.
            if !blocked_is_local && blocked_instance_id != Some(blocker_instance_id) {
                // A ban of a *third* instance's user. Upstream's auto-ban gate
                // (`app/activitypub/routes.py:1712-1742`): normally this is another
                // instance's moderation and not ours, but an admin who follows that
                // instance and whose keyword filter matches this reason has said
                // otherwise — adopt the ban, and record the marker that lets the
                // instance's own Undo take it back.
                if !crate::auto_ban::accepts(pool, blocker_instance_id, reason).await? {
                    tracing::debug!(
                        site = %site,
                        "inbound Block ignored: not a user of the signer's instance"
                    );
                    log_activity(pool, ap_id, "Block", actor.instance_id, false, Some(payload), "ignored").await?;
                    return Ok(());
                }
                let applied = crate::auto_ban::apply(
                    pool,
                    blocked_id,
                    blocker_instance_id,
                    banned_until,
                    _already_banned,
                )
                .await?;
                if applied {
                    crate::modlog::add_modlog_entry(
                        pool,
                        "ban_user",
                        None,
                        None,
                        None,
                        Some(actor.id),
                        Some(blocked_id),
                        reason,
                        true,
                    )
                    .await
                    .map_err(AppError::Database)?;
                }
                log_activity(pool, ap_id, "Block", actor.instance_id, false, Some(payload), "processed").await?;
                return Ok(());
            }
            // pyfedi v1.9.8 `process_banned_message` upsert: a manual ban never
            // overwrites an auto-ban marker (the marker is what an Undo from the
            // auto-banning instance is allowed to reverse).
            sqlx::query(
                r#"
                INSERT INTO instance_ban (user_id, instance_id, banned_until, auto_ban)
                VALUES ($1, $2, $3, FALSE)
                ON CONFLICT (user_id, instance_id) DO UPDATE
                    SET banned_until = EXCLUDED.banned_until
                    WHERE instance_ban.auto_ban IS NOT TRUE
                "#,
            )
            .bind(blocked_id)
            .bind(blocker_instance_id)
            .bind(banned_until)
            .execute(pool)
            .await?;
            tracing::debug!(user_id = blocked_id, instance_id = blocker_instance_id, "inbound site ban recorded");
        }

        // A community ban: `target` is the community's URL, local or mirrored here.
        Some(target_url) => {
            let community: Option<(i64, String)> = sqlx::query_as(
                "SELECT id, name FROM community WHERE LOWER(ap_profile_id) = LOWER($1) AND banned = FALSE",
            )
            .bind(target_url)
            .fetch_optional(pool)
            .await?;
            let Some((community_id, community_name)) = community else {
                // Upstream: 'Blocked or unfound community' — a peer banning somebody from a
                // community this instance does not carry is nothing to act on here.
                tracing::debug!(target = %target_url, "inbound Block ignored: no such community here");
                log_activity(pool, ap_id, "Block", actor.instance_id, false, Some(payload), "ignored").await?;
                return Ok(());
            };

            // The authority rule: the signer must moderate this community *here*. Upstream asks the
            // same (`community.is_moderator(blocker) or community.is_instance_admin(blocker)`), and
            // this is the port's single moderator predicate — the one `Lock` and `Add`/`Remove` use.
            let permitted = crate::community::is_community_mod(pool, actor.id, community_id)
                .await
                .unwrap_or(false);
            if !permitted {
                tracing::debug!(
                    community_id,
                    actor = actor.id,
                    "inbound Block ignored: sender is not a moderator here"
                );
                log_activity(pool, ap_id, "Block", actor.instance_id, false, Some(payload), "ignored").await?;
                return Ok(());
            }

            // Whose ban is it? A ban already in force here was imposed by somebody else — a local
            // moderator, or another peer — and a remote arrival replaces neither: the target is
            // already kept out, which is the whole of what this activity asks for. Upstream guards
            // this with the *site* ban flag; this port can guard it with the row itself, because
            // `community_ban.initiator_id` names who imposed it.
            let existing: Option<(Option<i64>,)> =
                sqlx::query_as("SELECT initiator_id FROM community_ban WHERE user_id = $1 AND community_id = $2")
                    .bind(blocked_id)
                    .bind(community_id)
                    .fetch_optional(pool)
                    .await?;
            if let Some((Some(initiator),)) = existing {
                if initiator != actor.id {
                    tracing::debug!(
                        community_id,
                        blocked = blocked_id,
                        "inbound Block ignored: a ban by somebody else is already in force"
                    );
                    log_activity(pool, ap_id, "Block", actor.instance_id, false, Some(payload), "ignored")
                        .await?;
                    return Ok(());
                }
            }

            crate::community::ban_user_from_community(
                pool,
                blocked_id,
                community_id,
                actor.id,
                reason,
                banned_until,
            )
            .await?;
            // The moderators' log is the only place a peer's action becomes visible to them, and
            // `via_ap` is what says an activity did it rather than a person using the panel.
            crate::modlog::add_modlog_entry(
                pool,
                "ban_user",
                None,
                None,
                Some(community_id),
                Some(actor.id),
                Some(blocked_id),
                reason,
                true,
            )
            .await?;
            tracing::info!(community = %community_name, blocked = blocked_id, "inbound community ban applied");
        }
    }

    log_activity(pool, ap_id, "Block", actor.instance_id, false, Some(payload), "processed").await?;
    Ok(())
}

/// Upstream's `Undo` of a `Block` (`app/activitypub/routes.py:1777`), with the half upstream could
/// not do: the ban is lifted **only if the signer imposed it**.
///
/// `community_ban.initiator_id` is what makes that possible, and upstream's own comment there says
/// the opposite is a defect they live with — "we'll need to know who banned a user, so this
/// activity doesn't unban a user that was bannned by a local admin". Here a peer can lift its own
/// ban and nothing else, and a moderator's ban cannot be undone from outside.
///
/// The site half is keyed by instance, so it is exact by construction: the row an instance may
/// remove is the row that instance created.
///
/// Returns whether a ban was lifted, so the caller can log a refusal as a refusal.
async fn handle_undo_block(
    pool: &PgPool,
    undo: &Value,
    inner: &Value,
    actor: &RemoteActorRow,
) -> AppResult<bool> {
    let blocked_ap_id = inner
        .get("object")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let blocked_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM \"user\" WHERE LOWER(ap_profile_id) = $1 AND deleted = FALSE",
    )
    .bind(&blocked_ap_id)
    .fetch_optional(pool)
    .await?;
    let Some(blocked_id) = blocked_id else {
        return Ok(false);
    };

    let target = inner
        .get("target")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let lifted = match target {
        Some(site) if site.matches('/').count() < 4 => {
            let Some(instance_id) = actor.instance_id else {
                return Ok(false);
            };
            // `Only reverse the ban if it was auto-applied because of this instance`
            // (`app/activitypub/routes.py:1952-1958`): for a user of a third instance the
            // marker is the whole authority this Undo has, and `reverse` both removes it
            // and lifts the ban it caused. For the signer's own user the existing row is
            // the record and removing it is the reversal.
            let blocked_instance_id: Option<i64> =
                sqlx::query_scalar("SELECT instance_id FROM \"user\" WHERE id = $1")
                    .bind(blocked_id)
                    .fetch_optional(pool)
                    .await?;
            if blocked_instance_id != Some(instance_id) {
                let reversed = crate::auto_ban::reverse(pool, blocked_id, instance_id).await?;
                if reversed {
                    crate::modlog::add_modlog_entry(
                        pool,
                        "unban_user",
                        None,
                        None,
                        None,
                        Some(actor.id),
                        Some(blocked_id),
                        activity_reason(undo, Some(inner)).as_deref(),
                        true,
                    )
                    .await
                    .map_err(AppError::Database)?;
                }
                reversed
            } else {
                sqlx::query("DELETE FROM instance_ban WHERE user_id = $1 AND instance_id = $2")
                    .bind(blocked_id)
                    .bind(instance_id)
                    .execute(pool)
                    .await?
                    .rows_affected()
                    > 0
            }
        }
        Some(target_url) => {
            let community_id: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM community WHERE LOWER(ap_profile_id) = LOWER($1)",
            )
            .bind(target_url)
            .fetch_optional(pool)
            .await?;
            let Some(community_id) = community_id else {
                return Ok(false);
            };
            let permitted = crate::community::is_community_mod(pool, actor.id, community_id)
                .await
                .unwrap_or(false);
            if !permitted {
                return Ok(false);
            }
            let lifted =
                crate::community::lift_community_ban(pool, blocked_id, community_id, Some(actor.id))
                    .await?;
            if lifted {
                crate::modlog::add_modlog_entry(
                    pool,
                    "unban_user",
                    None,
                    None,
                    Some(community_id),
                    Some(actor.id),
                    Some(blocked_id),
                    activity_reason(undo, Some(inner)).as_deref(),
                    true,
                )
                .await?;
            }
            lifted
        }
        // Mastodon's shape: no target, so the personal block is what is being undone.
        None => {
            sqlx::query("DELETE FROM user_block WHERE user_id = $1 AND blocked_id = $2")
                .bind(actor.id)
                .bind(blocked_id)
                .execute(pool)
                .await?
                .rows_affected()
                > 0
        }
    };

    Ok(lifted)
}

async fn handle_lock(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let ap_id = object_ap_id(activity);
    let reason = activity_reason(activity, None);

    let Some(target) = resolve_lock_target(pool, &ap_id).await? else {
        log_activity(pool, &activity_id, "Lock", remote_actor.instance_id, false,
                     Some(activity), "ignored").await?;
        return Ok(());
    };

    let permitted = crate::community::is_community_mod(pool, remote_actor.id, target.community_id)
        .await
        .unwrap_or(false);
    if !permitted {
        tracing::debug!(ap_id = %ap_id, "inbound Lock ignored: sender is not a moderator here");
        log_activity(pool, &activity_id, "Lock", remote_actor.instance_id, false,
                     Some(activity), "ignored").await?;
        return Ok(());
    }

    set_lock_state(pool, &target, true, remote_actor.id, reason.as_deref()).await?;

    log_activity(pool, &activity_id, "Lock", remote_actor.instance_id, false,
                 Some(activity), "processed").await?;
    Ok(())
}

/// Handle `Undo` of a `Lock`: a moderator reopens what they closed.
///
/// ActivityPub has no `Unlock` activity — upstream reaches this through the outer `Undo`
/// (`app/activitypub/routes.py:1736-1780`) — so a peer that lifts a lock sends `Undo{Lock{object}}`
/// and this instance has to understand it. Nothing here did: the *state the network agreed on* and
/// the state this instance served could not be made to agree again, and a post closed by a peer's
/// moderator stayed closed here for good. The same resolver and the same effect as `handle_lock`,
/// with the sign flipped, so the two directions cannot drift; upstream's permission rule and this
/// port's single moderator check (`community::is_community_mod`) apply to both.
///
/// An unpermitted unlock is ignored and logged, exactly as an unpermitted Lock is — the sender is
/// a stranger and the activity is theirs.
async fn handle_undo_lock(pool: &PgPool, undo: &Value, inner: &Value, remote_actor: &RemoteActorRow) -> AppResult<bool> {
    let ap_id = object_ap_id(inner);
    let reason = activity_reason(undo, Some(inner));

    let Some(target) = resolve_lock_target(pool, &ap_id).await? else {
        // Upstream logs this as a failure ('Unlock: post not found'), so it is a refusal, not a
        // no-op: the sender believes there is something to reopen.
        tracing::debug!(ap_id = %ap_id, "inbound Undo(Lock) ignored: no such target here");
        return Ok(false);
    };

    let permitted = crate::community::is_community_mod(pool, remote_actor.id, target.community_id)
        .await
        .unwrap_or(false);
    if !permitted {
        tracing::debug!(ap_id = %ap_id, "inbound Undo(Lock) ignored: sender is not a moderator here");
        return Ok(false);
    }

    set_lock_state(pool, &target, false, remote_actor.id, reason.as_deref()).await?;
    Ok(true)
}

async fn remove_like(pool: &PgPool, user_id: i64, ap_id: &str) -> AppResult<Option<(bool, i64)>> {
    let post_id: Option<i64> = sqlx::query_scalar(
        r#"
        SELECT pv.post_id FROM post_vote pv
        JOIN post p ON p.id = pv.post_id
        WHERE (p.ap_id = $1 OR p.id = $3) AND pv.user_id = $2
        "#,
    )
    .bind(ap_id)
    .bind(user_id)
    .bind(local_id_from(ap_id, "/post/"))
    .fetch_optional(pool)
    .await?;
    if let Some(id) = post_id {
        sqlx::query("DELETE FROM post_vote WHERE post_id = $1 AND user_id = $2")
            .bind(id)
            .bind(user_id)
            .execute(pool)
            .await?;
        return Ok(Some((true, id)));
    }

    let reply_id: Option<i64> = sqlx::query_scalar(
        r#"
        SELECT prv.post_reply_id FROM post_reply_vote prv
        JOIN post_reply pr ON pr.id = prv.post_reply_id
        WHERE (pr.ap_id = $1 OR pr.id = $3) AND prv.user_id = $2
        "#,
    )
    .bind(ap_id)
    .bind(user_id)
    .bind(local_id_from(ap_id, "/comment/"))
    .fetch_optional(pool)
    .await?;
    if let Some(id) = reply_id {
        sqlx::query("DELETE FROM post_reply_vote WHERE post_reply_id = $1 AND user_id = $2")
            .bind(id)
            .bind(user_id)
            .execute(pool)
            .await?;
        return Ok(Some((false, id)));
    }
    Ok(None)
}

/// The `ap_id` an activity points at, however the sender wrapped it.
///
/// `object` is usually a URL string but is sometimes an object with an `id` (and Lemmy wraps
/// votes inside an `Announce`), so every vote handler needs the same unwrapping. Factored out
/// when the second and third handlers needed it, so the three cannot disagree.
/// The local row a URL names, when the URL is one of OURS.
///
/// This port serves its own content under an id it COMPUTES — `{base}/post/{id}`
/// (`:434`), `{base}/comment/{id}` for a reply (`:557`) — because a locally-created row
/// never gets an `ap_id`: that column is filled only for content that arrived from
/// elsewhere. Every inbound handler resolved objects with `WHERE ap_id = $1`, so a peer
/// that read one of our documents and named its `id` back — which is exactly what a vote,
/// a reply, a boost and an Undo all do — matched nothing, and the activity was dropped as
/// unknown. Inbound federation therefore only ever worked for content that had itself been
/// federated in: a remote could vote on a post this instance had mirrored, and never on one
/// of ours.
///
/// The URL is parsed only when its origin is this instance's own base, so a peer cannot
/// have its own `/post/5` read as ours. `base_url()` is the same function the documents are
/// emitted with, which is the point: the two halves of federation share one naming.
fn local_id_from(url: &str, prefix: &str) -> Option<i64> {
    let base = base_url();
    let rest = url.strip_prefix(base.as_str())?.strip_prefix(prefix)?;
    rest.trim_end_matches('/').split('/').next()?.parse::<i64>().ok()
}


/// The URL a field holds, whether it is a bare string or an object with an `id` — the shape
/// `object` and `target` both take on the wire.
fn url_of(activity: &Value, key: &str) -> String {
    let value = activity.get(key).unwrap_or(&Value::Null);
    let direct = first_string(value).unwrap_or_default();
    if !direct.is_empty() {
        return direct;
    }
    value
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn object_ap_id(activity: &Value) -> String {
    let direct =
        first_string(activity.get("object").unwrap_or(&Value::Null)).unwrap_or_default();
    if !direct.is_empty() {
        return direct;
    }
    activity
        .get("object")
        .and_then(|o| o.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// Record a remote actor's reaction in the store this port keeps and serves.
///
/// Idempotent, not toggling, which is the difference between this and the local
/// `POST /api/reactions`: an inbound `EmojiReact` states a fact and may be delivered more than
/// once, while the local endpoint is a button. The shape is the local one
/// (`{"<emoji>": ["<user id>", ...]}`), so a reaction that arrives from a peer renders beside
/// one cast here.
async fn record_remote_reaction(
    pool: &PgPool,
    post: bool,
    id: i64,
    emoji: &str,
    user_id: i64,
) -> AppResult<()> {
    let current: Option<sqlx::types::Json<Value>> = if post {
        sqlx::query_scalar("SELECT emoji_reactions FROM post WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?
    } else {
        sqlx::query_scalar("SELECT emoji_reactions FROM post_reply WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?
    };
    let mut reactions = current.map(|j| j.0).unwrap_or_else(|| json!({}));
    let user = user_id.to_string();
    let entry = reactions
        .as_object_mut()
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("emoji_reactions is not an object")))?
        .entry(emoji.to_string())
        .or_insert_with(|| json!([]));
    if let Some(arr) = entry.as_array_mut() {
        if !arr.iter().any(|v| v.as_str() == Some(&user)) {
            arr.push(json!(user));
        }
    }
    let table = if post { "post" } else { "post_reply" };
    sqlx::query(&format!(
        "UPDATE {} SET emoji_reactions = $1 WHERE id = $2",
        table
    ))
    .bind(sqlx::types::Json(&reactions))
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Handle a Like (upvote) activity.
async fn handle_like(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // `EmojiReact` carries its emoji in `content` (`app/activitypub/routes.py:2356`). Upstream
    // stores it on the vote; there is no `post_vote.emoji` here, so it goes to the reaction
    // store this port already keeps and serves, which otherwise had no inbound door at all.
    let emoji = activity
        .get("content")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let ap_id = object_ap_id(activity);

    // Upstream refuses an upvote from a banned instance as well as a downvote:
    // `if can_upvote(user, liked.community) and not instance_banned(user.instance.domain)`
    // (`app/activitypub/routes.py:2350`). This is the door a defederated instance would
    // otherwise still use to move a score.
    if crate::instance_health::instance_is_banned(pool, remote_actor.instance_id).await? {
        tracing::debug!(ap_id = %ap_id, "inbound Like ignored: sender's instance is banned");
        log_activity(pool, &activity_id, "Like", remote_actor.instance_id, false, Some(activity),
                     "ignored").await?;
        return Ok(());
    }

    // Try post first. The `OR id = $2` is the resolver: a peer names the post by the id this
    // instance served it under, which is computed from the row and never stored in `ap_id`.
    let post: Option<(i64,)> = sqlx::query_as("SELECT id FROM post WHERE ap_id = $1 OR id = $2")
        .bind(&ap_id)
        .bind(local_id_from(&ap_id, "/post/"))
        .fetch_optional(pool)
        .await?;
    if let Some((post_id,)) = post {
        sqlx::query(
            r#"
            INSERT INTO post_vote (user_id, post_id, value, created_at, ap_id)
            VALUES ($1, $2, 1, NOW(), $3)
            ON CONFLICT (user_id, post_id) DO UPDATE SET value = 1
            "#,
        )
        .bind(remote_actor.id)
        .bind(post_id)
        .bind(&activity_id)
        .execute(pool)
        .await?;
        // The shared recompute, not an inline UPDATE: `voting::update_post_vote_counts` is
        // what a LOCAL vote of the same value does, and it is also the only thing that calls
        // `post::refresh_post_ranking`. The inline statement that used to be here set the
        // counters but left `ranking` at its insert-time value, so a post upvoted from a peer
        // counted in its score and sorted as though nobody had voted for it.
        crate::voting::update_post_vote_counts(pool, post_id).await?;
        if let Some(emoji) = emoji.as_deref() {
            record_remote_reaction(pool, true, post_id, emoji, remote_actor.id).await?;
        }
    } else {
        let reply: Option<(i64,)> =
            sqlx::query_as("SELECT id FROM post_reply WHERE ap_id = $1 OR id = $2")
            .bind(&ap_id)
            .bind(local_id_from(&ap_id, "/comment/"))
            .fetch_optional(pool)
            .await?;
        if let Some((reply_id,)) = reply {
            sqlx::query(
                r#"
                INSERT INTO post_reply_vote (user_id, post_reply_id, value, created_at, ap_id)
                VALUES ($1, $2, 1, NOW(), $3)
                ON CONFLICT (user_id, post_reply_id) DO UPDATE SET value = 1
                "#,
            )
            .bind(remote_actor.id)
            .bind(reply_id)
            .bind(&activity_id)
            .execute(pool)
            .await?;
            // The row alone is not the vote: a comment's score, its up/down counters and its
            // ranking are read by the thread's ordering and by the collapse and hide rules,
            // and none of them was updated here. A remote upvote on a reply used to be
            // invisible to every one of them.
            crate::voting::update_comment_vote_counts(pool, reply_id).await?;
            if let Some(emoji) = emoji.as_deref() {
                record_remote_reaction(pool, false, reply_id, emoji, remote_actor.id).await?;
            }
        }
    }

    log_activity(
        pool,
        &activity_id,
        "Like",
        remote_actor.instance_id,
        false,
        Some(activity),
        "processed",
    )
    .await?;
    Ok(())
}

/// Handle Create/Update of a post or comment from a remote actor.
async fn handle_create(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
    actor_type: &str,
) -> AppResult<()> {
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let object = activity
        .get("object")
        .ok_or_else(|| AppError::BadRequest("Create has no object".into()))?;
    let object_type = ["Page", "Article", "Link", "Note", "Question", "Event"]
        .iter()
        .find(|t| crate::utils::activity_is_type(object, &[**t]))
        .map(|t| t.to_string())
        .unwrap_or_else(|| {
            object
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string()
        });
    let object_id = object
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let is_update = crate::utils::activity_is_type(activity, &["Update"]);

    // Only handle Page/Article/Link/Note/Question/Event objects
    let content_types = ["Page", "Article", "Link", "Note", "Question", "Event"];
    if !content_types.contains(&object_type.as_str()) {
        return Err(AppError::BadRequest(format!(
            "Unacceptable type (create): {}",
            object_type
        )));
    }

    let community = find_community_for_activity(pool, activity).await?;
    let Some((community_id, _community_name, community_ap_url)) = community else {
        return Err(AppError::BadRequest(
            "Could not find community for activity".into(),
        ));
    };

    let in_reply_to = object
        .get("inReplyTo")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let title = object
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let content = object
        .get("content")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let source_md = object
        .get("source")
        .and_then(|s| s.get("content"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let published = object
        .get("published")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let nsfw = object
        .get("sensitive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let comments_enabled = object
        .get("commentsEnabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let sticky = object
        .get("stickied")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if let Some(in_reply) = in_reply_to {
        // ── It's a comment ──
        let existing: Option<(i64,)> = sqlx::query_as("SELECT id FROM post_reply WHERE ap_id = $1")
            .bind(&object_id)
            .fetch_optional(pool)
            .await?;
        if let Some((reply_id,)) = existing {
            // Update path
            sqlx::query(
                "UPDATE post_reply SET body = $1, body_html = $2, edited_at = NOW(), ap_updated = NOW() WHERE id = $3",
            )
            .bind(source_md.clone().or_else(|| content.clone()))
            .bind(content.clone())
            .bind(reply_id)
            .execute(pool)
            .await?;
            log_activity(
                pool,
                &activity_id,
                if is_update { "Update" } else { "Create" },
                remote_actor.instance_id,
                false,
                Some(activity),
                "updated",
            )
            .await?;
            return Ok(());
        }

        // Find the parent post
        // Two parameters, two binds. The statement also accepts a local id — a peer may reply to
        // `https://host/comment/12` or, in a replayed thread, name the row — and binding only the
        // url sent one value for a two-placeholder statement, which Postgres answers by refusing
        // the whole activity with a protocol error rather than a row-not-found.
        let parent: Option<(i64, Option<i64>, i32, Vec<i64>)> = sqlx::query_as(
            "SELECT id, parent_id, depth, COALESCE(path, ARRAY[]::bigint[]) FROM post_reply WHERE ap_id = $1 OR id = $2",
        )
        .bind(&in_reply)
        .bind(local_id_from(&in_reply, "/comment/"))
        .fetch_optional(pool)
        .await?;
        let (post_id, parent_id, depth, path): (i64, Option<i64>, i32, Vec<i64>) =
            if let Some((pid, parent_pid, depth, path)) = parent {
                let post_id: i64 =
                    sqlx::query_scalar("SELECT post_id FROM post_reply WHERE id = $1")
                        .bind(pid)
                        .fetch_one(pool)
                        .await?;
                (post_id, Some(pid), depth + 1, path)
            } else {
                let post_id: i64 =
                    sqlx::query_scalar("SELECT id FROM post WHERE ap_id = $1 OR id = $2")
                    .bind(&in_reply)
                    .bind(local_id_from(&in_reply, "/post/"))
                    .fetch_optional(pool)
                    .await?
                    .ok_or_else(|| AppError::BadRequest("Parent post not found".into()))?;
                (post_id, None, 0, vec![])
            };

        let body_md = source_md
            .clone()
            .unwrap_or_else(|| strip_html(content.clone().unwrap_or_default()));
        sqlx::query(
            r#"
            INSERT INTO post_reply (
                user_id, post_id, community_id, parent_id, root_id, depth, path,
                body, body_html, created_at, posted_at, nsfw, instance_id,
                ap_id, ap_create_id, ap_updated, distinguished, collapsible
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, NOW(), FALSE,
                    -- The same rule as every local write path: upstream stamps it
                    -- in its ActivityPub handler too (`app/models.py:2933`), so a
                    -- reply by the post's author federates as non-collapsible
                    -- however it reached the instance.
                    $1 IS DISTINCT FROM (SELECT user_id FROM post WHERE id = $2))
            ON CONFLICT (ap_id) DO NOTHING
            "#,
        )
        .bind(remote_actor.id)
        .bind(post_id)
        .bind(community_id)
        .bind(parent_id)
        .bind(None::<i64>)
        .bind(depth)
        .bind(&path)
        .bind(&body_md)
        .bind(content)
        .bind(published.unwrap_or_else(Utc::now))
        .bind(published.unwrap_or_else(Utc::now))
        .bind(nsfw)
        .bind(remote_actor.instance_id)
        .bind(&object_id)
        .bind(&activity_id)
        .execute(pool)
        .await?;

        sqlx::query(
            "UPDATE post SET reply_count = reply_count + 1, last_active = NOW() WHERE id = $1",
        )
        .bind(post_id)
        .execute(pool)
        .await?;

        log_activity(
            pool,
            &activity_id,
            if is_update { "Update" } else { "Create" },
            remote_actor.instance_id,
            false,
            Some(activity),
            "processed",
        )
        .await?;
        return Ok(());
    }

    // ── It's a post ──
    let existing: Option<(i64,)> = sqlx::query_as("SELECT id FROM post WHERE ap_id = $1")
        .bind(&object_id)
        .fetch_optional(pool)
        .await?;
    if let Some((post_id,)) = existing {
        sqlx::query(
            "UPDATE post SET title = $1, body = $2, body_html = $3, edited_at = NOW(), ap_updated = NOW() WHERE id = $4",
        )
        .bind(title.clone().unwrap_or_default())
        .bind(source_md.clone().or_else(|| content.clone()))
        .bind(content.clone())
        .bind(post_id)
        .execute(pool)
        .await?;
        log_activity(
            pool,
            &activity_id,
            if is_update { "Update" } else { "Create" },
            remote_actor.instance_id,
            false,
            Some(activity),
            "updated",
        )
        .await?;
        return Ok(());
    }

    let post_type = if object_type == "Note" {
        "text"
    } else {
        "link"
    };
    let url = object
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            object
                .get("attachment")
                .and_then(|a| a.get(0))
                .and_then(|a| a.get("href"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        });

    sqlx::query(
        r#"
        INSERT INTO post (
            user_id, community_id, instance_id, status, title, url, body, body_html,
            type, microblog, comments_enabled, deleted, nsfw, sticky, indexable,
            created_at, posted_at, score, up_votes, down_votes, reply_count,
            ap_id, ap_create_id, ap_updated
        )
        VALUES (
            $1, $2, $3, 1, $4, $5, $6, $7,
            $8, FALSE, $9, FALSE, $10, $11, TRUE,
            $12, $13, 1, 1, 0, 0,
            $14, $15, NOW()
        )
        ON CONFLICT (ap_id) DO NOTHING
        "#,
    )
    .bind(remote_actor.id)
    .bind(community_id)
    .bind(remote_actor.instance_id)
    .bind(title.unwrap_or_default())
    .bind(url)
    .bind(source_md.clone())
    .bind(content)
    .bind(post_type)
    .bind(comments_enabled)
    .bind(nsfw)
    .bind(sticky)
    .bind(published.unwrap_or_else(Utc::now))
    .bind(published.unwrap_or_else(Utc::now))
    .bind(&object_id)
    .bind(&activity_id)
    .execute(pool)
    .await?;

    let _ = community_ap_url;
    log_activity(
        pool,
        &activity_id,
        if is_update { "Update" } else { "Create" },
        remote_actor.instance_id,
        false,
        Some(activity),
        "processed",
    )
    .await?;
    Ok(())
}

/// Strip HTML tags for storing plain-text markdown-ish bodies.
fn strip_html(html: String) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Handle Delete of a post/comment.
async fn handle_delete(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let object = activity.get("object");
    let ap_id = match object {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(_)) => object
            .and_then(|o| o.get("id"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        _ => "".to_string(),
    };

    // A blocklist's owner deleting their list. The list itself is deleted by
    // `Delete(Blocklist)` signed by the list actor; this is the same event sent by the
    // person, and upstream accepts both (`app/activitypub/routes.py:1347`).
    if let Some(blocklist) = crate::blocklist::blocklist_actor_for_url(pool, &ap_id).await? {
        if blocklist.user_id == Some(remote_actor.id) {
            crate::blocklist::handle_delete(pool, blocklist.id).await?;
            log_activity(
                pool,
                &activity_id,
                "Delete",
                remote_actor.instance_id,
                false,
                Some(activity),
                "processed",
            )
            .await?;
            return Ok(());
        }
    }

    // Only delete if the actor is the author
    let post: Option<(i64, Option<i64>)> =
        sqlx::query_as("SELECT id, user_id FROM post WHERE ap_id = $1")
            .bind(&ap_id)
            .fetch_optional(pool)
            .await?;
    if let Some((post_id, author_id)) = post {
        if author_id == Some(remote_actor.id) {
            sqlx::query("UPDATE post SET deleted = TRUE, deleted_by = $1 WHERE id = $2")
                .bind(remote_actor.id)
                .bind(post_id)
                .execute(pool)
                .await?;
        }
    } else {
        let reply: Option<(i64, Option<i64>)> =
            sqlx::query_as("SELECT id, user_id FROM post_reply WHERE ap_id = $1")
                .bind(&ap_id)
                .fetch_optional(pool)
                .await?;
        if let Some((reply_id, author_id)) = reply {
            if author_id == Some(remote_actor.id) {
                sqlx::query("UPDATE post_reply SET deleted = TRUE, deleted_by = $1 WHERE id = $2")
                    .bind(remote_actor.id)
                    .bind(reply_id)
                    .execute(pool)
                    .await?;
            }
        }
    }

    log_activity(
        pool,
        &activity_id,
        "Delete",
        remote_actor.instance_id,
        false,
        Some(activity),
        "processed",
    )
    .await?;
    Ok(())
}

/// Handle Announce (boost) — record a boost; the remote content itself will
/// have arrived via a separate Create.
/// Normalize an ActivityPub actor reference the way pyfedi's actor cache does:
/// a dict `{"id": ...}` is unwrapped, a bare local name becomes the local
/// `/u/<name>` URL, and the result is lowercased so case variants cannot bypass
/// the local-actor check.
fn announced_actor_url(actor_value: &Value) -> Option<String> {
    let raw = match actor_value {
        Value::String(s) => s.trim(),
        Value::Object(o) => o.get("id")?.as_str()?.trim(),
        _ => return None,
    };
    if raw.is_empty() {
        return None;
    }
    let url = if !raw.contains('/') {
        let base = base_url();
        format!("{}/u/{}", base.trim_end_matches('/'), raw)
    } else {
        raw.to_string()
    };
    Some(url.to_lowercase())
}

/// True when the URL names this instance (same host, scheme ignored).
fn actor_url_is_local(url: &str) -> bool {
    let host_of = |u: &str| {
        let lower = u.to_lowercase();
        lower
            .strip_prefix("https://")
            .or_else(|| lower.strip_prefix("http://"))
            .and_then(|rest| rest.split('/').next())
            .map(|h| h.to_string())
    };
    match (host_of(url), host_of(&base_url())) {
        (Some(h), Some(local)) => h == local,
        _ => false,
    }
}

/// A verb reverse of `announced_content_not_in_announcing_community`'s content
/// set: only content-bearing activities have to name the announcing community
/// explicitly. Returns true when the object resolves to a local post/reply in a
/// DIFFERENT community.
async fn announced_id_in_other_community(
    pool: &PgPool,
    object_id: &str,
    community_id: i64,
) -> AppResult<Option<bool>> {
    if object_id.is_empty() {
        return Ok(None);
    }
    let post_cid: Option<i64> = sqlx::query_scalar(
        "SELECT community_id FROM post WHERE ap_id = $1 OR id = $2 LIMIT 1",
    )
    .bind(object_id)
    .bind(local_id_from(object_id, "/post/"))
    .fetch_optional(pool)
    .await?;
    if let Some(cid) = post_cid {
        return Ok(Some(cid != community_id));
    }
    let reply_cid: Option<i64> = sqlx::query_scalar(
        r#"
        SELECT p.community_id
        FROM post_reply r JOIN post p ON p.id = r.post_id
        WHERE r.ap_id = $1 OR r.id = $2
        LIMIT 1
        "#,
    )
    .bind(object_id)
    .bind(local_id_from(object_id, "/comment/"))
    .fetch_optional(pool)
    .await?;
    Ok(reply_cid.map(|cid| cid != community_id))
}

/// Port of upstream `announced_content_not_in_announcing_community`: an
/// announced content activity may only be vouched for by the community its
/// content belongs to. Unknown new content must name the announcing community
/// in audience/cc/to/target; fail closed otherwise.
async fn announced_content_not_in_announcing_community(
    pool: &PgPool,
    community_id: i64,
    community_url: &str,
    activity: &Value,
) -> AppResult<bool> {
    let mut act = activity;
    if act.get("type").and_then(|v| v.as_str()) == Some("Undo") {
        if let Some(inner) = act.get("object").filter(|v| v.is_object()) {
            act = inner;
        }
    }
    let activity_type = act.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if ![
        "Create",
        "Update",
        "Like",
        "Dislike",
        "EmojiReact",
        "PollVote",
        "ChooseAnswer",
        "Move",
        "Lock",
    ]
    .contains(&activity_type)
    {
        return Ok(false);
    }
    let obj = act.get("object");
    let object_id = match obj {
        Some(Value::String(s)) => Some(s.as_str()),
        Some(Value::Object(o)) => o.get("id").and_then(|v| v.as_str()),
        _ => None,
    };
    if let Some(id) = object_id {
        if let Some(other) = announced_id_in_other_community(pool, id, community_id).await? {
            if other {
                return Ok(true);
            }
            // Known local content whose community matches the announcer: the
            // check is conclusive, so do not fall through to the fail-closed
            // audience/fallback path (a Like has no audience of its own).
            return Ok(false);
        }
    }

    let mut rows: Vec<&Value> = vec![act];
    if let Some(inner) = obj.filter(|v| v.is_object()) {
        rows.push(inner);
    }
    for rj in rows {
        for loc in ["audience", "cc", "to", "target"] {
            if let Some(value) = rj.get(loc) {
                let candidates: Vec<&str> = match value {
                    Value::String(s) => vec![s.as_str()],
                    Value::Array(a) => a.iter().filter_map(|v| v.as_str()).collect(),
                    _ => vec![],
                };
                for c in candidates {
                    if c.starts_with("https://www.w3.org") || c.ends_with("/followers") {
                        continue;
                    }
                    if c.eq_ignore_ascii_case(community_url) {
                        return Ok(false);
                    }
                }
            }
        }
    }

    if let Some((cid, _, _)) = find_community_for_activity(pool, act).await? {
        return Ok(cid != community_id);
    }
    Ok(true)
}

/// pyfedi v1.9.8 Announce security. Only a community (or feed/blocklist) may
/// vouch for a dict-shaped inner activity; a Person must not be able to Announce
/// a Create/Like/Block as somebody else. The inner actor is canonicalized and
/// refused if it is local or banned, and content must belong to the announcing
/// community. Legitimate inner activities are then dispatched through the same
/// handlers as a direct delivery.
async fn handle_announced(
    pool: &PgPool,
    payload: &Value,
    outer_actor: &RemoteActorRow,
) -> AppResult<()> {
    let outer_id = payload
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let Some(inner) = payload.get("object").filter(|v| v.is_object()) else {
        return Ok(());
    };
    // Rejections are logged under the outer Announce id, matching a direct
    // inbound delivery; accepted inner handlers log their own activity id.
    let log_id = outer_id.clone();
    let reject = |reason: &str| {
        tracing::warn!(activity = %log_id, reason, "rejected announced activity");
    };

    if inner.get("id").and_then(|v| v.as_str()).map(str::is_empty).unwrap_or(true)
        || inner.get("type").and_then(|v| v.as_str()).is_none()
        || inner.get("actor").is_none()
        || inner.get("object").is_none()
    {
        reject("missing minimum fields in Announce object");
        log_activity(pool, &log_id, "Announce", outer_actor.instance_id, false, Some(payload), "failure").await?;
        return Ok(());
    }

    let outer_url = outer_actor.ap_profile_id.clone().unwrap_or_default();
    let outer_community: Option<(i64, String)> = sqlx::query_as(
        r#"
        SELECT id, ap_profile_id FROM community
        WHERE LOWER(ap_profile_id) = LOWER($1)
           OR LOWER(ap_public_url) = LOWER($1)
        LIMIT 1
        "#,
    )
    .bind(&outer_url)
    .fetch_optional(pool)
    .await?;
    // Feeds may also vouch for their members' activities. Their content is not
    // constrained by a community boundary (`announced_content_not_in_announcing_community`
    // returns false when community is None).
    let outer_feed: Option<i64> = if outer_community.is_none() {
        sqlx::query_scalar(
            r#"
            SELECT id FROM feed
            WHERE LOWER(ap_profile_id) = LOWER($1)
               OR LOWER(ap_public_url) = LOWER($1)
            LIMIT 1
            "#,
        )
        .bind(&outer_url)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };
    if outer_community.is_none() && outer_feed.is_none() {
        reject("actor is not a community, feed or blocklist");
        log_activity(pool, &log_id, "Announce", outer_actor.instance_id, false, Some(payload), "failure").await?;
        return Ok(());
    }

    let Some(inner_actor_url) = announced_actor_url(inner.get("actor").unwrap_or(&Value::Null)) else {
        reject("inner actor has no URL");
        log_activity(pool, &log_id, "Announce", outer_actor.instance_id, false, Some(payload), "failure").await?;
        return Ok(());
    };
    if actor_url_is_local(&inner_actor_url) {
        reject("announced activity claimed a local actor");
        log_activity(pool, &log_id, "Announce", outer_actor.instance_id, false, Some(payload), "failure").await?;
        return Ok(());
    }

    let mut inner_actor = find_or_create_remote_actor(pool, &inner_actor_url, None).await?;
    if inner_actor.is_none() {
        if let Ok(actor_json) = fetch_actor_json(&inner_actor_url).await {
            inner_actor = find_or_create_remote_actor(pool, &inner_actor_url, Some(&actor_json)).await?;
        }
    }
    let Some(inner_actor) = inner_actor else {
        reject("could not find inner actor");
        log_activity(pool, &log_id, "Announce", outer_actor.instance_id, false, Some(payload), "failure").await?;
        return Ok(());
    };

    // The vouched actor must be a remote User, not a community/feed row, and
    // must not be banned or deleted.
    let user_state: Option<(bool, bool, Option<String>)> = sqlx::query_as(
        r#"
        SELECT COALESCE(banned, FALSE), COALESCE(deleted, FALSE), ap_profile_id
        FROM "user"
        WHERE id = $1
        "#,
    )
    .bind(inner_actor.id)
    .fetch_optional(pool)
    .await?;
    let Some((banned, deleted, stored_ap_id)) = user_state else {
        reject("announced actor is not a user");
        log_activity(pool, &log_id, "Announce", outer_actor.instance_id, false, Some(payload), "failure").await?;
        return Ok(());
    };
    if stored_ap_id.as_deref().map(|s| s.to_lowercase()).as_deref() != Some(inner_actor_url.as_str()) {
        reject("announced actor row does not match canonical URL");
        log_activity(pool, &log_id, "Announce", outer_actor.instance_id, false, Some(payload), "failure").await?;
        return Ok(());
    }
    if banned || deleted {
        reject("announced actor is banned or deleted");
        log_activity(pool, &log_id, "Announce", outer_actor.instance_id, false, Some(payload), "failure").await?;
        return Ok(());
    }

    let inner_type = inner.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if crate::utils::activity_is_type(inner, &["Announce"]) {
        reject("nested Announce is not dispatched");
        log_activity(pool, &log_id, inner_type, outer_actor.instance_id, false, Some(payload), "failure").await?;
        return Ok(());
    }
    if let Some((community_id, community_url)) = outer_community.clone() {
        if announced_content_not_in_announcing_community(pool, community_id, &community_url, inner).await? {
            reject("announced content is not in the announcing community");
            log_activity(pool, &log_id, "Announce", outer_actor.instance_id, false, Some(payload), "failure").await?;
            return Ok(());
        }
    }

    // Delete has no content-bearing audience/cc of its own: check the target's
    // community explicitly so another community cannot announce a deletion.
    if inner_type == "Delete" {
        if let Some((community_id, _)) = outer_community.clone() {
            let target_id = inner
                .get("object")
                .and_then(|v| v.as_str())
                .or_else(|| inner.get("object").and_then(|o| o.get("id")).and_then(|v| v.as_str()))
                .unwrap_or("");
            if announced_id_in_other_community(pool, target_id, community_id).await?.unwrap_or(false) {
                reject("announced Delete targets another community");
                log_activity(pool, &log_id, "Delete", outer_actor.instance_id, false, Some(payload), "failure").await?;
                return Ok(());
            }
        }
    }

    dispatch_inbox_activity(pool, inner, &inner_actor, "user").await
}

async fn handle_announce(
    pool: &PgPool,
    activity: &Value,
    remote_actor: &RemoteActorRow,
) -> AppResult<()> {
    let activity_id = activity
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let object_id =
        first_string(activity.get("object").unwrap_or(&Value::Null)).unwrap_or_default();

    // Boost of a local post — and it can now be one: this instance's own posts are served
    // under an id computed from their row (`{base}/post/{id}`), never stored in `ap_id`, so
    // this lookup could only ever match a post federated IN from elsewhere. The comment said
    // "local post" while the query could not reach one.
    if !object_id.is_empty() {
        let post: Option<(i64,)> =
            sqlx::query_as("SELECT id FROM post WHERE ap_id = $1 OR id = $2")
            .bind(&object_id)
            .bind(local_id_from(&object_id, "/post/"))
            .fetch_optional(pool)
            .await?;
        if let Some((post_id,)) = post {
            sqlx::query(
                r#"
                INSERT INTO post_boost (user_id, post_id, created_at, ap_id)
                VALUES ($1, $2, NOW(), $3)
                ON CONFLICT DO NOTHING
                "#,
            )
            .bind(remote_actor.id)
            .bind(post_id)
            .bind(&activity_id)
            .execute(pool)
            .await?;
        }
    }

    log_activity(
        pool,
        &activity_id,
        "Announce",
        remote_actor.instance_id,
        false,
        Some(activity),
        "processed",
    )
    .await?;
    Ok(())
}

/// POST /inbox — main inbox with HTTP-signature verification and dispatch.
pub async fn inbox(
    State(pool): State<PgPool>,
    parts: axum::http::request::Parts,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<impl IntoResponse> {
    // Parse JSON body
    let mut payload: Value = serde_json::from_slice(&body)
        .map_err(|_| AppError::BadRequest("Unable to parse JSON body".into()))?;

    let activity_type = payload
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let ap_id = payload
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let actor_url = payload
        .get("actor")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // Content-Type check
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let valid_ct = content_type.contains("application/activity+json")
        || content_type.contains("application/ld+json")
        || content_type.contains("application/json");
    if !valid_ct {
        return Err(AppError::BadRequest(
            "Content-Type must be application/activity+json or application/ld+json".into(),
        ));
    }

    // Missing minimum fields → log and ignore (pyfedi returns 200)
    if ap_id.is_empty() || activity_type.is_empty() || actor_url.is_empty() {
        log_activity(
            &pool,
            &ap_id,
            &activity_type,
            None,
            false,
            Some(&payload),
            "missing_fields",
        )
        .await?;
        return Ok((StatusCode::OK, Json(json!({ "status": "ignored" }))));
    }

    // Upstream 72487b0f: concurrent deliveries from one actor must not run
    // profile-refresh/task work at the same time. Serialize the whole inbox
    // path for this actor; unrelated actors continue in parallel.
    let _actor_guard = crate::inbox_lock::lock_actor(&actor_url).await;

    let source_instance_id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM instance WHERE domain = $1")
            .bind(
                actor_url
                    .strip_prefix("https://")
                    .or_else(|| actor_url.strip_prefix("http://"))
                    .and_then(|s| s.split('/').next())
                    .unwrap_or(""),
            )
            .fetch_optional(&pool)
            .await?;

    // HTTP signature verification
    let signature_header = headers
        .get("signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if signature_header.is_empty() && payload.get("signature").is_none() {
        log_activity(
            &pool,
            &ap_id,
            &activity_type,
            source_instance_id,
            false,
            Some(&payload),
            "no_signature",
        )
        .await?;
        return Err(AppError::BadRequest("No signature header present".into()));
    }

    // The keyId in the signature points at the actor; find the actor's
    // public key. If we don't know the actor yet we can't verify, so
    // attempt to fetch and store it (matching pyfedi's find_actor_or_create).
    let key_id = http_signature::signature_key_id(&signature_header).unwrap_or_default();
    let mut key_actor_url = key_id
        .split_once('#')
        .map(|(u, _)| u.to_string())
        .unwrap_or_else(|| key_id.clone());
    if key_actor_url.is_empty() {
        // LD-only delivery (a.gup.pe/PeerTube bounce the HTTP signature):
        // resolve the actor named by the activity itself, like upstream.
        key_actor_url = actor_url.clone();
    }

    // A shared blocklist signs its own activities from `{base}/b/{name}`
    // (pyfedi v1.9.0). Dispatch before the actor lookup: a blocklist is not a `user`
    // row, so `find_or_create_remote_actor` would either invent a person with that
    // name or refuse the activity — and an `Announce(Add)` from a list is the whole
    // mechanism by which a subscriber learns a list changed.
    if let Some(blocklist) =
        crate::blocklist::blocklist_actor_for_url(&pool, &key_actor_url).await?
    {
        let outcome = crate::blocklist::handle_inbox_activity(
            &pool,
            &blocklist,
            &payload,
            &signature_header,
            parts.uri.path(),
            &body,
            &headers,
        )
        .await;
        let (status, code) = match &outcome {
            Ok(true) => (StatusCode::OK, "processed"),
            Ok(false) => (StatusCode::OK, "ignored"),
            Err(_) => (StatusCode::BAD_REQUEST, "sig_failed"),
        };
        log_activity(
            &pool,
            &ap_id,
            &activity_type,
            source_instance_id,
            false,
            Some(&payload),
            if outcome.is_ok() { code } else { "error" },
        )
        .await?;
        outcome?;
        return Ok((status, Json(json!({ "status": code }))));
    }

    let mut actor_row: Option<RemoteActorRow> =
        find_or_create_remote_actor(&pool, &key_actor_url, None).await?;
    if actor_row.is_none() {
        // fetch the actor document over HTTP
        if let Ok(actor_json) = fetch_actor_json(&key_actor_url).await {
            actor_row =
                find_or_create_remote_actor(&pool, &key_actor_url, Some(&actor_json)).await?;
        }
    }

    let Some(actor) = actor_row else {
        log_activity(
            &pool,
            &ap_id,
            &activity_type,
            source_instance_id,
            false,
            Some(&payload),
            "actor_not_found",
        )
        .await?;
        return Err(AppError::BadRequest("Actor could not be found".into()));
    };

    // The remote actor may not yet have an entry in ap_key (local actors do;
    // remote actors have their key in the user/community table). If we have
    // an ap_key row for this actor URL, prefer that (it holds the canonical
    // public key used for local actors and for test signers).
    let ap_key_public: Option<String> =
        sqlx::query_scalar("SELECT public_key FROM ap_key WHERE actor_url = $1")
            .bind(&key_actor_url)
            .fetch_optional(&pool)
            .await?;

    let public_key = ap_key_public
        .or_else(|| actor.public_key.clone())
        .unwrap_or_default();
    if public_key.is_empty() {
        log_activity(
            &pool,
            &ap_id,
            &activity_type,
            source_instance_id,
            false,
            Some(&payload),
            "no_public_key",
        )
        .await?;
        return Err(AppError::BadRequest("Actor has no public key".into()));
    }

    // Build the header map for verification
    let mut header_map: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    for (name, value) in headers.iter() {
        if let Ok(v) = value.to_str() {
            header_map.insert(name.as_str().to_lowercase(), v.to_string());
        }
    }

    // Verify the request that actually arrived. This used to hardcode
    // `POST /inbox`, which is wrong for two of this handler's three routes
    // (`/u/{username}/inbox` and `/c/{name}/inbox`): a POST to a personal inbox,
    // signed over the path it was sent to — as every sender does — was verified
    // against a different target and refused, so personal-inbox delivery could
    // not work at all. It is worse in the other direction: the verifier checked
    // a string the sender never chose, so a signature made for any path was
    // accepted here.
    // `parts.uri` is the request as it arrived — the same string the sender put
    // in `(request-target)` — rather than the route pattern or a stripped path.
    let path = parts.uri.path().to_string();
    let method = "post"; // the three inbox routes are POST-only

    let http_result = if signature_header.is_empty() {
        Err(AppError::BadRequest("No signature header present".into()))
    } else {
        http_signature::verify_request(
            method,
            &path,
            &header_map,
            &signature_header,
            &public_key,
            &body,
        )
    };
    if let Err(e) = http_result {
        // HTTP signature failed (or was absent): fall back to the embedded
        // RsaSignature2017 proof when present, and process only the document
        // rebuilt from the verified graph. This mirrors routes.py's
        // `except VerificationError: if 'signature' in request_json` branch.
        if payload.get("signature").is_some() {
            let mut verified = payload.clone();
            match crate::ld_signature::verify_and_rebuild(&mut verified, &public_key) {
                Ok(()) => {
                    payload = verified;
                }
                Err(ld_err) => {
                    log_activity(
                        &pool,
                        &ap_id,
                        &activity_type,
                        source_instance_id,
                        false,
                        Some(&payload),
                        "sig_failed",
                    )
                    .await?;
                    return Err(AppError::BadRequest(format!(
                        "Could not verify LD signature: {ld_err}"
                    )));
                }
            }
        } else {
            log_activity(
                &pool,
                &ap_id,
                &activity_type,
                source_instance_id,
                false,
                Some(&payload),
                "sig_failed",
            )
            .await?;
            return Err(e);
        }
    }

    // Update instance last_seen
    if let Some(instance_id) = actor.instance_id {
        sqlx::query("UPDATE instance SET last_seen = NOW(), dormant = FALSE WHERE id = $1")
            .bind(instance_id)
            .execute(&pool)
            .await?;
    }

    let actor_type = if sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM community WHERE LOWER(ap_profile_id) = LOWER($1))",
    )
    .bind(actor.ap_profile_id.clone().unwrap_or_default())
    .fetch_one(&pool)
    .await?
    {
        "community"
    } else {
        "user"
    };

    // v1.9.8 Announce wrapping: a dict inner activity is executed only when
    // the outer signer is allowed to vouch for it; see handle_announced.
    if activity_type == "Announce" {
        if let Some(object) = payload.get("object") {
            let ordered_items = if object
                .get("type")
                .and_then(|v| v.as_str())
                .map(|t| t == "OrderedCollection")
                .unwrap_or(false)
            {
                object.get("orderedItems").and_then(|v| v.as_array())
            } else {
                None
            };
            if let Some(items) = object.as_array().or(ordered_items) {
                for inner in items {
                    if inner.is_object() {
                        let mut wrapped = payload.clone();
                        wrapped["object"] = inner.clone();
                        handle_announced(&pool, &wrapped, &actor).await?;
                    } else {
                        // A URL string inside a list is resolved from its origin
                        // like a top-level mastodon-style boost.
                        let mut wrapped = payload.clone();
                        wrapped["object"] = inner.clone();
                        dispatch_inbox_activity(&pool, &wrapped, &actor, actor_type).await?;
                    }
                }
                crate::site_activity::mark_site_active();
                return Ok((StatusCode::ACCEPTED, Json(json!({ "status": "accepted" }))));
            }
            if object.is_object() {
                handle_announced(&pool, &payload, &actor).await?;
                crate::site_activity::mark_site_active();
                return Ok((StatusCode::ACCEPTED, Json(json!({ "status": "accepted" }))));
            }
            if let Some(object_url) = object.as_str() {
                // Mastodon-style boost: object is a URL. A Person may announce
                // it because the content is fetched from its origin, not vouched
                // for by the announcer. A local post is already present.
                let url_lower = object_url.to_lowercase();
                let host_lower = crate::config::stored_domain().to_lowercase();
                let object_host = url_lower
                    .strip_prefix("https://")
                    .or_else(|| url_lower.strip_prefix("http://"))
                    .and_then(|rest| rest.split('/').next())
                    .and_then(|authority| authority.split(':').next())
                    .unwrap_or("");
                if !host_lower.is_empty() && object_host == host_lower {
                    log_activity(
                        &pool,
                        &ap_id,
                        "Announce",
                        source_instance_id,
                        false,
                        Some(&payload),
                        "ignored",
                    )
                    .await?;
                    return Ok((StatusCode::ACCEPTED, Json(json!({ "status": "accepted" }))));
                }
                dispatch_inbox_activity(&pool, &payload, &actor, actor_type).await?;
                crate::site_activity::mark_site_active();
                return Ok((StatusCode::ACCEPTED, Json(json!({ "status": "accepted" }))));
            }
        }
    }

    dispatch_inbox_activity(&pool, &payload, &actor, actor_type).await?;
    if matches!(activity_type.as_str(), "Create" | "Update") {
        crate::site_activity::mark_site_active();
    }

    Ok((StatusCode::ACCEPTED, Json(json!({ "status": "accepted" }))))
}

/// Dispatch one verified inbox activity by its `type`. Extracted from `inbox`
/// so an Announce wrapper can dispatch its inner activity through the same
/// handlers once the outer-vouch checks in `handle_announced` pass.
async fn dispatch_inbox_activity(
    pool: &PgPool,
    payload: &Value,
    actor: &RemoteActorRow,
    actor_type: &str,
) -> AppResult<()> {
    let activity_type = {
        let types: Vec<String> = match payload.get("type") {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            _ => Vec::new(),
        };
        const KNOWN: &[&str] = &[
            "Follow",
            "Undo",
            "Announce",
            "QuoteRequest",
            "Create",
            "Update",
            "Delete",
            "Accept",
            "Reject",
            "Like",
            "EmojiReact",
            "Dislike",
            "PollVote",
            "Flag",
            "Lock",
            "Add",
            "Remove",
            "Move",
            "Block",
            "ChooseAnswer",
        ];
        KNOWN
            .iter()
            .find(|k| types.iter().any(|t| t == *k))
            .map(|k| k.to_string())
            .or_else(|| types.into_iter().next())
            .unwrap_or_default()
    };
    let ap_id = payload
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    match activity_type.as_str() {
        "Follow" => {
            handle_follow(pool, payload, actor).await?;
        }
        "Undo" => {
            handle_undo(pool, payload, actor).await?;
        }
        "Announce" => {
            handle_announce(pool, payload, actor).await?;
        }
        // Upstream's `QuoteRequest` (`routes.py:1854`) — FEP-044f, a remote actor
        // asking to quote one of our posts. Upstream answers with an `Accept`
        // whose `result` points at the quote-authorization document.
        "QuoteRequest" => {
            handle_quote_request(pool, payload, actor).await?;
        }
        // `EmojiReact` is an upvote in upstream too — `if core_activity['type'] == 'Like' or
        // core_activity['type'] == 'EmojiReact':  # Upvote` (`app/activitypub/routes.py:1304`)
        // — and upstream keeps the emoji on the vote row itself (`process_upvote` reads
        // `request_json['content']` and passes it to `liked.vote(user, 'upvote', emoji)`).
        // This schema has no `post_vote.emoji`, so the vote lands as the upvote upstream
        // makes it and the emoji is recorded where this port keeps reactions
        // (`post.emoji_reactions`, the same store the local reaction endpoint writes).
        "Like" | "EmojiReact" => {
            handle_like(pool, payload, actor).await?;
        }
        "Dislike" => {
            handle_dislike(pool, payload, actor).await?;
        }
        "PollVote" => {
            handle_poll_vote(pool, payload, actor).await?;
        }
        "Flag" => {
            handle_flag(pool, payload, actor).await?;
        }
        "Lock" => {
            handle_lock(pool, payload, actor).await?;
        }
        // Upstream: "Add mods, sticky a post, or add a community to a feed" (`routes.py:1372`)
        // and its mirror (`:1445`). Two of the three targets are expressible here; see
        // `collection_change_target`.
        "Add" => {
            handle_collection_change(pool, &ap_id, payload, actor, true).await?;
        }
        "Remove" => {
            handle_collection_change(pool, &ap_id, payload, actor, false).await?;
        }
        // Upstream's `Move` (`routes.py:1547`) — a post changing communities. `Move` carries
        // two meanings upstream (account migration too); see `handle_move` for which one this
        // is and what it does with the other.
        "Move" => {
            handle_move(pool, &ap_id, payload, actor).await?;
        }
        // Upstream's `Block` (`routes.py:1566`) — the type it calls a "user ban": a community ban,
        // a site ban, or Mastodon's personal block, told apart by `target`. See `handle_block`.
        "Block" => {
            handle_block(pool, &ap_id, payload, actor).await?;
        }
        // Upstream's `ChooseAnswer` (`routes.py:2426`): the author of a question, a community
        // moderator or an instance admin picks one reply as the answer.
        "ChooseAnswer" => {
            handle_choose_answer(pool, &ap_id, payload, actor).await?;
        }
        "Create" | "Update" => {
            handle_create(pool, payload, actor, actor_type).await?;
        }
        "Delete" => {
            handle_delete(pool, payload, actor).await?;
        }
        "Accept" => {
            // Accept of our own Follow — mark any pending follow request
            log_activity(
                pool,
                &ap_id,
                "Accept",
                actor.instance_id,
                false,
                Some(payload),
                "processed",
            )
            .await?;
        }
        "Reject" => {
            log_activity(
                pool,
                &ap_id,
                "Reject",
                actor.instance_id,
                false,
                Some(payload),
                "processed",
            )
            .await?;
        }
        other => {
            log_activity(
                pool,
                &ap_id,
                other,
                actor.instance_id,
                false,
                Some(payload),
                "ignored",
            )
            .await?;
        }
    }
    Ok(())
}

/// Extract the keyId from a Signature header (public helper).
pub fn signature_key_id(signature_header: &str) -> Option<String> {
    http_signature::signature_key_id(signature_header)
}

/// Fetch a remote actor document over HTTP (unauthenticated GET, as pyfedi
/// does for initial actor discovery).
pub async fn fetch_actor_json(url: &str) -> Result<Value, AppError> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        // Upstream 9c61f9e6: signed/actor GETs must not follow redirects.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| AppError::Internal(anyhow::anyhow!("HTTP client: {}", e)))?;
    let resp = client
        .get(url)
        .header("Accept", "application/activity+json, application/ld+json")
        .send()
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Fetch actor failed: {}", e)))?;
    if resp.status().is_success() {
        Ok(resp
            .json::<Value>()
            .await
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Fetch actor parse failed: {}", e)))?)
    } else {
        Err(AppError::NotFound("Remote actor not found".into()))
    }
}

// ---------------------------------------------------------------------------
// Router helper — call from main.rs
// ---------------------------------------------------------------------------

pub fn router() -> axum::Router<PgPool> {
    use axum::routing::{get, post as axum_post};

    axum::Router::new()
        .route("/.well-known/webfinger", get(webfinger))
        .route("/.well-known/host-meta", get(host_meta))
        .route("/.well-known/nodeinfo", get(nodeinfo_discovery))
        .route("/nodeinfo/2.0", get(nodeinfo2))
        .route("/nodeinfo/2.0.json", get(nodeinfo2))
        .route("/nodeinfo/2.1", get(nodeinfo))
        .route("/nodeinfo/2.1.json", get(nodeinfo))
        .route("/inbox", axum_post(inbox))
        .route("/u/{username}/inbox", axum_post(inbox))
        .route("/c/{name}/inbox", axum_post(inbox))
        .route("/u/{username}", get(actor))
        .route("/u/{username}/outbox", get(user_outbox))
        .route("/u/{username}/followers", get(user_followers))
        .route("/u/{username}/following", get(user_following))
        .route("/c/{name}", get(community_actor))
        .route("/c/{name}/outbox", get(community_outbox))
        .route("/c/{name}/followers", get(community_followers))
        .route("/c/{name}/featured", get(community_featured))
        .route("/c/{name}/moderators", get(community_moderators))
        // Shared blocklists (pyfedi v1.9.0, app/activitypub/routes.py:2966). The
        // actor document answers both audiences: a peer gets the `Blocklist` actor,
        // a browser gets the list itself — the same split `/b/` has upstream.
        .route("/b/{actor}", get(crate::blocklist::actor_document))
        .route("/b/{actor}/inbox", axum_post(inbox))
        .route("/b/{actor}/outbox", get(crate::blocklist::outbox_document))
        .route("/b/{actor}/following", get(crate::blocklist::following_document))
        .route("/b/{actor}/followers", get(crate::blocklist::followers_document))
        .route("/b/{actor}/moderators", get(crate::blocklist::moderators_document))
        // The FEP-044f quote authorization document. An `Accept` of a
        // `QuoteRequest` points its `result` here, and the peer dereferences it.
        .route("/quote_boost_auth", get(quote_boost_auth))
        // The ids this instance publishes as objects: `post_to_page` writes
        // `{base}/post/{id}` as a post's own `id` and `reply_to_note` writes
        // `{base}/comment/{id}` for a reply. A peer dereferences what it was given.
        .route("/post/{id}", get(post_document))
        .route("/comment/{id}", get(comment_document))
        // The two collections `post_to_page` advertises on every post: the thread's notes and
        // the thread's ids.
        .route("/post/{id}/replies", get(post_replies_document))
        .route("/post/{id}/context", get(post_context_document))
        .route("/admin/drain-send-queue", get(send_queue::drain_route))
        .route("/admin/send-queue", get(send_queue::queue_status_route))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// One test, not two: `PUBLIC_URL` is process environment and cargo runs the tests
    /// in a binary on parallel threads, so two env-mutating tests would race.
    #[test]
    fn base_url_prefers_the_deployment_public_url_and_falls_back_to_the_domain() {
        std::env::remove_var("PUBLIC_URL");
        std::env::set_var("DOMAIN", "example.test");
        assert_eq!(base_url(), "https://example.test");

        std::env::set_var("PUBLIC_URL", "http://example.test:8540/");
        assert_eq!(base_url(), "http://example.test:8540", "trailing slash is not part of the base");

        std::env::set_var("PUBLIC_URL", "   ");
        assert_eq!(base_url(), "https://example.test", "an empty PUBLIC_URL is an unset one");

        std::env::remove_var("PUBLIC_URL");
        std::env::remove_var("DOMAIN");
    }

    #[test]
    fn test_activitystreams_context_structure() {
        let ctx = activitystreams_context();
        assert!(ctx.is_array());
        let arr = ctx.as_array().unwrap();
        assert_eq!(
            arr[0].as_str().unwrap(),
            "https://www.w3.org/ns/activitystreams"
        );
        assert_eq!(arr[1].as_str().unwrap(), "https://w3id.org/security/v1");
    }

    #[test]
    fn test_post_to_page_shape() {
        let post = OutboxPostRow {
            id: 1,
            title: "Hello".into(),
            body: Some("hello body".into()),
            body_html: Some("<p>hello body</p>".into()),
            url: Some("https://example.com/link".into()),
            slug: None,
            type_: "link".into(),
            nsfw: false,
            nsfl: false,
            sticky: false,
            comments_enabled: true,
            ai_generated: false,
            indexable: true,
            posted_at: Utc::now(),
            edited_at: None,
            community_id: 1,
            community_name: "test".into(),
            community_ap_profile_id: Some("https://localhost/c/test".into()),
            author_ap_public_url: Some("https://localhost/u/alice".into()),
            author_ap_profile_id: Some("https://localhost/u/alice".into()),
            ap_id: Some("https://localhost/post/1".into()),
            ap_create_id: None,
            ap_announce_id: None,
            tags: vec!["photography".into()],
            user_id: Some(1), // the author's local id
        };
        let page = post_to_page(
            &post,
            "https://localhost/u/alice",
            "https://localhost/c/test",
            None,
        );
        // No poll: still a Page, with its `name`.
        assert_eq!(page["type"], "Page");
        assert_eq!(page["name"], "Hello");
        // A local tag becomes a federated one in this array and nowhere else: the
        // delivery path mentions hashtags here only, so an empty list means a
        // remote reader never learns the post was tagged at all.
        assert_eq!(page["tag"][0]["type"], "Hashtag");
        assert_eq!(page["tag"][0]["name"], "#photography");
        assert_eq!(page["attributedTo"], "https://localhost/u/alice");
        assert_eq!(page["to"][1], PUBLIC_COLLECTION);
        assert_eq!(page["sensitive"], false);
        assert!(page.get("context").is_some());
        assert!(page.get("published").is_some());
        // url attachment
        let attachment = page["attachment"].as_array().unwrap();
        assert_eq!(attachment[0]["type"], "Link");
    }

    #[test]
    fn test_post_to_activity_shape() {
        let post = OutboxPostRow {
            id: 2,
            title: "T".into(),
            body: None,
            body_html: None,
            url: None,
            slug: None,
            type_: "link".into(),
            nsfw: false,
            nsfl: false,
            sticky: false,
            comments_enabled: true,
            ai_generated: false,
            indexable: true,
            posted_at: Utc::now(),
            edited_at: None,
            community_id: 1,
            community_name: "test".into(),
            community_ap_profile_id: Some("https://localhost/c/test".into()),
            author_ap_public_url: Some("https://localhost/u/alice".into()),
            author_ap_profile_id: Some("https://localhost/u/alice".into()),
            ap_id: Some("https://localhost/post/2".into()),
            ap_create_id: None,
            ap_announce_id: None,
            tags: vec![],
            user_id: Some(1), // the author's local id
        };
        let activity = post_to_activity(
            &post,
            "https://localhost/c/test",
            "https://localhost/u/alice",
            None,
        );
        assert_eq!(activity["type"], "Announce");
        assert_eq!(activity["object"]["type"], "Create");
        assert_eq!(activity["object"]["object"]["type"], "Page");
        assert_eq!(activity["actor"], "https://localhost/c/test");
        assert_eq!(activity["cc"][0], "https://localhost/c/test/followers");
    }

    #[test]
    fn test_reply_to_note_shape() {
        let reply = OutboxReplyRow {
            id: 5,
            post_id: 2,
            body: Some("hi".into()),
            body_html: Some("<p>hi</p>".into()),
            parent_id: None,
            post_ap_id: Some("https://localhost/post/2".into()),
            parent_ap_id: None,
            parent_author_ap_public_url: Some("https://localhost/u/alice".into()),
            parent_author_id: Some(1),
            community_ap_profile_id: Some("https://localhost/c/test".into()),
            author_ap_public_url: Some("https://localhost/u/bob".into()),
            author_ap_profile_id: Some("https://localhost/u/bob".into()),
            author_ap_followers_url: Some("https://localhost/u/bob/followers".into()),
            community_name: "test".into(),
            created_at: Utc::now(),
            edited_at: None,
            distinguished: false,
            replies_enabled: true,
            ap_id: Some("https://localhost/comment/5".into()),
            ap_create_id: None,
            ap_announce_id: None,
            author_id: Some(1), // the author's local id
        };
        let note = reply_to_note(&reply, &[]);
        assert_eq!(note["type"], "Note");
        assert_eq!(note["inReplyTo"], "https://localhost/post/2");
        assert_eq!(note["attributedTo"], "https://localhost/u/bob");
        assert!(note["to"]
            .as_array()
            .unwrap()
            .contains(&json!(PUBLIC_COLLECTION)));
        // A reply that names nobody carries no Mention. This is the assertion the
        // port satisfied by hardcoding `"tag": []`, and it has to keep passing —
        // an empty array here means "nobody", not "not implemented".
        assert_eq!(note["tag"].as_array().unwrap().len(), 0);
        assert_eq!(note["cc"].as_array().unwrap().len(), 2);
    }

    /// A mentioned recipient reaches the federated Note twice: as a `Mention` in
    /// `tag`, and as an entry in `cc`.
    ///
    /// pyfedi does both on every recipient — `tag.append({'href':
    /// recipient.public_url(), 'name': recipient.mention_tag(), 'type': 'Mention'})`
    /// and `cc.append(recipient.public_url())` (`app/shared/tasks/notes.py:155-158`)
    /// — and a remote instance reads the first to render the link. Before this,
    /// `tag` was the literal `[]` and a mention was invisible in federation even
    /// though the body text named someone.
    #[test]
    fn test_reply_to_note_carries_a_mention_in_tag_and_cc() {
        let reply = OutboxReplyRow {
            id: 5,
            post_id: 2,
            body: Some("hi @carol@localhost".into()),
            body_html: Some("<p>hi @carol@localhost</p>".into()),
            parent_id: None,
            post_ap_id: Some("https://localhost/post/2".into()),
            parent_ap_id: None,
            parent_author_ap_public_url: Some("https://localhost/u/alice".into()),
            parent_author_id: Some(1),
            community_ap_profile_id: Some("https://localhost/c/test".into()),
            author_ap_public_url: Some("https://localhost/u/bob".into()),
            author_ap_profile_id: Some("https://localhost/u/bob".into()),
            author_ap_followers_url: Some("https://localhost/u/bob/followers".into()),
            community_name: "test".into(),
            created_at: Utc::now(),
            edited_at: None,
            distinguished: false,
            replies_enabled: true,
            ap_id: Some("https://localhost/comment/5".into()),
            ap_create_id: None,
            ap_announce_id: None,
            author_id: Some(1), // the author's local id
        };
        let carol = MentionRecipient {
            user_id: 3,
            href: "https://localhost/u/carol".into(),
            name: "@carol@localhost".into(),
            is_local: true,
            inbox_url: None,
        };

        let note = reply_to_note(&reply, std::slice::from_ref(&carol));
        assert_eq!(note["tag"][0]["type"], "Mention");
        assert_eq!(note["tag"][0]["href"], "https://localhost/u/carol");
        assert_eq!(note["tag"][0]["name"], "@carol@localhost");
        assert!(note["cc"]
            .as_array()
            .unwrap()
            .contains(&json!("https://localhost/u/carol")));
    }

    #[test]
    fn test_gibberish_unique() {
        let a = gibberish(15);
        let b = gibberish(15);
        assert_eq!(a.len(), 15);
        assert_ne!(a, b);
    }

    /// A remote community's `defaultHashtag` arrives on its actor document, and its
    /// **absence clears** the stored value.
    ///
    /// That second half is upstream's exact shape —
    /// `community.default_hashtag = activity_json['defaultHashtag'] if
    /// 'defaultHashtag' in activity_json else ''` (`app/activitypub/util.py:761`) — and
    /// it is the opposite of what an upsert normally does with a missing field, so it
    /// is pinned here rather than left to the next reader to infer.
    #[tokio::test]
    async fn remote_community_default_hashtag_is_applied_and_absence_clears_it() {
        let db_url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed@localhost/piefed".to_string());
        let pool = match sqlx::PgPool::connect(&db_url).await {
            Ok(p) => p,
            Err(_) => {
                eprintln!("SKIP: no database at {}", db_url);
                return;
            }
        };

        let remote = format!("{}/c/remote_{}", "https://remote.example", gibberish(8));
        // The community's name is derived from `preferredUsername` (`c{preferred}`), and
        // test data accumulates across runs, so a constant here collides with the
        // previous run's row on `community_name_key` — a unique constraint the
        // `ON CONFLICT (ap_profile_id)` clause does not cover.
        let preferred = format!("remote_comm_{}", gibberish(8));
        let actor = |hashtag: Option<&str>| {
            let mut doc = json!({
                "id": remote,
                "type": "Group",
                "preferredUsername": preferred,
                "inbox": format!("{remote}/inbox"),
                "outbox": format!("{remote}/outbox"),
                "endpoints": {"sharedInbox": format!("{remote}/inbox")},
                "publicKey": {"publicKeyPem": "-----BEGIN PUBLIC KEY-----"}
            });
            if let Some(h) = hashtag {
                doc["defaultHashtag"] = json!(h);
            }
            doc
        };

        let (kind, id, _) = upsert_remote_actor(&pool, &actor(Some("remote-default")))
            .await
            .unwrap();
        assert_eq!(kind, "community");
        let stored: Option<String> =
            sqlx::query_scalar("SELECT default_hashtag FROM community WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            stored.as_deref(),
            Some("remote-default"),
            "a remote community's hashtag is stored when it sends one"
        );

        // The actor above has no `name`, so the community's title is NULL — which is
        // legal in upstream and was not survivable here: the listing decoded it into a
        // `String` and returned 500, so one nameless remote actor took the community
        // list down for every reader. A template renders NULL as empty; this must too.
        let listed = crate::community::list(
            axum::extract::State(pool.clone()),
            axum::extract::Query(crate::community::ListCommunitiesQuery {
                sort: None,
                search: None,
                page: Some(1),
                per_page: Some(50),
            }),
        )
        .await;
        assert!(
            listed.is_ok(),
            "a community with a NULL title must not break the listing: {:?}",
            listed.err()
        );

        let (_kind, again, _) = upsert_remote_actor(&pool, &actor(None)).await.unwrap();
        assert_eq!(again, id, "the same actor id is the same community");
        let cleared: Option<String> =
            sqlx::query_scalar("SELECT default_hashtag FROM community WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            cleared.as_deref(),
            Some(""),
            "an actor that does not send defaultHashtag CLEARS the stored value — upstream \
             writes '' for the absent case rather than preserving what was there"
        );
    }

    /// A remote `defaultHashtag` wider than the column is clamped, and the actor still lands.
    ///
    /// Upstream stores this field unchecked (`app/activitypub/util.py:761`) into a
    /// `VARCHAR(75)`, so an over-long value from a remote instance makes the receiving
    /// instance fail the whole actor update — a cosmetic field taking down a federation
    /// handler, on the input path where the sender is not ours to correct. Clamping is a
    /// deliberate divergence, recorded as such; the other half of the assertion is what makes
    /// it meaningful: the update must still create the community, so the clamp cannot have
    /// been achieved by discarding the actor.
    #[tokio::test]
    async fn a_remote_default_hashtag_wider_than_the_column_is_clamped_and_the_update_lands() {
        let db_url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed@localhost/piefed".to_string());
        let pool = match sqlx::PgPool::connect(&db_url).await {
            Ok(p) => p,
            Err(_) => {
                eprintln!("SKIP: no database at {}", db_url);
                return;
            }
        };

        let remote = format!("{}/c/remote_{}", "https://remote.example", gibberish(8));
        let preferred = format!("wide_comm_{}", gibberish(8));
        let doc = json!({
            "id": remote,
            "type": "Group",
            "preferredUsername": preferred,
            "inbox": format!("{remote}/inbox"),
            "outbox": format!("{remote}/outbox"),
            "endpoints": {"sharedInbox": format!("{remote}/inbox")},
            "publicKey": {"publicKeyPem": "-----BEGIN PUBLIC KEY-----"},
            "defaultHashtag": "h".repeat(120),
        });

        let (kind, id, _) = upsert_remote_actor(&pool, &doc).await.unwrap();
        assert_eq!(
            kind, "community",
            "an over-long hashtag must not stop the actor landing"
        );

        let stored: Option<String> =
            sqlx::query_scalar("SELECT default_hashtag FROM community WHERE id = $1")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let stored = stored.unwrap_or_default();
        assert_eq!(
            stored.chars().count(),
            crate::community::DEFAULT_HASHTAG_MAX,
            "the stored hashtag must be clamped to the column's width, not left to Postgres: {stored:?}"
        );
        assert!(
            stored.chars().all(|c| c == 'h'),
            "clamping must keep the value's own characters, not substitute something else"
        );
    }

    /// Full signed round-trip through the inbox: a Follow signed with a
    /// freshly generated keypair (registered in ap_key) must verify, create
    /// a follow record, and enqueue an Accept reply. This test talks to the
    /// real Postgres dev DB (DATABASE_URL) so it exercises the full stack.
    #[tokio::test]
    async fn signed_follow_roundtrip() {
        let db_url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed@localhost/piefed".to_string());
        let pool = match sqlx::PgPool::connect(&db_url).await {
            Ok(p) => p,
            Err(_) => {
                eprintln!("SKIP: no database at {}", db_url);
                return;
            }
        };

        // Fresh remote actor identity (username unique per run)
        let remote_name = format!("remote_{}_{}", std::process::id(), gibberish(6));
        let remote_url = format!("{}/u/{}", base_url(), remote_name);
        let (priv_pem, pub_pem) = crate::http_signature::generate_keypair().unwrap();

        // Register the remote actor's key in ap_key so inbox verification
        // can resolve the keyId.
        sqlx::query(
            "INSERT INTO ap_key (actor_url, private_key, public_key) VALUES ($1, $2, $3)
             ON CONFLICT (actor_url) DO UPDATE SET private_key = $2, public_key = $3",
        )
        .bind(&remote_url)
        .bind(&priv_pem)
        .bind(&pub_pem)
        .execute(&pool)
        .await
        .unwrap();

        // Provision a local target user (real DB row via the same INSERT the
        // register endpoint uses) so the Follow can target a local actor.
        let target_name = format!("target_{}_{}", std::process::id(), gibberish(6));
        let (target_user_id,): (i64,) = sqlx::query_as(
            r#"
            INSERT INTO "user" (user_name, email, password_hash, created, last_seen)
            VALUES ($1, $2, $3, NOW(), NOW())
            RETURNING id
            "#,
        )
        .bind(&target_name)
        .bind(format!("{}@test.local", target_name))
        .bind("x")
        .fetch_one(&pool)
        .await
        .unwrap();
        let target_url = format!("{}/u/{}", base_url(), target_name);
        // The Follow handler looks up the target via find_local_actor_by_url,
        // which requires the local user row's ap_profile_id to be set. The
        // test user above was created by direct SQL without provisioning, so
        // set ap_profile_id/ap_public_url explicitly to the actor URL.
        let target_actor_url = format!("{}/u/{}", base_url(), target_name);
        sqlx::query("UPDATE \"user\" SET ap_profile_id = $1, ap_public_url = $1 WHERE id = $2")
            .bind(&target_actor_url)
            .bind(target_user_id)
            .execute(&pool)
            .await
            .unwrap();

        // Build the Follow activity
        let follow_id = format!("{}/activities/follow/{}", base_url(), gibberish(12));
        let body = serde_json::to_vec(&json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": follow_id,
            "type": "Follow",
            "actor": remote_url,
            "to": [target_actor_url],
            "object": target_actor_url
        }))
        .unwrap();

        // Sign it like an outbound request
        let headers = crate::http_signature::sign_request(
            "POST",
            &format!("{}/inbox", base_url()),
            Some(&body),
            &priv_pem,
            &format!("{}#main-key", remote_url),
        )
        .unwrap();

        // Replay as an incoming request
        let mut incoming: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for (k, v) in &headers {
            incoming.insert(k.to_lowercase(), v.clone());
        }
        incoming.insert(
            "host".into(),
            base_url().trim_start_matches("http://").to_string(),
        );
        // The signing string lowercases header names; make sure our incoming
        // map keys match (they already are lowercase) and that `digest` etc.
        // are present — they are (copied verbatim above).
        // NOTE: the signer signs `host: <host>` (no scheme); the verifier must
        // see the same value. base_url() includes the scheme, so strip it
        // (both http and https).
        let base = base_url();
        let host_only = base
            .strip_prefix("https://")
            .or_else(|| base.strip_prefix("http://"))
            .unwrap_or(&base)
            .to_string();
        incoming.insert("host".into(), host_only.clone());
        let signature = headers.get("Signature").unwrap();

        // Verify the signature against the registered public key
        let verify_result = crate::http_signature::verify_request(
            "post", "/inbox", &incoming, signature, &pub_pem, &body,
        );
        if let Err(e) = verify_result {
            panic!("signature verification failed: {:?}", e);
        }

        // Now process through the real handler path: feed the activity to the
        // inbox dispatch directly (the HTTP handler performs signature
        // verification, which we already exercised above; here we run the
        // activity-type dispatch against the real DB).
        let payload: Value = serde_json::from_slice(&body).unwrap();
        // The Follow handler needs the remote actor's REAL DB row (id) to
        // insert into user_follower, so create it via upsert_remote_actor with
        // a minimal actor document (same path the inbox uses when it can't
        // find the actor).
        let actor_doc = json!({
            "@context": "https://www.w3.org/ns/activitystreams",
            "id": remote_url,
            "type": "Person",
            "preferredUsername": remote_name,
            // A host that is not this instance: the Accept is addressed here, and an
            // inbox inside our own domain is an activity addressed to ourselves.
            "inbox": "http://127.0.0.1:9/u/remote/inbox",
            "publicKey": {
                "id": format!("{}#main-key", remote_url),
                "owner": remote_url,
                "publicKeyPem": pub_pem
            }
        });
        // Clear this test's own inbox BEFORE the follow, not before the count: every
        // run from before the cleanup below was fixed left its Accept behind (the
        // cleanup named `send_queue.inbox_url`, a column that does not exist, and
        // discarded the error), so an exact count would otherwise measure the residue
        // of five runs. Emptying it after the follow deletes the row under test.
        sqlx::query("DELETE FROM send_queue WHERE payload->>'url' = $1")
            .bind("http://127.0.0.1:9/u/remote/inbox")
            .execute(&pool)
            .await
            .expect("clear the follower's inbox before the follow");

        let (_kind, _rid, _) = upsert_remote_actor(&pool, &actor_doc).await.unwrap();
        // upsert_remote_actor stores the remote actor's user row with
        // ap_profile_id = actor_id.to_lowercase(). Our remote_url may contain
        // uppercase; normalize to match (find_or_create_remote_actor also
        // lowercases when looking up).
        let remote_row = find_or_create_remote_actor(&pool, &remote_url.to_lowercase(), None)
            .await
            .unwrap()
            .expect("remote actor should resolve after upsert");
        let result = handle_follow(&pool, &payload, &remote_row).await;
        assert!(
            result.is_ok(),
            "inbox processing failed: {:?}",
            result.err()
        );

        // A follow record must exist: the remote actor (a "user" row created
        // by upsert_remote_actor) must have been added to the target's
        // followers (user_follower.follower_id → user.id).
        let follow_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_follower uf
             JOIN \"user\" u ON uf.follower_id = u.id
             WHERE u.ap_profile_id = $1 OR u.user_name = $2",
        )
        .bind(&remote_url.to_lowercase())
        .bind(format!("u{}", remote_name.to_lowercase()))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(follow_count, 1, "Follow must create a user_follower row");
        // Also confirm the target is the user we provisioned
        let target_check: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM user_follower WHERE user_id = $1")
                .bind(target_user_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(target_check, 1, "target user must be the follow target");

        // An Accept reply must be enqueued for delivery to the follower — to THIS
        // follower's inbox, and without filtering on `sent`: the claim is that the
        // Accept was queued, and a drain may legitimately have delivered it since.
        // The first version counted Accepts anywhere in the queue, so it passed on
        // other tests' rows long after this one stopped producing any.
        let accept_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM send_queue WHERE payload->>'url' = $1 \
             AND payload::text LIKE '%Accept%'",
        )
        .bind("http://127.0.0.1:9/u/remote/inbox")
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            accept_count, 1,
            "the Follow must be answered with exactly one Accept, addressed to the \
             follower's inbox"
        );

        // Clean up test rows so the dev DB stays tidy. Not `let _ =`: this block named
        // two columns that do not exist (`send_queue.inbox_url`, `"user".username`),
        // so every statement here failed silently and the row it was meant to remove —
        // an Accept addressed to our own domain — stayed in the queue for every later
        // run to trip over. A cleanup that cannot work must not be silent.
        sqlx::query("DELETE FROM user_follower WHERE follower_id IN (SELECT id FROM \"user\" WHERE user_name = $1)")
            .bind(&remote_name)
            .execute(&pool)
            .await
            .expect("clean up the follow row");
        sqlx::query("DELETE FROM send_queue WHERE payload->>'url' = $1")
            .bind("http://127.0.0.1:9/u/remote/inbox")
            .execute(&pool)
            .await
            .expect("clean up the queued Accept");
        sqlx::query("DELETE FROM \"user\" WHERE user_name = ANY($1)")
            .bind(&vec![remote_name.clone(), target_name.clone()])
            .execute(&pool)
            .await
            .expect("clean up the test users");
        sqlx::query("DELETE FROM ap_key WHERE actor_url = $1")
            .bind(&remote_url)
            .execute(&pool)
            .await
            .expect("clean up the test key");
    }

    // ── Outbound Follow and Undo{Follow} ─────────────────────────────────────
    //
    // Upstream has two Follows that are not the same message — a user follow to
    // the user's inbox, a community follow to the community's inbox
    // (`app/community/routes.py:884-893` vs `app/activitypub/routes.py:912`) — and
    // an Undo whose `object` is the *original Follow*, not the target's url
    // (`app/shared/tasks/follows.py:145`). Every failure here is silent: an
    // activity sent to an inbox nobody watches is accepted by nobody and
    // reported by nothing, so each clause is pinned rather than inferred.

    async fn test_pool_or_skip() -> Option<sqlx::PgPool> {
        let url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://piefed:piefed_secret@localhost/piefed".to_string());
        match sqlx::PgPool::connect(&url).await {
            Ok(p) => Some(p),
            Err(_) => {
                eprintln!("SKIP: no database at {}", url);
                None
            }
        }
    }

    /// A local user with an actor url, which is what a Follow is signed as.
    async fn a_local_follower(pool: &sqlx::PgPool) -> (i64, String) {
        let name = format!("follower_{}_{}", std::process::id(), gibberish(6));
        let (id,): (i64,) = sqlx::query_as(
            r#"
            INSERT INTO "user" (user_name, email, password_hash, created, last_seen)
            VALUES ($1, $2, 'x', NOW(), NOW())
            RETURNING id
            "#,
        )
        .bind(&name)
        .bind(format!("{}@test.local", name))
        .fetch_one(pool)
        .await
        .expect("create the local follower");
        let actor = format!("{}/u/{}", base_url(), name);
        sqlx::query(r#"UPDATE "user" SET ap_profile_id = $1, ap_public_url = $1 WHERE id = $2"#)
            .bind(&actor)
            .bind(id)
            .execute(pool)
            .await
            .expect("give the local follower an actor url");
        (id, actor)
    }

    /// A remote community, created the way the inbox creates one, and its inbox.
    ///
    /// The id carries an uppercase segment on purpose: this port stores the
    /// matching key lowercased and the peer's published url verbatim, and a
    /// fixture with an all-lowercase id would make the two indistinguishable —
    /// the test would pass whichever column the code named.
    async fn a_remote_community(pool: &sqlx::PgPool) -> (String, String) {
        let remote = format!("https://remote.example/c/X{}/y", gibberish(6));
        let preferred = format!("comm_{}", gibberish(8));
        let doc = json!({
            "id": remote,
            "type": "Group",
            "preferredUsername": preferred,
            "inbox": format!("{remote}/inbox"),
            "outbox": format!("{remote}/outbox"),
            "endpoints": {"sharedInbox": format!("{remote}/inbox")},
            "publicKey": {"publicKeyPem": "-----BEGIN PUBLIC KEY-----"}
        });
        let (kind, id, _) = upsert_remote_actor(pool, &doc)
            .await
            .expect("create the remote community");
        assert_eq!(kind, "community");
        let inbox: String = sqlx::query_scalar("SELECT ap_inbox_url FROM community WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .expect("read the remote community's inbox");
        (remote, inbox)
    }

    /// The newest activities queued for one inbox, newest first.
    async fn queued_for(pool: &sqlx::PgPool, inbox: &str, limit: i64) -> Vec<Value> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT payload::text FROM send_queue
             WHERE payload->>'url' = $1 ORDER BY id DESC LIMIT $2",
        )
        .bind(inbox)
        .bind(limit)
        .fetch_all(pool)
        .await
        .expect("read the send queue");
        rows.into_iter()
            .map(|(payload,)| {
                let doc: Value = serde_json::from_str(&payload).expect("send_queue payload is JSON");
                doc["body"].clone()
            })
            .collect()
    }

    async fn clean_up(pool: &sqlx::PgPool, inbox: &str, user_id: i64, remote: &str) {
        sqlx::query("DELETE FROM send_queue WHERE payload->>'url' = $1")
            .bind(inbox)
            .execute(pool)
            .await
            .expect("clean up the queued activities");
        sqlx::query("DELETE FROM ap_key WHERE actor_url = $1")
            .bind(remote)
            .execute(pool)
            .await
            .expect("clean up the remote key");
        sqlx::query("DELETE FROM community WHERE ap_profile_id = $1")
            .bind(remote)
            .execute(pool)
            .await
            .expect("clean up the remote community");
        sqlx::query(r#"DELETE FROM "user" WHERE id = $1"#)
            .bind(user_id)
            .execute(pool)
            .await
            .expect("clean up the local follower");
    }

    #[tokio::test]
    async fn a_community_follow_goes_to_the_community_inbox_and_names_the_community() {
        let Some(pool) = test_pool_or_skip().await else {
            return;
        };
        let (user_id, _actor) = a_local_follower(&pool).await;
        let (remote, inbox) = a_remote_community(&pool).await;

        enqueue_follow_to(&pool, user_id, &remote, TargetKind::Community)
            .await
            .expect("enqueue the community follow");

        let queued = queued_for(&pool, &inbox, 1).await;
        assert_eq!(queued.len(), 1, "a community follow is delivered once");
        let body = &queued[0];
        assert_eq!(body["type"], "Follow");
        assert_eq!(
            body["object"], remote,
            "the object is the community's own actor url, not the follower's"
        );
        assert_ne!(
            body["object"], remote.to_lowercase(),
            "the object must keep the peer's own casing: ap_profile_id is the lowercased \
             matching key, ap_public_url is what the peer published, and a peer that \
             published an uppercase path does not recognise the lowercased one"
        );
        assert_eq!(body["to"][0], remote);
        assert!(
            body["id"].as_str().is_some_and(|id| !id.is_empty()),
            "a Follow must carry an id, because the Undo has to name the same one"
        );

        clean_up(&pool, &inbox, user_id, &remote).await;
    }

    #[tokio::test]
    async fn an_undo_nests_one_follow_id_however_often_it_is_sent() {
        let Some(pool) = test_pool_or_skip().await else {
            return;
        };
        let (user_id, _actor) = a_local_follower(&pool).await;
        let (remote, inbox) = a_remote_community(&pool).await;

        enqueue_undo_follow(&pool, user_id, &remote, TargetKind::Community)
            .await
            .expect("enqueue the first undo");
        enqueue_undo_follow(&pool, user_id, &remote, TargetKind::Community)
            .await
            .expect("enqueue the retried undo");

        let queued = queued_for(&pool, &inbox, 2).await;
        assert_eq!(queued.len(), 2);
        let (second, first) = (&queued[0], &queued[1]);
        assert_eq!(first["type"], "Undo");
        assert_eq!(
            first["object"]["type"], "Follow",
            "an Undo of a Follow nests the Follow, not the target's url"
        );
        assert_eq!(first["object"]["object"], remote);
        assert_eq!(
            first["object"]["id"], second["object"]["id"],
            "the same relationship must name the same Follow every time: a random id              leaves the peer holding a Follow it was told to withdraw"
        );
        assert_ne!(first["id"], second["id"], "each Undo is its own activity");

        clean_up(&pool, &inbox, user_id, &remote).await;
    }

    #[tokio::test]
    async fn a_local_community_is_not_a_follow_target() {
        let Some(pool) = test_pool_or_skip().await else {
            return;
        };
        let name = format!("local_{}_{}", std::process::id(), gibberish(6));
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO community (name, last_active) VALUES ($1, NOW()) RETURNING id",
        )
        .bind(&name)
        .fetch_one(&pool)
        .await
        .expect("create a local community");
        // A local community has an actor url like a remote one, which is why the
        // kind alone is not enough: `ap_id IS NULL` is what says "this row is
        // ours" and there is no peer to notify about a local membership.
        sqlx::query("UPDATE community SET ap_profile_id = $1 WHERE id = $2")
            .bind(format!("{}/c/{}", base_url(), name))
            .bind(id)
            .execute(&pool)
            .await
            .expect("give the local community an actor url");

        let target = format!("{}/c/{}", base_url(), name);
        assert!(
            resolve_follow_target(&pool, &target, TargetKind::Community)
                .await
                .is_none(),
            "a local community must not resolve to a delivery target"
        );

        sqlx::query("DELETE FROM community WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await
            .expect("clean up the local community");
    }

    #[tokio::test]
    async fn a_follow_of_an_actor_we_do_not_know_queues_nothing() {
        let Some(pool) = test_pool_or_skip().await else {
            return;
        };
        let (user_id, _actor) = a_local_follower(&pool).await;
        let ghost = format!("https://nobody.example/u/{}/inbox", gibberish(8));

        enqueue_follow_to(&pool, user_id, "https://nobody.example/u/ghost", TargetKind::User)
            .await
            .expect("an unknown target is not an error");

        let queued: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM send_queue WHERE payload->>'url' LIKE '%nobody.example%'",
        )
        .fetch_one(&pool)
        .await
        .expect("count the queue");
        assert_eq!(queued, 0, "there is no inbox to deliver to; {ghost}");

        sqlx::query(r#"DELETE FROM "user" WHERE id = $1"#)
            .bind(user_id)
            .execute(&pool)
            .await
            .expect("clean up the local follower");
    }
}
