//! Community RSS feed ingestion — the port of pyfedi's `rss_feeds()` task
//! (`app/cli.py`).
//!
//! Upstream runs that function from celery beat. This build has no task queue,
//! so the same work is driven two ways: a background tokio ticker started in
//! `main.rs` (`RSS_TICK_SECONDS`, 0 disables) and, for tests and for an admin
//! who wants a feed pulled now, `POST /api/admin/rss/run` — which is also what
//! makes the behaviour reachable over HTTP without waiting on a clock.
//!
//! The rules that are easy to get wrong, all of them upstream's:
//!
//! * **The first fetch of a feed creates no posts.** Every current GUID is
//!   recorded and the posts are skipped, so pointing a community at an archive
//!   with 300 entries does not flood it. Only items that appear afterwards
//!   become posts.
//! * **Provenance is the GUID** (`id`, else the link, else a digest of
//!   title|published|description), unique per feed. Re-runs therefore never
//!   duplicate a post, even when the item is edited.
//! * **A feed that has failed 30 times is left alone**, so a dead URL costs 30
//!   checks and then nothing. Any success resets the count.
//! * Posts are authored by a single `feed_bot` account, created on demand.
//!
//! Two deliberate deviations from upstream, both marked in the code below: the
//! conditional request is actually sent (upstream handles a 304 but never sends
//! the headers that would earn one), and a banned community is skipped.

use serde::Serialize;
use sqlx::PgPool;

use crate::error::AppResult;

/// Author of every ingested post. Upstream finds or creates this account on
/// each run; it is a bot, so the viewer's `ignore_bots` setting can filter it.
pub const FEED_BOT_USERNAME: &str = "feed_bot";

/// Upstream's ceiling: `RssFeed.error_count < 30`. A feed that has failed this
/// many times in a row is not tried again until an admin edits it (which resets
/// the count).
pub const MAX_CONSECUTIVE_ERRORS: i32 = 30;

/// Upstream shortens the title to 250 and the body to 500 characters.
pub const TITLE_LIMIT: usize = 250;
pub const BODY_LIMIT: usize = 500;

const FETCH_TIMEOUT_SECS: u64 = 20;

#[derive(Debug, Default, Serialize)]
pub struct IngestSummary {
    pub feeds_due: usize,
    pub feeds_ok: usize,
    pub feeds_failed: usize,
    /// Feeds seen for the first time: their entries were recorded, not posted.
    pub feeds_first_fetch: usize,
    pub items_recorded: usize,
    pub posts_created: usize,
    pub items_failed: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, sqlx::FromRow)]
struct DueFeed {
    id: i64,
    url: String,
    community_name: String,
    check_frequency: i32,
    etag: Option<String>,
    last_modified: Option<String>,
    flair_id: Option<i64>,
}
// ---------------------------------------------------------------------------
// The task
// ---------------------------------------------------------------------------

/// Process every feed that is due for a check. `limit` bounds how many feeds
/// one run takes on, so a large backlog cannot hold the request open forever.
///
/// `only_feed` restricts the run to a single feed. That is what
/// `POST /api/admin/rss/run?feed_id=` uses — an admin who wants *this* feed
/// pulled now should not have to wait for a sweep that also fetches 25 others
/// — and it is what makes the integration tests deterministic: the sweep is
/// global by nature, so two tests calling it at once would each consume the
/// other's feed.
pub async fn process_due_feeds(
    pool: &PgPool,
    limit: i64,
    only_feed: Option<i64>,
) -> AppResult<IngestSummary> {
    let mut summary = IngestSummary::default();

    let feeds = sqlx::query_as::<_, DueFeed>(
        r#"
        SELECT f.id, f.url, c.name AS community_name, f.check_frequency,
               f.etag, f.last_modified, f.flair_id
        FROM rss_feed f
        JOIN community c ON c.id = f.community_id
        WHERE f.next_check < NOW()
          AND f.error_count < $1
          AND c.banned = FALSE
          AND ($3::bigint IS NULL OR f.id = $3)
        ORDER BY f.next_check ASC
        LIMIT $2
        "#,
    )
    .bind(MAX_CONSECUTIVE_ERRORS)
    .bind(limit)
    .bind(only_feed)
    .fetch_all(pool)
    .await?;

    summary.feeds_due = feeds.len();
    if feeds.is_empty() {
        return Ok(summary);
    }

    let feed_bot_id = ensure_feed_bot(pool).await?;
    let client = http_client();

    for feed in feeds {
        match process_feed(pool, &client, &feed, feed_bot_id).await {
            Ok(outcome) => {
                summary.feeds_ok += 1;
                if outcome.first_fetch {
                    summary.feeds_first_fetch += 1;
                }
                summary.items_recorded += outcome.items_recorded;
                summary.posts_created += outcome.posts_created;
                summary.items_failed += outcome.items_failed;
                mark_ok(
                    pool,
                    feed.id,
                    feed.check_frequency,
                    outcome.etag,
                    outcome.last_modified,
                )
                .await?;
            }
            Err(e) => {
                summary.feeds_failed += 1;
                // Upstream logs this too (`Error processing feed {id}: {e}`); a
                // feed that stops working is otherwise invisible, since the
                // summary only reaches whoever triggered the sweep.
                tracing::warn!(
                    "rss: feed {} ({}) failed: {}",
                    feed.id,
                    feed.community_name,
                    e
                );
                summary
                    .errors
                    .push(format!("feed {} ({}): {}", feed.id, feed.community_name, e));
                mark_failed(pool, feed.id, feed.check_frequency).await?;
            }
        }
    }

    Ok(summary)
}

struct FeedOutcome {
    first_fetch: bool,
    items_recorded: usize,
    posts_created: usize,
    items_failed: usize,
    etag: Option<String>,
    last_modified: Option<String>,
}

/// Fetch and ingest one feed. `Err` means the *feed-level* check failed (bad
/// status, transport error, unparseable body) and the error counter goes up; a
/// single bad item inside a good feed is counted in `items_failed` instead, and
/// is the item-level behaviour upstream has too.
async fn process_feed(
    pool: &PgPool,
    client: &reqwest::Client,
    feed: &DueFeed,
    feed_bot_id: i64,
) -> Result<FeedOutcome, String> {
    let mut request = client.get(&feed.url);
    // Upstream handles a 304 but never sends the headers that earn one, so that
    // branch was dead until a server volunteered an ETag to compare client-side.
    // Sending them is what the branch was for.
    if let Some(etag) = &feed.etag {
        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    if let Some(lm) = &feed.last_modified {
        request = request.header(reqwest::header::IF_MODIFIED_SINCE, lm);
    }

    let response = request
        .send()
        .await
        .map_err(|e| format!("fetch failed: {}", e))?;

    let status = response.status();
    if status.as_u16() == 304 {
        // Not modified: nothing to do, and a success as far as the counter goes.
        return Ok(FeedOutcome {
            first_fetch: false,
            items_recorded: 0,
            posts_created: 0,
            items_failed: 0,
            etag: feed.etag.clone(),
            last_modified: feed.last_modified.clone(),
        });
    }
    if status.as_u16() >= 400 {
        return Err(format!("HTTP {}", status.as_u16()));
    }

    let new_etag = header_string(&response, reqwest::header::ETAG);
    let new_last_modified = header_string(&response, reqwest::header::LAST_MODIFIED);

    // Servers that ignore the conditional headers still usually return an ETag.
    // Upstream compares them client-side for exactly that reason, normalising
    // away the weak prefix and any compression suffix first, because a proxy
    // that gzips the response changes the tag it reports.
    if let (Some(new), Some(old)) = (&new_etag, &feed.etag) {
        if normalize_etag(new) == normalize_etag(old) {
            return Ok(FeedOutcome {
                first_fetch: false,
                items_recorded: 0,
                posts_created: 0,
                items_failed: 0,
                etag: Some(normalize_etag(new)),
                last_modified: new_last_modified.or_else(|| feed.last_modified.clone()),
            });
        }
    }

    let body = response
        .bytes()
        .await
        .map_err(|e| format!("reading body failed: {}", e))?;
    if body.is_empty() {
        return Ok(FeedOutcome {
            first_fetch: false,
            items_recorded: 0,
            posts_created: 0,
            items_failed: 0,
            etag: new_etag.map(|e| normalize_etag(&e)),
            last_modified: new_last_modified,
        });
    }

    let parsed =
        feed_rs::parser::parse(&body[..]).map_err(|e| format!("not a readable feed: {}", e))?;
    if parsed.entries.is_empty() {
        return Ok(FeedOutcome {
            first_fetch: false,
            items_recorded: 0,
            posts_created: 0,
            items_failed: 0,
            etag: new_etag.map(|e| normalize_etag(&e)),
            last_modified: new_last_modified,
        });
    }

    let already_seen: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM rss_feed_item WHERE feed_id = $1")
            .bind(feed.id)
            .fetch_one(pool)
            .await
            .map_err(|e| format!("counting items failed: {}", e))?;
    let first_fetch = already_seen == 0;

    let mut outcome = FeedOutcome {
        first_fetch,
        items_recorded: 0,
        posts_created: 0,
        items_failed: 0,
        etag: new_etag.map(|e| normalize_etag(&e)),
        last_modified: new_last_modified,
    };

    for entry in &parsed.entries {
        let guid = item_guid(entry);
        let seen: bool = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM rss_feed_item WHERE feed_id = $1 AND guid = $2)",
        )
        .bind(feed.id)
        .bind(&guid)
        .fetch_one(pool)
        .await
        .map_err(|e| format!("checking item failed: {}", e))?;
        if seen {
            continue;
        }

        if first_fetch {
            // Record and skip: see the note at the top of this file.
            record_item(pool, feed.id, &guid, None)
                .await
                .map_err(|e| e.to_string())?;
            outcome.items_recorded += 1;
            continue;
        }

        match create_post_from_entry(pool, feed, entry, feed_bot_id).await {
            Ok(post_id) => {
                record_item(pool, feed.id, &guid, Some(post_id))
                    .await
                    .map_err(|e| e.to_string())?;
                outcome.posts_created += 1;
            }
            Err(e) => {
                // Upstream records the GUID with a null post_id even when post
                // creation throws, so a single bad item is not retried forever.
                record_item(pool, feed.id, &guid, None)
                    .await
                    .map_err(|e2| e2.to_string())?;
                outcome.items_failed += 1;
                tracing::warn!(
                    "rss: item {} of feed {} ({}) failed: {}",
                    guid,
                    feed.id,
                    feed.community_name,
                    e
                );
            }
        }
    }

    Ok(outcome)
}

async fn create_post_from_entry(
    pool: &PgPool,
    feed: &DueFeed,
    entry: &feed_rs::model::Entry,
    feed_bot_id: i64,
) -> AppResult<i64> {
    let title = shorten_string(
        entry
            .title
            .as_ref()
            .map(|t| t.content.as_str())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or("Untitled"),
        TITLE_LIMIT,
    );

    let url = strip_tracking(&entry_link(entry).unwrap_or_default());

    let raw_body = entry
        .summary
        .as_ref()
        .map(|s| s.content.clone())
        .or_else(|| entry.content.as_ref().and_then(|c| c.body.clone()))
        .unwrap_or_default();
    let body = shorten_string(&html_to_text(&raw_body), BODY_LIMIT);

    let post_id = crate::post::insert_post(
        &mut *pool.acquire().await?,
        feed_bot_id,
        // community_id comes from the feed row; DueFeed does not carry it
        // because the join supplies the name only, so read it here.
        community_id_of(pool, feed.id).await?,
        &title,
        Some(body.as_str()),
        if url.is_empty() {
            None
        } else {
            Some(url.as_str())
        },
        "link",
        false,
        None,
        feed.flair_id,
    )
    .await?;

    // Feed posts federate like any other: pyfedi's make_post queues the Create
    // activity for the author (the feed bot) on the way out.
    crate::activitypub::enqueue_post_create(pool, feed_bot_id, post_id).await?;

    Ok(post_id)
}

async fn community_id_of(pool: &PgPool, feed_id: i64) -> AppResult<i64> {
    Ok(
        sqlx::query_scalar("SELECT community_id FROM rss_feed WHERE id = $1")
            .bind(feed_id)
            .fetch_one(pool)
            .await?,
    )
}

async fn record_item(
    pool: &PgPool,
    feed_id: i64,
    guid: &str,
    post_id: Option<i64>,
) -> AppResult<()> {
    sqlx::query(
        r#"
        INSERT INTO rss_feed_item (feed_id, guid, post_id, created_at)
        VALUES ($1, $2, $3, NOW())
        ON CONFLICT (feed_id, guid) DO NOTHING
        "#,
    )
    .bind(feed_id)
    .bind(guid)
    .bind(post_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// A healthy check: schedule the next one, clear the error count, keep the
/// validators so the next request can be conditional.
async fn mark_ok(
    pool: &PgPool,
    feed_id: i64,
    check_frequency: i32,
    etag: Option<String>,
    last_modified: Option<String>,
) -> AppResult<()> {
    sqlx::query(
        r#"
        UPDATE rss_feed
        SET next_check = NOW() + make_interval(mins => $2),
            error_count = 0,
            etag = COALESCE($3, etag),
            last_modified = COALESCE($4, last_modified)
        WHERE id = $1
        "#,
    )
    .bind(feed_id)
    .bind(check_frequency)
    .bind(etag)
    .bind(last_modified)
    .execute(pool)
    .await?;
    Ok(())
}

async fn mark_failed(pool: &PgPool, feed_id: i64, check_frequency: i32) -> AppResult<()> {
    sqlx::query(
        r#"
        UPDATE rss_feed
        SET next_check = NOW() + make_interval(mins => $2),
            error_count = error_count + 1,
            last_error = NOW()
        WHERE id = $1
        "#,
    )
    .bind(feed_id)
    .bind(check_frequency)
    .execute(pool)
    .await?;
    Ok(())
}

/// Find or create the account that authors feed posts. pyfedi also generates an
/// RSA keypair and AP identity for it; here `provision_local_actor` does that,
/// which is the same path registration uses.
pub async fn ensure_feed_bot(pool: &PgPool) -> AppResult<i64> {
    if let Some(id) = sqlx::query_scalar::<_, i64>(r#"SELECT id FROM "user" WHERE user_name = $1"#)
        .bind(FEED_BOT_USERNAME)
        .fetch_optional(pool)
        .await?
    {
        return Ok(id);
    }

    // A bot cannot log in and nobody knows this password, but the column is
    // not-null and a NULL hash would be a different bug than "unusable login".
    let password_hash = crate::auth::hash_password(&uuid::Uuid::new_v4().to_string())?;
    let email = format!("{}@localhost", FEED_BOT_USERNAME);
    // The feed bot is a local user: it lives on this instance and posts here.
    // Its instance_id says so, for the same reason every other local row
    // carries one.
    let local_instance = crate::post::stamp_local_instance(&mut *pool.acquire().await?).await?;
    let id = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO "user"
            (user_name, title, email, password_hash, bot, verified,
             instance_id, created, last_seen, indexable, searchable)
        VALUES ($1, 'RSS', $2, $3, TRUE, TRUE, $4, NOW(), NOW(), FALSE, FALSE)
        ON CONFLICT (user_name) DO UPDATE SET bot = TRUE
        RETURNING id
        "#,
    )
    .bind(FEED_BOT_USERNAME)
    .bind(email)
    .bind(password_hash)
    .bind(local_instance)
    .fetch_one(pool)
    .await?;

    crate::activitypub::provision_local_actor(pool, "user", id).await?;
    Ok(id)
}

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(FETCH_TIMEOUT_SECS))
        .user_agent(format!("FerrisFeed/{} (RSS)", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

fn header_string(
    response: &reqwest::Response,
    name: reqwest::header::HeaderName,
) -> Option<String> {
    response
        .headers()
        .get(&name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested below)
// ---------------------------------------------------------------------------

/// Strip the weak prefix and a compression suffix so an ETag survives a proxy
/// that gzips the response (upstream does this before comparing).
///
/// Upstream strips the suffix from the *raw* header value, which cannot work
/// for the shape it was written for: Apache's mod_deflate emits
/// `"abc123-gzip"`, and a value ending in a quote does not end in `-gzip`. The
/// intent is implemented here — the suffix comes off the tag inside the quotes,
/// and the quotes stay, because this string is echoed back as `If-None-Match`
/// and an unquoted tag is not a valid one.
pub fn normalize_etag(raw: &str) -> String {
    let trimmed = raw.trim();
    let unweak = trimmed.strip_prefix("W/").unwrap_or(trimmed);
    let (tag, quoted) = if unweak.len() >= 2 && unweak.starts_with('"') && unweak.ends_with('"') {
        (&unweak[1..unweak.len() - 1], true)
    } else {
        (unweak, false)
    };
    let mut normalized = tag;
    for suffix in ["-gzip", "-br", "-compress", "-deflate"] {
        if let Some(rest) = normalized.strip_suffix(suffix) {
            normalized = rest;
            break;
        }
    }
    if quoted {
        format!("\"{}\"", normalized)
    } else {
        normalized.to_string()
    }
}

/// pyfedi's `shorten_string`, including its off-by-two: it keeps
/// `max_length - 3` characters and appends `…`, so the result is at most
/// `max_length - 2` characters, not `max_length`.
pub fn shorten_string(input: &str, max_length: usize) -> String {
    if input.chars().count() <= max_length {
        return input.to_string();
    }
    let keep = max_length.saturating_sub(3);
    let mut out: String = input.chars().take(keep).collect();
    out.push('…');
    out
}

/// pyfedi's `strip_tracking` (`app/cli.py`): drop query parameters that only
/// exist to identify the click.
pub fn strip_tracking(url: &str) -> String {
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((a, b)) => (a, Some(b)),
        None => (url, None),
    };
    let (path, query) = match before_fragment.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (before_fragment, None),
    };
    let Some(query) = query else {
        return url.to_string();
    };

    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("");
            !(key.starts_with("utm_")
                || key.starts_with("at_")
                || key.starts_with("traffic_source"))
        })
        .collect();

    let mut out = path.to_string();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept.join("&"));
    }
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

/// HTML to text, for the item body.
///
/// Upstream uses BeautifulSoup's `get_text()`, which concatenates adjacent
/// text nodes with no separator — `<p>one</p><p>two</p>` becomes `onetwo` — and
/// keeps the contents of `<script>`/`<style>`. Both are visibly wrong in a post
/// body, so this puts a break at block boundaries and drops those two elements'
/// contents. Everything else matches: tags vanish, entities are decoded.
pub fn html_to_text(html: &str) -> String {
    use regex::Regex;
    use std::sync::OnceLock;

    static SCRIPT: OnceLock<Regex> = OnceLock::new();
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    static TAG: OnceLock<Regex> = OnceLock::new();
    static ENTITY: OnceLock<Regex> = OnceLock::new();

    let script = SCRIPT.get_or_init(|| {
        Regex::new(r"(?is)<script\b[^>]*>.*?</script\s*>|<style\b[^>]*>.*?</style\s*>").unwrap()
    });
    let block = BLOCK.get_or_init(|| {
        Regex::new(
            r"(?i)</?(p|div|br|li|ul|ol|tr|td|th|table|h[1-6]|blockquote|pre|section|article|figure|figcaption)\b[^>]*>",
        )
        .unwrap()
    });
    let tag = TAG.get_or_init(|| Regex::new(r"(?s)<[^>]*>").unwrap());
    let entity = ENTITY.get_or_init(|| Regex::new(r"&#?[a-zA-Z0-9]+;").unwrap());

    let without_scripts = script.replace_all(html, " ");
    let with_breaks = block.replace_all(&without_scripts, "\n");
    let without_tags = tag.replace_all(&with_breaks, "");
    let decoded = entity.replace_all(&without_tags, |caps: &regex::Captures| {
        decode_entity(&caps[0])
    });

    // Collapse the whitespace the tag structure left behind.
    let mut lines: Vec<String> = Vec::new();
    for line in decoded.lines() {
        let trimmed = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if trimmed.is_empty() {
            // Never emit more than one blank line in a row.
            if matches!(lines.last(), Some(last) if last.is_empty()) {
                continue;
            }
            if lines.is_empty() {
                continue;
            }
            lines.push(String::new());
        } else {
            lines.push(trimmed);
        }
    }
    while matches!(lines.last(), Some(last) if last.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn decode_entity(entity: &str) -> String {
    match entity {
        "&amp;" => "&".into(),
        "&lt;" => "<".into(),
        "&gt;" => ">".into(),
        "&quot;" => "\"".into(),
        "&#39;" | "&apos;" => "'".into(),
        "&nbsp;" => " ".into(),
        "&hellip;" => "…".into(),
        "&mdash;" => "—".into(),
        "&ndash;" => "–".into(),
        "&rsquo;" => "’".into(),
        "&lsquo;" => "‘".into(),
        "&ldquo;" => "“".into(),
        "&rdquo;" => "”".into(),
        other => {
            // Numeric references are the common case in feed descriptions, and
            // the hex form has to be tested before the decimal one: `&#xe9;`
            // also starts with `&#`.
            let body = other
                .strip_prefix("&#x")
                .or_else(|| other.strip_prefix("&#X"))
                .map(|rest| (rest, 16u32))
                .or_else(|| other.strip_prefix("&#").map(|rest| (rest, 10u32)));
            let code = body.and_then(|(digits, radix)| {
                let digits = digits.trim_end_matches(';');
                u32::from_str_radix(digits, radix).ok()
            });
            match code.and_then(char::from_u32) {
                Some(c) => c.to_string(),
                // An entity this function does not know stays as written rather
                // than disappearing — "AT&T" losing its "&" is worse than
                // "&trade;" surviving.
                None => other.to_string(),
            }
        }
    }
}

/// The item's stable identity: its id, else its link, else a digest of the
/// fields that identify it (upstream's fallback).
pub fn item_guid(entry: &feed_rs::model::Entry) -> String {
    if !entry.id.trim().is_empty() {
        return entry.id.clone();
    }
    if let Some(link) = entry_link(entry) {
        return link;
    }
    let title = entry
        .title
        .as_ref()
        .map(|t| t.content.as_str())
        .unwrap_or("");
    let published = entry.published.map(|d| d.to_rfc3339()).unwrap_or_default();
    let description = entry
        .summary
        .as_ref()
        .map(|s| s.content.as_str())
        .unwrap_or("");
    crate::lemmy_compat::sha256_hex(&format!("{}|{}|{}", title, published, description))
}

/// The entry's page link, preferring `rel="alternate"` as feed readers do.
pub fn entry_link(entry: &feed_rs::model::Entry) -> Option<String> {
    entry
        .links
        .iter()
        .find(|l| l.rel.as_deref() == Some("alternate"))
        .or_else(|| entry.links.first())
        .map(|l| l.href.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_etag_strips_the_weak_prefix_and_a_compression_suffix() {
        // Quotes are part of the value and must survive: this string is echoed
        // back as If-None-Match, where an unquoted tag is not a valid tag.
        assert_eq!(normalize_etag("\"abc\""), "\"abc\"");
        assert_eq!(normalize_etag("W/\"abc\""), "\"abc\"");
        assert_eq!(normalize_etag("\"abc-gzip\""), "\"abc\"");
        assert_eq!(normalize_etag("\"abc-br\""), "\"abc\"");
        // Only one suffix, and only from the end.
        assert_eq!(normalize_etag("\"a-gzip-b\""), "\"a-gzip-b\"");
    }

    #[test]
    fn shorten_string_keeps_pyfedis_off_by_two() {
        assert_eq!(shorten_string("short", 250), "short");
        let out = shorten_string(&"x".repeat(400), 250);
        assert_eq!(
            out.chars().count(),
            248,
            "upstream keeps max_length - 3 and appends one ellipsis character"
        );
        assert!(out.ends_with('…'));
        assert!(!out.contains('x') || out.starts_with('x'));
    }

    #[test]
    fn shorten_string_counts_characters_not_bytes() {
        // 300 four-byte characters: a byte-based truncation would panic or cut
        // a character in half.
        let input = "😀".repeat(300);
        let out = shorten_string(&input, 250);
        assert_eq!(out.chars().count(), 248);
    }

    #[test]
    fn strip_tracking_removes_only_tracking_parameters() {
        assert_eq!(
            strip_tracking("https://example.com/a?utm_source=x&id=7&utm_medium=y"),
            "https://example.com/a?id=7"
        );
        assert_eq!(
            strip_tracking("https://example.com/a?at_campaign=z&keep=1"),
            "https://example.com/a?keep=1"
        );
        assert_eq!(
            strip_tracking("https://example.com/a?traffic_source=rss&keep=1"),
            "https://example.com/a?keep=1"
        );
        // Everything tracking, nothing left: no dangling '?'.
        assert_eq!(
            strip_tracking("https://example.com/a?utm_source=x"),
            "https://example.com/a"
        );
        // No query at all: untouched, fragment included.
        assert_eq!(
            strip_tracking("https://example.com/a#frag"),
            "https://example.com/a#frag"
        );
        assert_eq!(
            strip_tracking("https://example.com/a?utm_source=x#frag"),
            "https://example.com/a#frag"
        );
    }

    #[test]
    fn html_to_text_does_not_run_paragraphs_together() {
        // Upstream's BeautifulSoup get_text() produces "onetwo" here.
        assert_eq!(html_to_text("<p>one</p><p>two</p>"), "one\n\ntwo");
        assert_eq!(html_to_text("<div>a<br>b</div>"), "a\nb");
    }

    #[test]
    fn html_to_text_drops_script_and_style_contents() {
        assert_eq!(
            html_to_text("<p>keep</p><script>var x = 1;</script>"),
            "keep"
        );
        assert_eq!(html_to_text("<style>p{color:red}</style>text"), "text");
    }

    #[test]
    fn html_to_text_decodes_the_entities_feeds_use() {
        assert_eq!(html_to_text("AT&amp;T"), "AT&T");
        assert_eq!(html_to_text("a &lt;b&gt; c"), "a <b> c");
        assert_eq!(html_to_text("caf&#233;"), "café");
        assert_eq!(html_to_text("caf&#xe9;"), "café");
        assert_eq!(html_to_text("&nbsp;x"), "x");
        // An entity this does not know must survive rather than vanish: "&trade;"
        // losing its ampersand is worse than it staying as written.
        assert_eq!(html_to_text("&trade;"), "&trade;");
    }

    #[test]
    fn html_to_text_collapses_whitespace_without_losing_paragraphs() {
        assert_eq!(html_to_text("<p>a   b</p>\n\n\n  <p>c</p>"), "a b\n\nc");
        assert_eq!(html_to_text("  \n  "), "");
        assert_eq!(html_to_text(""), "");
    }
}
