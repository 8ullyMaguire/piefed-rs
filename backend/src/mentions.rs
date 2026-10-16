//! Mentions: `@name@server` in a reply body.
//!
//! One feature with three ends, all of them missing from this port:
//!
//! * the ActivityStreams Note carries one `Mention` per recipient in `tag`, and
//!   each recipient's `public_url` in `cc`;
//! * a copy of the Create is POSTed to every mentioned actor's inbox, because
//!   being named is what delivers a reply to someone who does not follow you;
//! * a local recipient gets a `NOTIF_MENTION` notification — which is what
//!   `GET /user/mentions` reads, and why that route could only ever answer with
//!   an empty list before this module existed (nothing wrote `notif_type = 6`).
//!
//! Ported from pyfedi `app/shared/tasks/notes.py::send_reply` (`:89-160`), the
//! reply half of what `pages.py::send_post` does for posts.
//!
//! Two things this port deliberately does *not* do, so that a missing mention is
//! visible rather than wrong:
//!
//! * **it does not fetch unknown remote actors.** pyfedi's `search_for_user`
//!   defaults to `allow_fetch=True` and resolves an unknown handle by fetching
//!   the actor over ActivityPub. Here a handle that is not already a known user
//!   resolves to nothing. An outbound fetch inside a reply write path is its own
//!   feature — network in a user-facing write, plus an unbounded actor table.
//! * **it does not consult a blocked-instance list** for the handle's server
//!   (pyfedi raises for `BannedInstances`, `search_for_user`). Defederation in
//!   this port lives elsewhere and is not wired here.

use std::collections::{HashMap, HashSet};

use serde_json::json;
use sqlx::PgPool;

use crate::activitypub::{base_url, domain};
use crate::error::AppResult;

/// Someone a reply mentions.
///
/// Four consumers need four different things from it: the Note needs `href` and
/// `name`, the delivery step needs `inbox_url`, the notification step needs
/// `user_id` and `is_local`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionRecipient {
    pub user_id: i64,
    /// pyfedi `User.public_url()`: `ap_public_url` when set, else `{base}/u/{user_name}`.
    pub href: String,
    /// pyfedi `User.mention_tag()`: `@{user_name}@{ap_domain or SERVER_NAME}`.
    pub name: String,
    /// pyfedi `User.is_local()`: `ap_id is None or ap_profile_id.startswith(SERVER_URL)`.
    pub is_local: bool,
    /// `ap_inbox_url` when the actor has one, else the instance's shared inbox,
    /// else its inbox. `None` means this instance has never seen an inbox for
    /// the actor, which is the one case where a mention cannot be delivered.
    pub inbox_url: Option<String>,
}

/// The handles named in `body`, lowercased and deduped, in first-appearance order.
///
/// pyfedi's pattern (`app/shared/tasks/notes.py:90`):
///
/// ```text
/// @([a-zA-Z0-9_.-]*)@([a-zA-Z0-9_.-]*)\b
/// ```
///
/// A handle is skipped when either half is empty (the pattern *can* match
/// `@@example.com`), and `@foo@` — an empty server — is not matched at all,
/// because `\b` cannot hold between `@` and the following space.
///
/// pyfedi hands those to `search_for_user`, which splits the address on `@` and
/// unpacks exactly two values — so it throws — and `send_reply`'s bare
/// `except: pass` (`:102`) swallows it. Skipping says the same thing without the
/// exception.
pub fn parse_handles(body: &str) -> Vec<(String, String)> {
    let pattern = regex::Regex::new(r"@([a-zA-Z0-9_.-]*)@([a-zA-Z0-9_.-]*)\b")
        .expect("the mention pattern is a constant");
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut out = Vec::new();
    for capture in pattern.captures_iter(body) {
        let name = capture[1].to_lowercase();
        let server = capture[2].to_lowercase();
        if name.is_empty() || server.is_empty() {
            continue;
        }
        if seen.insert((name.clone(), server.clone())) {
            out.push((name, server));
        }
    }
    out
}

/// The recipient list for a reply: the parent's author, then every resolvable
/// handle in the body, deduped by user.
///
/// pyfedi builds it as `recipients = [parent.author]` followed by the matches
/// (`:89-111`) and dedupes against what is already in the list — by `ap_id` when
/// the candidate has one, by `user_name` otherwise. Deduping on the port's own
/// `user.id` is that same rule once the identity is resolved, and it also catches
/// a body that names the same person by two spellings.
pub async fn resolve(
    pool: &PgPool,
    body: &str,
    author_id: i64,
    parent_author_id: Option<i64>,
) -> AppResult<Vec<MentionRecipient>> {
    let mut lists = resolve_many(
        pool,
        &[MentionQuery {
            body,
            author_id,
            parent_author_id,
        }],
    )
    .await?;
    Ok(lists.pop().unwrap_or_default())
}

/// One reply's worth of resolution work.
pub struct MentionQuery<'a> {
    pub body: &'a str,
    pub author_id: i64,
    pub parent_author_id: Option<i64>,
}

/// `resolve` for a whole page of replies, in a bounded number of queries.
///
/// A thread's collection renders every reply through the same Note builder the single-document
/// route uses (`activitypub::reply_note_for`) — that shared renderer is what makes the two paths
/// agree, and it is the reason this function exists. Resolving one reply at a time costs two
/// queries plus one per handle, and a thread can hold two thousand of them: an N+1 on an
/// unauthenticated GET. So the lookups are hoisted — each distinct id, local name and remote
/// address is fetched once for the whole page — while **the algorithm is not restated**: this is
/// the same loop `resolve` runs, over a slice instead of one reply.
pub async fn resolve_many(
    pool: &PgPool,
    queries: &[MentionQuery<'_>],
) -> AppResult<Vec<Vec<MentionRecipient>>> {
    let mut out: Vec<Vec<MentionRecipient>> = vec![Vec::new(); queries.len()];
    if queries.is_empty() {
        return Ok(out);
    }

    let base = base_url();
    let server = domain();

    let mut parent_ids: Vec<i64> = Vec::new();
    let mut author_ids: Vec<i64> = Vec::new();
    let mut local_names: Vec<String> = Vec::new();
    let mut remote_ap_ids: Vec<String> = Vec::new();
    let mut seen_parents: HashSet<i64> = HashSet::new();
    let mut seen_authors: HashSet<i64> = HashSet::new();
    let mut seen_locals: HashSet<String> = HashSet::new();
    let mut seen_remotes: HashSet<String> = HashSet::new();
    for query in queries {
        if let Some(parent_id) = query.parent_author_id {
            if seen_parents.insert(parent_id) {
                parent_ids.push(parent_id);
            }
        }
        if seen_authors.insert(query.author_id) {
            author_ids.push(query.author_id);
        }
        for (name, host) in parse_handles(query.body) {
            if host == server {
                if seen_locals.insert(name.clone()) {
                    local_names.push(name);
                }
            } else {
                let ap_id = format!("{name}@{host}");
                if seen_remotes.insert(ap_id.clone()) {
                    remote_ap_ids.push(ap_id);
                }
            }
        }
    }

    let parents = fetch_by_user_ids(pool, &parent_ids, &base, &server).await?;
    let authors = author_user_names(pool, &author_ids).await?;
    let locals = fetch_by_local_names(pool, &local_names, &base, &server).await?;
    let remotes = fetch_by_ap_ids(pool, &remote_ap_ids, &base, &server).await?;

    for (index, query) in queries.iter().enumerate() {
        let mut seen: HashSet<i64> = HashSet::new();
        if let Some(parent_id) = query.parent_author_id {
            if let Some(recipient) = parents.get(&parent_id) {
                seen.insert(recipient.user_id);
                out[index].push(recipient.clone());
            }
        }
        let author_user_name = authors.get(&query.author_id).cloned().unwrap_or_default();
        for (name, host) in parse_handles(query.body) {
            let found = if host == server {
                // pyfedi excludes the author here and only here (`:96`) — a local
                // author cannot name themselves remotely, so this is the whole rule.
                if name == author_user_name {
                    continue;
                }
                locals.get(&name)
            } else {
                remotes.get(&format!("{name}@{host}"))
            };
            if let Some(recipient) = found {
                if seen.insert(recipient.user_id) {
                    out[index].push(recipient.clone());
                }
            }
        }
    }

    Ok(out)
}

/// The lookups `resolve_many` batches, one query per kind of key.
async fn fetch_by_user_ids(
    pool: &PgPool,
    ids: &[i64],
    base: &str,
    server: &str,
) -> AppResult<HashMap<i64, MentionRecipient>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!("SELECT {} WHERE u.id = ANY($1)", RECIPIENT_COLUMNS);
    let rows: Vec<RecipientRow> = sqlx::query_as(&sql)
        .bind(ids)
        .bind(base)
        .bind(server)
        .bind(base)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.0, into_recipient(row)))
        .collect())
}

async fn author_user_names(pool: &PgPool, ids: &[i64]) -> AppResult<HashMap<i64, String>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, LOWER(user_name) FROM \"user\" WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

async fn fetch_by_local_names(
    pool: &PgPool,
    names: &[String],
    base: &str,
    server: &str,
) -> AppResult<HashMap<String, MentionRecipient>> {
    if names.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        "SELECT key, id, href, name, is_local, inbox_url FROM \
         (SELECT LOWER(u.user_name) AS key, {} WHERE u.ap_id IS NULL \
          AND LOWER(u.user_name) = ANY($1)) AS keyed",
        RECIPIENT_COLUMNS
    );
    let rows: Vec<(String, i64, String, String, bool, Option<String>)> = sqlx::query_as(&sql)
        .bind(names)
        .bind(base)
        .bind(server)
        .bind(base)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(key, id, href, name, is_local, inbox_url)| {
            (
                key,
                MentionRecipient {
                    user_id: id,
                    href,
                    name,
                    is_local,
                    inbox_url: inbox_url.filter(|inbox| !inbox.is_empty()),
                },
            )
        })
        .collect())
}

async fn fetch_by_ap_ids(
    pool: &PgPool,
    ap_ids: &[String],
    base: &str,
    server: &str,
) -> AppResult<HashMap<String, MentionRecipient>> {
    if ap_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        "SELECT key, id, href, name, is_local, inbox_url FROM \
         (SELECT u.ap_id AS key, {} WHERE u.ap_id = ANY($1)) AS keyed",
        RECIPIENT_COLUMNS
    );
    let rows: Vec<(String, i64, String, String, bool, Option<String>)> = sqlx::query_as(&sql)
        .bind(ap_ids)
        .bind(base)
        .bind(server)
        .bind(base)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|(key, id, href, name, is_local, inbox_url)| {
            (
                key,
                MentionRecipient {
                    user_id: id,
                    href,
                    name,
                    is_local,
                    inbox_url: inbox_url.filter(|inbox| !inbox.is_empty()),
                },
            )
        })
        .collect())
}

/// The author of what a reply replies to: the parent reply's author when there
/// is one, the post's author otherwise.
///
/// This is pyfedi's `parent = PostReply(parent_id) if parent_id else reply.post;
/// parent.author` (`app/shared/tasks/notes.py:83-86`), and the same
/// `COALESCE(parent.user_id, p.user_id)` the outbox loader selects.
pub async fn parent_author_id(
    pool: &PgPool,
    post_id: i64,
    parent_id: Option<i64>,
) -> AppResult<Option<i64>> {
    let id: Option<i64> = sqlx::query_scalar(
        r#"
        SELECT COALESCE(parent.user_id, p.user_id)
        FROM post p
        LEFT JOIN post_reply parent ON parent.id = $2
        WHERE p.id = $1
        "#,
    )
    .bind(post_id)
    .bind(parent_id)
    .fetch_optional(pool)
    .await?;
    Ok(id)
}

/// Write a `NOTIF_MENTION` (6) row for every *local* recipient other than the
/// parent's author, and bump each one's `unread_notifications`.
///
/// pyfedi does exactly this, and does it *before* the community and ban guards
/// that decide whether the activity federates at all (`:118` precedes `:147`): a
/// notification is not a delivery receipt. Returns how many were written.
///
/// The parent's author is excluded because they get a reply notification instead
/// — being answered is not being mentioned, and the same event twice in one
/// person's list is what the exclusion prevents.
pub async fn notify_locals(
    pool: &PgPool,
    recipients: &[MentionRecipient],
    reply_id: i64,
    post_id: i64,
    author_id: i64,
    comment_body: &str,
    parent_author_id: Option<i64>,
) -> AppResult<usize> {
    // pyfedi: `author_user_name = author.ap_id if author.ap_id else author.user_name`.
    let author_user_name: Option<String> =
        sqlx::query_scalar("SELECT COALESCE(ap_id, user_name) FROM \"user\" WHERE id = $1")
            .bind(author_id)
            .fetch_optional(pool)
            .await?;
    let author_user_name = author_user_name.unwrap_or_default();
    let url = format!("{}/comment/{}", base_url(), reply_id);
    let targets = json!({
        "gen": "0",
        "post_id": post_id,
        "author_user_name": author_user_name,
        "comment_id": reply_id,
        "comment_body": comment_body,
    });

    let mut notified = 0;
    for recipient in recipients {
        if !recipient.is_local || Some(recipient.user_id) == parent_author_id {
            continue;
        }
        sqlx::query(
            r#"
            INSERT INTO notification (
                user_id, author_id, title, url, notif_type, subtype, targets, read
            )
            VALUES ($1, $2, $3, $4, 6, 'comment_mention', $5, FALSE)
            "#,
        )
        .bind(recipient.user_id)
        .bind(author_id)
        .bind(format!("You have been mentioned in comment {}", reply_id))
        .bind(&url)
        .bind(&targets)
        .execute(pool)
        .await?;

        sqlx::query(
            "UPDATE \"user\" SET unread_notifications = unread_notifications + 1 WHERE id = $1",
        )
        .bind(recipient.user_id)
        .execute(pool)
        .await?;

        notified += 1;
    }

    Ok(notified)
}

/// The select list and `FROM` every recipient lookup shares — with no `WHERE`, so
/// a caller adds its own predicate, or wraps the whole thing to put a key column
/// beside the row. `$2` is this instance's base URL, `$3` its domain: both are only
/// fallbacks for the two fields pyfedi's `public_url()` / `mention_tag()` compute
/// when the actor has no ActivityPub address of its own.
const RECIPIENT_COLUMNS: &str = r#"
       u.id,
       COALESCE(NULLIF(u.ap_public_url, ''), $2 || '/u/' || u.user_name) AS href,
       '@' || u.user_name || '@' || COALESCE(NULLIF(u.ap_domain, ''), $3) AS name,
       (u.ap_id IS NULL
        OR (u.ap_profile_id IS NOT NULL AND u.ap_profile_id LIKE $4 || '%')) AS is_local,
       COALESCE(NULLIF(u.ap_inbox_url, ''), NULLIF(i.shared_inbox, ''), i.inbox) AS inbox_url
FROM "user" u
LEFT JOIN instance i ON i.id = u.instance_id
"#;

type RecipientRow = (i64, String, String, bool, Option<String>);

/// A local user, by name. pyfedi lowercases the handle and matches `user_name`
/// exactly, which works because pyfedi stores user names lowercase; this port
/// does not lowercase at registration, so the comparison is lowered on both
/// sides — same matching, without the silent miss on a mixed-case name.
async fn fetch_by_local_name(
    pool: &PgPool,
    name: &str,
    base: &str,
    server: &str,
) -> AppResult<Option<MentionRecipient>> {
    let sql = format!(
        "SELECT {} WHERE u.ap_id IS NULL AND LOWER(u.user_name) = $1 LIMIT 1",
        RECIPIENT_COLUMNS
    );
    let row: Option<RecipientRow> = sqlx::query_as(&sql)
        .bind(name)
        .bind(base)
        .bind(server)
        .bind(base)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(into_recipient))
}

/// A remote user, by the `name@server` that pyfedi stores as `User.ap_id`.
async fn fetch_by_ap_id(
    pool: &PgPool,
    ap_id: &str,
    base: &str,
    server: &str,
) -> AppResult<Option<MentionRecipient>> {
    let sql = format!("SELECT {} WHERE u.ap_id = $1 LIMIT 1", RECIPIENT_COLUMNS);
    let row: Option<RecipientRow> = sqlx::query_as(&sql)
        .bind(ap_id)
        .bind(base)
        .bind(server)
        .bind(base)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(into_recipient))
}

/// A user by id — how the parent's author enters the list.
async fn fetch_by_user_id(
    pool: &PgPool,
    user_id: i64,
    base: &str,
    server: &str,
) -> AppResult<Option<MentionRecipient>> {
    let sql = format!("SELECT {} WHERE u.id = $1", RECIPIENT_COLUMNS);
    let row: Option<RecipientRow> = sqlx::query_as(&sql)
        .bind(user_id)
        .bind(base)
        .bind(server)
        .bind(base)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(into_recipient))
}

fn into_recipient(row: RecipientRow) -> MentionRecipient {
    MentionRecipient {
        user_id: row.0,
        href: row.1,
        name: row.2,
        is_local: row.3,
        inbox_url: row.4.filter(|inbox| !inbox.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_handles_reads_a_local_and_a_remote_handle() {
        let handles = parse_handles("hi @alice@example.com and @bob@our.domain, ok?");
        assert_eq!(
            handles,
            vec![
                ("alice".to_string(), "example.com".to_string()),
                ("bob".to_string(), "our.domain".to_string()),
            ]
        );
    }

    #[test]
    fn parse_handles_folds_case_and_drops_repeats() {
        let handles = parse_handles("@Alice@Example.COM @alice@example.com");
        assert_eq!(
            handles,
            vec![("alice".to_string(), "example.com".to_string())]
        );
    }

    #[test]
    fn parse_handles_stops_before_trailing_punctuation() {
        // The `\b` in pyfedi's pattern is why `example.com.` is not the server.
        let handles = parse_handles("see @alice@example.com. done");
        assert_eq!(
            handles,
            vec![("alice".to_string(), "example.com".to_string())]
        );
    }

    #[test]
    fn parse_handles_skips_a_handle_with_an_empty_half() {
        // `@@example.com` matches the pattern with an empty user name; `@foo@`
        // and `plain@text` never match it. pyfedi throws on the first inside a
        // bare `except: pass`.
        assert!(parse_handles("@@example.com").is_empty());
        assert!(parse_handles("@foo@ @nobody@ plain@text").is_empty());
    }

    #[test]
    fn parse_handles_finds_nothing_in_prose() {
        assert!(parse_handles("no handles here at all").is_empty());
        assert!(parse_handles("").is_empty());
    }

    #[test]
    fn parse_handles_keeps_first_appearance_order() {
        let handles = parse_handles("@c@x.com @a@x.com @b@y.com @a@x.com");
        assert_eq!(
            handles,
            vec![
                ("c".to_string(), "x.com".to_string()),
                ("a".to_string(), "x.com".to_string()),
                ("b".to_string(), "y.com".to_string()),
            ]
        );
    }

    #[test]
    fn parse_handles_matches_pyfedis_own_pattern() {
        // Handles with the characters pyfedi allows in a user name or a domain.
        let handles = parse_handles("@a.b-c_d@sub.domain-name.co.uk");
        assert_eq!(
            handles,
            vec![("a.b-c_d".to_string(), "sub.domain-name.co.uk".to_string())]
        );
    }
}
