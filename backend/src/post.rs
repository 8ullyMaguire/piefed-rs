use axum::{
    extract::{Path, Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ListPostsQuery {
    pub sort: Option<String>, // hot | new | top* | old | active | scaled
    pub community_id: Option<i64>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `all` (default) | `local` | `popular` | `subscribed` — the web nav's
    /// `filter_by` vocabulary (`_view_filter_nav.html`), applied to the listing.
    pub view_filter: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PostListResponse {
    pub posts: Vec<PostResponse>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PostResponse {
    pub id: i64,
    pub title: String,
    pub body: Option<String>,
    pub body_html: Option<String>,
    pub url: Option<String>,
    pub slug: Option<String>,
    pub community_id: Option<i64>,
    pub community_name: Option<String>,
    pub user_id: Option<i64>,
    pub author_username: Option<String>,
    pub created_at: DateTime<Utc>,
    pub posted_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
    pub score: i32,
    pub up_votes: i32,
    pub down_votes: i32,
    pub reply_count: i32,
    pub comments_enabled: bool,
    pub nsfw: bool,
    pub nsfl: bool,
    pub sticky: bool,
    pub instance_sticky: bool,
    pub deleted: bool,
    pub ai_generated: bool,
    /// The author was flagged a bot (or `bot_override`) when this post was
    /// created. Read by the viewer's `ignore_bots` filter and, for the Blur /
    /// Transparent settings, by the client.
    pub from_bot: bool,
    /// The author was flagged a reposter (or `reposter_override`) when this
    /// post was created. Read by the viewer's `ignore_reposters` filter and,
    /// for the Blur / Transparent settings, by the client.
    pub from_reposter: bool,
    /// Community flair, from `rss_feed.flair_id` for ingested feed posts
    /// (pyfedi's `Post.flair_id`).
    pub flair_id: Option<i64>,
    pub r#type: String,
    /// The post's hashtags, by name. `#[sqlx(default)]` because a post's tags live
    /// behind `post_tag`, so a query returns them only if it asks: the two that
    /// build this type select the array, and any future caller that does not gets
    /// an empty list rather than a decode error.
    #[sqlx(default)]
    pub tags: Vec<String>,
}

/// The projection that builds a post for a listing — one place, because a second
/// copy is a second set of answers to the same question.
///
/// `tags` is asked for here rather than left to `#[sqlx(default)]`: a query that
/// does not select the array decodes to an empty list, so a listing that forgot
/// it would render posts as untagged rather than fail.
pub(crate) const POST_PROJECTION: &str = r#"
        SELECT
            p.id,
            p.title,
            p.body,
            p.body_html,
            p.url,
            p.slug,
            p.community_id,
            c.name AS community_name,
            p.user_id,
            u.user_name AS author_username,
            p.created_at,
            p.posted_at,
            p.edited_at,
            p.score,
            p.up_votes,
            p.down_votes,
            -- Counted, not read. `post.reply_count` is a stored column that no
            -- write path maintains: the deployed UI showed "0 comments" above a
            -- thread with two, because the number came from a column the comment
            -- endpoint never touched. The replies themselves are the truth.
            (SELECT COUNT(*) FROM post_reply pr
              WHERE pr.post_id = p.id AND pr.deleted = FALSE)::int AS reply_count,
            p.comments_enabled,
            p.nsfw,
            p.nsfl,
            p.sticky,
            p.instance_sticky,
            p.deleted,
            p.ai_generated,
            p.from_bot,
            p.from_reposter,
            p.flair_id,
            p.type,
            COALESCE((SELECT array_agg(t.name ORDER BY t.name)
                      FROM post_tag pt JOIN tag t ON t.id = pt.tag_id
                      WHERE pt.post_id = p.id), ARRAY[]::text[]) AS tags
        FROM post p
        LEFT JOIN community c ON c.id = p.community_id
        LEFT JOIN "user" u ON u.id = p.user_id
"#;

/// The view filter — `app/main/routes.py:117-141`.
///
/// Upstream turns each value into a `community_sql` fragment appended to the
/// post query: `local` keeps posts in communities on this instance that are not
/// private, `popular` keeps communities flagged `show_popular` (and not private,
/// not low quality), `subscribed` keeps communities the viewer joined without a
/// ban, and `all` — also the default — adds nothing.
///
/// Upstream hard-codes `c.instance_id = 1` for `local` because a pyfedi install
/// is the instance with id 1. That is not true here: this instance is id 3, and
/// a port that assumed 1 would return an empty feed on every deployment whose
/// instance table started differently. The id is read from the instance whose
/// domain is this server's own (`post::local_instance_id`).
///
/// The viewer id is formatted into the fragment rather than bound, matching
/// `viewer_visibility::post_predicates` and for the same reason: the value is an
/// i64 straight from the session, so no text reaches the SQL.
fn view_filter_sql(
    view_filter: &str,
    viewer_id: Option<i64>,
    local_instance_id: Option<i64>,
) -> String {
    match view_filter {
        "local" => match local_instance_id {
            // No row for this server's own domain: nothing here is local.
            None => "AND FALSE".to_string(),
            Some(id) => format!("AND c.instance_id = {id} AND c.private = FALSE"),
        },
        "popular" => {
            "AND c.show_popular = TRUE AND c.private = FALSE AND c.low_quality = FALSE".to_string()
        }
        // An anonymous reader subscribes to nothing, so the answer is empty
        // rather than everything: "all" is the filter that means everything.
        // Upstream reads `community_member.is_banned`. This port's ban is a row
        // in `community_ban` with an expiry, so "joined and not banned" is a
        // membership without a live ban. Same meaning, this schema's shape.
        "subscribed" => match viewer_id {
            None => "AND FALSE".to_string(),
            Some(uid) => format!(
                "AND EXISTS (SELECT 1 FROM community_member cm \
                 WHERE cm.community_id = p.community_id AND cm.user_id = {uid}) \
                 AND NOT EXISTS (SELECT 1 FROM community_ban cb \
                 WHERE cb.community_id = p.community_id AND cb.user_id = {uid} \
                 AND (cb.banned_until IS NULL OR cb.banned_until > now()))"
            ),
        },
        _ => String::new(),
    }
}

/// A listing order: the `ORDER BY` body plus the `WHERE` fragment that narrows
/// the set — "top of the last hour" is not just a different order, it is a
/// different set, and "active" means "has replies".
pub(crate) struct Ordering {
    pub order: &'static str,
    /// A fragment that starts with `AND`, or `""`. It goes into the page query
    /// *and* the count query, so `total` never advertises rows the page's sort
    /// deliberately withholds.
    pub filter: &'static str,
}

/// Every listing order, in one place for the same reason: a tag page that sorted
/// by a different definition of "hot" than the feed would be a second answer,
/// silently.
///
/// The vocabulary and each arm's rule are `app/utils.py:3678-3707`
/// (`post_ids_query`): `hot`/`''` by `p.ranking`, `scaled` by
/// `p.ranking_scaled` restricted to rows where it is set and the author is not a
/// bot, `top*` by `p.score` restricted to a posted_at window (1h/6h/12h/24h/7d/
/// 28d/365d, `top_all` unrestricted), `new`/`old` by `posted_at`, and `active`
/// by `p.last_active` restricted to posts that have replies.
pub(crate) fn order_clause_for(sort: &str) -> Ordering {
    let plain = |order: &'static str| Ordering {
        order,
        filter: "",
    };
    let windowed = |window: &'static str| Ordering {
        order: "p.score DESC, p.posted_at DESC",
        filter: window,
    };
    match sort {
        "new" => plain("p.posted_at DESC"),
        "old" => plain("p.posted_at ASC"),
        // `utils.py:3681`
        "scaled" => Ordering {
            order: "p.ranking_scaled DESC, p.ranking DESC, p.posted_at DESC",
            filter: "AND p.ranking_scaled IS NOT NULL AND p.from_bot = FALSE",
        },
        // `utils.py:3700-3702`
        "active" => Ordering {
            order: "p.last_active DESC",
            filter: "AND p.reply_count > 0",
        },
        // `utils.py:3687-3698`
        "top_1h" => windowed("AND p.posted_at > now() - interval '1 hour'"),
        "top_6h" => windowed("AND p.posted_at > now() - interval '6 hours'"),
        "top_12h" => windowed("AND p.posted_at > now() - interval '12 hours'"),
        "top" => windowed("AND p.posted_at > now() - interval '24 hours'"),
        "top_1w" => windowed("AND p.posted_at > now() - interval '7 days'"),
        "top_1m" => windowed("AND p.posted_at > now() - interval '28 days'"),
        "top_1y" => windowed("AND p.posted_at > now() - interval '365 days'"),
        "top_all" => Ordering {
            order: "p.score DESC, p.posted_at DESC",
            filter: "",
        },
        // `utils.py:3679` — and the fallback, which used to be `posted_at DESC`
        // for anything unrecognised. An unknown sort now means "hot", the same
        // thing upstream's `sort == '' or sort == 'hot'` arm does.
        "hot" | "" | _ => Ordering {
            order: "p.ranking DESC, p.posted_at DESC",
            filter: "",
        },
    }
}

/// Upstream's hot ranking for a post (`app/models.py:2648`):
///
/// ```text
/// sign(score) * log10(max(|score|, 1)) + (epoch_seconds(post_date) - 1685766018) / 45000
/// ```
///
/// The constant is Reddit's epoch offset (the ranking math is Reddit's, as
/// upstream says in a comment above it) and `/45000` makes one day worth ~1.92,
/// so a day of age costs about two upvotes' worth of order.
///
/// Called with `score + reply_count` on the vote path, which is upstream's
/// `post_ranking(spicy_score() + reply_count, posted_at)` under the *default*
/// SPICY_* configuration — at the shipped defaults every multiplier is 1.0 and
/// `spicy_score()` is exactly `score` (upstream says so itself in
/// `tests/test_post_vote.py`). The spicy bands are still unimplemented here and
/// named as a gap in the spec tests; this is upstream's behaviour at its own
/// default settings, not an approximation of the amplified one.
pub fn post_ranking(hot_score: i32, posted_at: DateTime<Utc>) -> f64 {
    let order = (hot_score.abs().max(1) as f64).log10();
    let sign = if hot_score > 0 {
        1.0
    } else if hot_score < 0 {
        -1.0
    } else {
        0.0
    };
    let seconds = posted_at.timestamp() as f64 - 1_685_766_018.0;
    let ranked = sign * order + seconds / 45000.0;
    // upstream rounds to 7 places (`round(..., 7)`)
    (ranked * 10_000_000.0).round() / 10_000_000.0
}

/// Recompute and persist `post.ranking` from the row as it now stands.
///
/// The single definition, called by both writers: `insert_post` (upstream sets
/// `post.ranking = post.post_ranking(post.score, post.posted_at)` as it inserts —
/// `app/models.py:2153`) and the vote recalc. Writing it from the row rather than
/// from parameters is what keeps the two callers from disagreeing.
pub async fn refresh_post_ranking(conn: &mut PgConnection, post_id: i64) -> AppResult<()> {
    let row: Option<(i32, i32, DateTime<Utc>, Option<i32>)> = sqlx::query_as(
        "SELECT p.score, p.reply_count, p.posted_at, c.subscriptions_count \
         FROM post p LEFT JOIN community c ON c.id = p.community_id WHERE p.id = $1",
    )
    .bind(post_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((score, reply_count, posted_at, subscriptions_count)) = row {
        let ranking = post_ranking(score + reply_count, posted_at);
        // `post.ranking_scaled = int(post.ranking + post.community.scale_by())`
        // — `app/shared/post.py:220`, `app/models.py:2163` and `:2789` all write
        // it on the same three occasions `ranking` is written.
        let largest = large_community_subscribers(&mut *conn).await?;
        let scaled = (ranking + f64::from(scale_by(i64::from(subscriptions_count.unwrap_or(0)), largest)))
            as i32;
        sqlx::query("UPDATE post SET ranking = $2, ranking_scaled = $3 WHERE id = $1")
            .bind(post_id)
            .bind(ranking)
            .bind(scaled)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// `Community.scale_by()` — `app/models.py:897-913`. A small community cannot
/// bury a good post, so it earns a bonus of up to four ranking units (one unit
/// is 45000/1.92 ≈ 6.5 hours of age, since `post_ranking` divides seconds by
/// 45000).
pub(crate) fn scale_by(subscriptions_count: i64, largest: Option<f64>) -> i32 {
    if subscriptions_count <= 1 {
        return 3;
    }
    match largest {
        None | Some(0.0) => 0,
        Some(largest) => {
            let influence = subscriptions_count as f64 / largest;
            if influence < 0.05 {
                4
            } else if influence < 0.25 {
                3
            } else if influence < 0.60 {
                2
            } else if influence < 1.0 {
                1
            } else {
                0
            }
        }
    }
}

/// `_large_community_subscribers()` — `app/models.py:4429-4442`: the mean
/// subscriber count of the communities in the top 15% by subscribers. Upstream
/// caches it for an hour; the value moves by a whole community at a time and
/// every caller tolerates a stale one, so this reads it live.
pub(crate) async fn large_community_subscribers(conn: &mut PgConnection) -> AppResult<Option<f64>> {
    let value: Option<f64> = sqlx::query_scalar(
        "SELECT AVG(subscriptions_count)::float8 FROM ( \
             SELECT subscriptions_count, \
                    PERCENT_RANK() OVER (ORDER BY subscriptions_count DESC) AS percentile \
             FROM community WHERE banned = FALSE AND subscriptions_count > 0 \
         ) ranked WHERE percentile <= 0.15",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(value)
}

#[derive(Debug, Deserialize)]
pub struct CreatePostRequest {
    pub title: String,
    pub body: Option<String>,
    pub url: Option<String>,
    pub community_id: i64,
    pub nsfw: Option<bool>,
    pub language_id: Option<i64>,
    #[serde(rename = "type")]
    pub post_type: Option<String>,
    /// Hashtags for this post, by name (`#` optional, case-insensitive). Empty or
    /// absent means the community's `default_hashtag` applies — the value a
    /// compose form is pre-filled with upstream.
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct EditPostRequest {
    pub title: Option<String>,
    pub body: Option<String>,
    pub nsfw: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct BookmarkResponse {
    pub bookmarked: bool,
}

#[derive(Debug, Deserialize)]
pub struct TranslateRequest {
    pub target_language: String,
}

#[derive(Debug, Serialize)]
pub struct TranslateResponse {
    pub original: String,
    pub translated: String,
}

#[derive(Debug, Serialize)]
pub struct MessageResponse {
    pub message: String,
}

// ---------------------------------------------------------------------------
// Helper: slugify a title
// ---------------------------------------------------------------------------

fn slugify(title: &str) -> String {
    let slug = title
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else if c == ' ' || c == '_' {
                '-'
            } else {
                '\0'
            }
        })
        .filter(|&c| c != '\0')
        .collect::<String>();
    // collapse multiple dashes and trim
    let mut result = String::with_capacity(slug.len());
    let mut prev_dash = false;
    for c in slug.chars() {
        if c == '-' {
            if !prev_dash {
                result.push(c);
            }
            prev_dash = true;
        } else {
            result.push(c);
            prev_dash = false;
        }
    }
    result.trim_matches('-').to_string()
}

// ---------------------------------------------------------------------------
// Helpers: permission checks

/// Lock or unlock a reply **and everything under it**.
///
/// Upstream's cast of the same action (`app/activitypub/routes.py:1363`):
///     update post_reply set replies_enabled = :replies_enabled where path @> ARRAY[:parent_id]
/// This port's own endpoint updated only the reply it was aimed at, so a locked branch stayed
/// open one level down: the children of a locked comment kept accepting replies. Both doors
/// call this now, so "locked" means one thing whether a moderator clicked it or a peer's
/// activity arrived.
///
/// `id = $1 OR path @> ARRAY[$1]` deliberately covers both readings of `path` — whether a
/// row's path includes its own id or only its ancestors'.
pub(crate) async fn lock_reply_subtree(
    pool: &PgPool,
    comment_id: i64,
    enabled: bool,
) -> AppResult<Vec<(i64, Option<i64>)>> {
    // `RETURNING id, user_id` rather than a count: the caller has to tell a peer about every reply
    // whose state it just changed, and a count cannot name them. The author comes along because
    // the announcement fans out to *that* reply's author's followers, not the locker's.
    let affected: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "UPDATE post_reply SET replies_enabled = $1 WHERE id = $2 OR path @> ARRAY[$2::integer] \
         RETURNING id, user_id",
    )
    .bind(enabled)
    .bind(comment_id)
    .fetch_all(pool)
    .await?;
    Ok(affected)
}

/// Set a post's reply state, record it in the moderators' log, and tell the peers that mirror it.
///
/// One definition for both local doors. The alpha PM surface wrote the column itself and logged
/// nothing, so the same click was a recorded moderation on one screen and an invisible one on the
/// other. The incoming `Lock` does **not** come through here: a peer's lock is already that peer's
/// decision, and announcing it again would hand it straight back to the instance it came from.
///
/// The announcement is an `Update` carrying the same Page the `Create` posted, so a peer replaces
/// the document it holds. Upstream has no outbound `Lock` at all — its `Lock` handling is inbound
/// Lemmy interop — and this port's Page already publishes `commentsEnabled`, so an `Update` is the
/// whole of it.
pub(crate) async fn set_post_reply_state(
    pool: &PgPool,
    post_id: i64,
    enabled: bool,
    actor_id: i64,
) -> AppResult<()> {
    let Some(post) = crate::activitypub::post_row_by_id(pool, post_id).await? else {
        return Err(AppError::NotFound(format!("Post {} not found", post_id)));
    };
    sqlx::query("UPDATE post SET comments_enabled = $1 WHERE id = $2 AND deleted = FALSE")
        .bind(enabled)
        .bind(post_id)
        .execute(pool)
        .await?;

    crate::modlog::add_modlog_entry(
        pool,
        if enabled { "unlock_post" } else { "lock_post" },
        Some(post_id),
        None,
        Some(post.community_id),
        Some(actor_id),
        post.user_id,
        None,
        false,
    )
    .await
    .map_err(AppError::Database)?;

    crate::activitypub::enqueue_post_update(pool, post_id).await
}

/// The local door for a *reply* lock: the whole branch's state, one log entry, and one `Update`
/// per affected Note.
///
/// The branch is upstream's rule (`routes.py:1363`, shared with the inbox), and the announcement
/// follows it rather than the click: a peer holding a reply *under* the locked one has to hear
/// that its own replies closed too, or "locked" means one thing here and another on every mirror.
/// The fan-out is therefore proportional to the branch — the honest cost of the effect being
/// branch-wide — and deliberately not capped, because a cap would be a silent lie about which
/// peers were told.
pub(crate) async fn set_reply_state(
    pool: &PgPool,
    comment_id: i64,
    enabled: bool,
    actor_id: i64,
    community_id: Option<i64>,
) -> AppResult<()> {
    let affected = lock_reply_subtree(pool, comment_id, enabled).await?;
    if affected.is_empty() {
        return Err(AppError::NotFound(format!(
            "Comment {} not found",
            comment_id
        )));
    }

    // The log names the reply the moderator acted on; its author is already in the branch the
    // effect just read, so the callers do not have to look it up and pass it.
    let reply_author_id = affected
        .iter()
        .find(|(id, _)| *id == comment_id)
        .and_then(|(_, author_id)| *author_id);

    crate::modlog::add_modlog_entry(
        pool,
        if enabled {
            "unlock_post_reply"
        } else {
            "lock_post_reply"
        },
        None,
        Some(comment_id),
        community_id,
        Some(actor_id),
        reply_author_id,
        None,
        false,
    )
    .await
    .map_err(AppError::Database)?;

    for (reply_id, author_id) in affected {
        if let Some(author_id) = author_id {
            crate::activitypub::enqueue_comment_update(pool, author_id, reply_id).await?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------

async fn require_community_mod(
    pool: &PgPool,
    user_id: i64,
    community_id: impl Into<Option<i64>>,
) -> AppResult<()> {
    // The crate's one moderator check. It reads the same `role >= 2` member row AND the
    // community's owner, a branch this copy lacked: an owner whose row is missing was
    // refused here while every other surface admitted them.
    //
    // A post with no community has no moderator, so the check refuses -- and
    // says so with the same error it uses for any other refusal.
    if crate::community::is_community_mod(pool, user_id, community_id).await? {
        Ok(())
    } else {
        Err(AppError::Forbidden("Forbidden".to_string()))
    }
}

async fn require_community_mod_or_author(
    pool: &PgPool,
    user_id: i64,
    post_user_id: Option<i64>,
    community_id: Option<i64>,
) -> AppResult<()> {
    // Author can always edit their own post
    if Some(user_id) == post_user_id {
        return Ok(());
    }
    // Otherwise must be mod
    require_community_mod(pool, user_id, community_id).await
}

async fn require_admin(pool: &PgPool, user_id: i64) -> AppResult<()> {
    // One definition, in the lib: is_admin_or_staff holds upstream's rule (`id == 1` OR the
    // `Admin` role). Nine copies of this question lived in this crate with two
    // different rules, and two of them compared `r.name = 'admin'` case-sensitively
    // while upstream's role is `'Admin'` -- so they could never have matched it.
    if is_admin_or_staff(pool, user_id).await? {
        return Ok(());
    }
    Err(AppError::Forbidden("Forbidden".to_string()))
}

async fn require_community_exists(pool: &PgPool, community_id: i64) -> AppResult<()> {
    let exists =
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM community WHERE id = $1)")
            .bind(community_id)
            .fetch_one(pool)
            .await?;

    if exists {
        Ok(())
    } else {
        Err(AppError::NotFound(format!(
            "Community {} not found",
            community_id
        )))
    }
}

async fn require_not_banned(pool: &PgPool, user_id: i64, community_id: i64) -> AppResult<()> {
    let ban = sqlx::query_scalar::<_, bool>(
        r#"
        SELECT EXISTS(
            SELECT 1 FROM community_ban
            WHERE user_id = $1 AND community_id = $2
            AND (banned_until IS NULL OR banned_until > NOW())
        )
        "#,
    )
    .bind(user_id)
    .bind(community_id)
    .fetch_one(pool)
    .await?;

    if ban {
        Err(AppError::Forbidden("Forbidden".to_string()))
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Bot / reposter visibility (pyfedi's Reposter feature)
// ---------------------------------------------------------------------------

/// The viewer's bot / reposter visibility, resolved from their settings.
///
/// Both settings are a 4-state scale, not a boolean — pyfedi's web form
/// (`hide_type_choices`) and its API both use:
///     0 = Show, 1 = Hide, 2 = Blur, 3 = Transparent
///
/// Only **Hide** is a server-side filter. Blur and Transparent are presentation
/// decisions taken by the client, which is why every post listing carries
/// `from_bot` / `from_reposter` in its response: a viewer on Blur still
/// receives the post, marked.
///
/// A viewer is optional everywhere this is used: a logged-out reader has no
/// settings and therefore sees everything, which is also what `Show` means.
pub struct ViewerVisibility {
    pub hide_bots: bool,
    pub hide_reposters: bool,
    /// The signed-in viewer, when there is one. Needed by any viewer-dependent
    /// filter that has to name the viewer inside SQL (see `hide_read_posts`).
    pub viewer_id: Option<i64>,
    /// pyfedi's `user.hide_read_posts`: when set, listings drop the posts this
    /// viewer has already read (app/api/alpha/utils/post.py:391). The setting was
    /// stored and exposed on two surfaces here and read by nothing, because
    /// nothing ever wrote `read_posts` — there was no read state to filter on.
    pub hide_read_posts: bool,
    /// The score at or below which this viewer's reply listings *hide* a reply
    /// (pyfedi's `reply_hide_threshold`). `None` when the viewer has no such
    /// setting, which upstream treats as "no filtering" — the filter is applied
    /// only `if viewer.reply_hide_threshold`.
    pub reply_hide_threshold: Option<i32>,
    /// The score at or below which a reply renders collapsed, resolved the way
    /// pyfedi resolves it before rendering a thread (`app/post/routes.py:235`):
    /// a logged-in viewer's own value, `-10` when they are logged out, and
    /// **`-1000` when a logged-in viewer's value is falsy** — so a threshold of
    /// 0 means "never collapse", not "collapse everything at or below zero".
    pub reply_collapse_threshold: i32,
    /// Whether anyone is logged in. The collapse rule has one term that differs:
    /// a deleted reply is collapsed only for a signed-in viewer.
    pub authenticated: bool,
    /// User blocks — a logged-in reader whose user_id is in this set will not
    /// receive posts written by blocked users. A reader with no setting receives
    /// all posts. The upstream default is to read from `user_block`, but the
    /// port has not previously applied it in listings.
    pub hide_blocked_users: bool,
    /// Instance blocks — a logged-in reader whose instance is in this set will
    /// not receive posts from users on blocked instances. A reader with no
    /// setting receives all posts.
    pub hide_blocked_instances: bool,
    /// Domain blocks — a logged-in reader whose domain is in this set will not
    /// receive posts from blocked domains (unless the post has no domain).
    pub hide_blocked_domains: bool,
    /// Community blocks — a logged-in reader whose community is in this set will
    /// not receive posts from blocked communities.
    pub hide_blocked_communities: bool,
}

/// The two thresholds for a viewer who is not signed in, in one place because
/// they are read from two directions (the listing filter and the rendering rule)
/// and a second copy of either is a second answer.
const ANON_REPLY_HIDE_THRESHOLD: Option<i32> = None;
const ANON_REPLY_COLLAPSE_THRESHOLD: i32 = -10;
/// A signed-in viewer whose threshold is falsy never sees a reply collapsed —
/// upstream's `if current_user.reply_collapse_threshold else -1000`.
const NEVER_COLLAPSE: i32 = -1000;

pub async fn viewer_visibility(pool: &PgPool, viewer: Option<i64>) -> AppResult<ViewerVisibility> {
    let Some(user_id) = viewer else {
        return Ok(ViewerVisibility {
            hide_bots: false,
            hide_reposters: false,
            viewer_id: None,
            hide_read_posts: false,
            reply_hide_threshold: ANON_REPLY_HIDE_THRESHOLD,
            reply_collapse_threshold: ANON_REPLY_COLLAPSE_THRESHOLD,
            authenticated: false,
            hide_blocked_users: false,
            hide_blocked_instances: false,
            hide_blocked_domains: false,
            hide_blocked_communities: false,
        });
    };

    let row: Option<(Option<i32>, Option<i32>, Option<i32>, Option<i32>, Option<bool>)> =
        sqlx::query_as(
            r#"
        SELECT ignore_bots, ignore_reposters, reply_hide_threshold, reply_collapse_threshold,
               hide_read_posts
        FROM "user" WHERE id = $1
        "#,
        )
        .bind(user_id)
        .fetch_optional(pool)
        .await?;

    // The four block kinds — user, instance, domain, community — are each
    // written by a route and stored in their own table, and each has been
    // read by nothing in listings. Upstream applies all four in the post
    // listing's WHERE clause (app/api/alpha/utils/post.py:126-144) and in
    // the community listing's filter, so a reader who blocks a user still
    // receives that user's posts. The four are read in one query here rather
    // than four, because they share the reader and the four separate queries
    // would drift in which they each returned.
    //
    // The WHERE clauses are written with the reader's id, not a join: a
    // reader with no blocks gets `false` from every one, and the listing
    // predicate is only added when the value is true (see `predicates`).
    // Whether the viewer has a block of each kind. The instance check counts
    // the bans as well as the blocks, because upstream's filter is emitted
    // against `blocked_or_banned_instances` (app/utils.py:1595-1599) -- the
    // combined list. A viewer who banned an instance but blocked none would
    // otherwise get no instance filter at all, and would keep seeing that
    // instance's posts.
    let block_row: Option<(bool, bool, bool, bool)> = sqlx::query_as(
        r#"
        SELECT
            EXISTS(SELECT 1 FROM user_block     WHERE user_id = $1),
            EXISTS(SELECT 1 FROM instance_block WHERE user_id = $1)
                OR EXISTS(SELECT 1 FROM instance_ban WHERE user_id = $1),
            EXISTS(SELECT 1 FROM domain_block   WHERE user_id = $1),
            EXISTS(SELECT 1 FROM community_block WHERE user_id = $1)
        "#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    let (ignore_bots, ignore_reposters, reply_hide_threshold, reply_collapse_threshold, hide_read_posts) =
        row.unwrap_or((None, None, None, None, None));

    let (hide_blocked_users, hide_blocked_instances, hide_blocked_domains, hide_blocked_communities) =
        block_row.unwrap_or((false, false, false, false));

    Ok(ViewerVisibility {
        hide_bots: ignore_bots == Some(1),
        hide_reposters: ignore_reposters == Some(1),
        viewer_id: Some(user_id),
        hide_read_posts: hide_read_posts.unwrap_or(false),
        reply_hide_threshold: reply_hide_threshold.filter(|t| *t != 0),
        reply_collapse_threshold: reply_collapse_threshold
            .filter(|t| *t != 0)
            .unwrap_or(NEVER_COLLAPSE),
        authenticated: true,
        hide_blocked_users,
        hide_blocked_instances,
        hide_blocked_domains,
        hide_blocked_communities,
    })
}

impl ViewerVisibility {
    /// The `WHERE` fragments this viewer's settings imply, for a **post** table
    /// aliased `alias`. Literal SQL (no binds) so a caller can append them to a
    /// query already using positional parameters without renumbering anything.
    ///
    /// The alias is a parameter because this filter has to hold on every
    /// surface that shows posts — `/api/posts`, topics, tags, feeds, and the
    /// alpha API — and each of those names the table differently. Hard-coding
    /// one alias is how a listing ends up quietly unfiltered.
    pub fn post_predicates(&self, alias: &str) -> Vec<String> {
        let mut out = Vec::new();
        if self.hide_bots {
            out.push(format!("AND {}.from_bot = FALSE", alias));
        }
        if self.hide_reposters {
            out.push(format!("AND {}.from_reposter = FALSE", alias));
        }
        // `hide_read_posts`, matching pyfedi's filter (app/api/alpha/utils/post.py:391).
        //
        // The viewer id is formatted into the fragment rather than bound, because this
        // function's contract is literal SQL that a caller can append to a query whose
        // positional parameters are already in use (see the note above). That is only
        // safe because the value is an i64 straight from the session — no text ever
        // reaches it, so there is nothing to inject.
        if self.hide_read_posts {
            if let Some(uid) = self.viewer_id {
                out.push(format!(
                    "AND NOT EXISTS (SELECT 1 FROM read_posts rp \
                     WHERE rp.read_post_id = {}.id AND rp.user_id = {})",
                    alias, uid
                ));
            }
        }
        // The four block kinds — user, instance, domain, community — mirror
        // upstream's filter at app/api/alpha/utils/post.py:126-144. Each is only
        // emitted when the viewer actually HAS a block of that kind (the
        // viewer_visibility query returns true/false for each). The predicates
        // follow upstream's exact shapes:
        // - blocked users: exclude posts by those users (p.user_id NOT IN)
        // - blocked instances: exclude posts whose author OR community is on a blocked instance
        // - blocked domains: exclude posts from blocked domains (unless domain is NULL)
        // - blocked communities: exclude posts in blocked communities
        if self.hide_blocked_users {
            if let Some(uid) = self.viewer_id {
                out.push(format!(
                    "AND {}.user_id NOT IN (SELECT blocked_id FROM user_block WHERE user_id = {})",
                    alias, uid
                ));
            }
        }
        if self.hide_blocked_instances {
            if let Some(uid) = self.viewer_id {
                // Upstream writes this as two clauses over the joined community:
                // `c.instance_id NOT IN :ids AND p.instance_id NOT IN :ids`
                // (app/api/alpha/utils/post.py:141). Here the community side is
                // a subquery rather than a reference to the joined `c`, because
                // this fragment is appended to queries that do NOT all join
                // community — the tag page's COUNT does not, and a fragment that
                // names an alias the caller lacks is a 500 on that surface only.
                //
                // Upstream writes this as two clauses with NO NULL allowance:
                // `c.instance_id NOT IN :ids AND p.instance_id NOT IN :ids`
                // (app/api/alpha/utils/post.py:141).
                //
                // The port used to add `OR instance_id IS NULL`, on the
                // reasoning that a local post has no instance_id. That is now
                // false: `post::insert_post` stamps the local instance, and
                // `post::backfill_local_instances` stamps the rows written
                // before that. A NULL there means "origin never recorded", and
                // a NULL must not be read as "local" — the allowance made every
                // post with an unrecorded origin immune to every instance
                // block, which is the opposite of what the filter is for.
                //
                // The community side is a subquery rather than a reference to
                // the joined `c`, because this fragment is appended to queries
                // that do NOT all join community — the tag page's COUNT does
                // not, and a fragment that names an alias the caller lacks is a
                // 500 on that surface only.
                // The id list is `blocked_or_banned_instances` -- the blocks
                // AND the bans (app/utils.py:1595-1599). Upstream's post
                // filter uses that list, not the blocks alone.
                out.push(format!(
                    "AND {}.instance_id NOT IN \
                     (SELECT * FROM ( \
                        SELECT ib.instance_id AS id FROM instance_block ib WHERE ib.user_id = {} \
                        UNION \
                        SELECT ban.instance_id AS id FROM instance_ban ban WHERE ban.user_id = {} \
                      ) blocked_instances) \
                     AND {}.community_id NOT IN \
                     (SELECT c2.id FROM community c2 WHERE c2.instance_id IN \
                     (SELECT * FROM ( \
                        SELECT ib.instance_id AS id FROM instance_block ib WHERE ib.user_id = {} \
                        UNION \
                        SELECT ban.instance_id AS id FROM instance_ban ban WHERE ban.user_id = {} \
                      ) blocked_instances2))",
                    alias, uid, uid, alias, uid, uid
                ));
            }
        }
        if self.hide_blocked_domains {
            if let Some(uid) = self.viewer_id {
                out.push(format!(
                    "AND ({}.domain_id IS NULL OR {}.domain_id NOT IN (SELECT domain_id FROM domain_block WHERE user_id = {}))",
                    alias, alias, uid
                ));
            }
        }
        if self.hide_blocked_communities {
            if let Some(uid) = self.viewer_id {
                out.push(format!(
                    "AND {}.community_id NOT IN (SELECT community_id FROM community_block WHERE user_id = {})",
                    alias, uid
                ));
            }
        }
        out
    }

    /// Post listings are aliased `p` throughout, which is what this returns.
    pub fn predicates(&self) -> Vec<String> {
        self.post_predicates("p")
    }

    /// The fragments that apply to a **reply** listing, aliased `alias`.
    ///
    /// Upstream collapses the two settings here: a reply carries `from_bot` and
    /// no reposter flag, so `app/post/util.py` filters `PostReply.from_bot =
    /// FALSE` when *either* setting is Hide. Filtering on the two flags
    /// separately, as posts do, would leave a reposter's comments visible to a
    /// viewer who asked to hide them — the two columns answer one question here.
    pub fn comment_predicates(&self, alias: &str) -> Vec<String> {
        if self.hide_bots || self.hide_reposters {
            vec![format!("AND {}.from_bot = FALSE", alias)]
        } else {
            Vec::new()
        }
    }

    /// The same predicates, plus the viewer's own low-score hide rule.
    ///
    /// pyfedi filters reply listings by the viewer's threshold
    /// (`app/post/util.py:162`):
    ///
    /// ```text
    /// if viewer.reply_hide_threshold and not (viewer.is_admin_or_staff()
    ///                                         or post.community.is_moderator()):
    ///     comments = comments.filter(or_(PostReply.score > threshold,
    ///                                    PostReply.collapsible == False))
    /// ```
    /// Three parts, each of which changes the behaviour, and the third is the one
    /// a summary would drop: **a reply that is not collapsible is never hidden**.
    /// That is what protects the post's own author's replies, which are stamped
    /// non-collapsible at insert.
    ///
    /// A viewer is exempt if they **moderate the community *or* are an instance
    /// admin/staff** — upstream's `is_admin_or_staff()` exactly. An earlier version of
    /// this comment claimed the port could not express the second half ("it has no
    /// instance-role table, so on a single instance there is no such user to exempt");
    /// both halves of that were wrong. On a single instance the operator *is* the admin,
    /// and `is_admin_user` already identifies them, so the exemption is expressed here.
    ///
    /// `ThreadView::moderator` remains the *moderation authority* question (locking,
    /// distinguishing, the moderator control on a reply) and is deliberately NOT the same
    /// answer: upstream does not make an instance admin a moderator of every community.
    ///
    /// The narrowing that IS real: upstream exempts staff as well as admins, and this port
    /// has no staff role, so only the admin half is expressed -- said out loud, unlike the
    /// version of this comment it replaces.
    pub fn reply_predicates(&self, alias: &str, exempt: bool) -> Vec<String> {
        let mut predicates = self.comment_predicates(alias);
        // Upstream's reply listings carry the same two block filters the post
        // listings carry (app/post/util.py:154-161, and the same pair in
        // `get_comment_branch` at :213-220):
        //
        // ```text
        // instance_ids = blocked_or_banned_instances(viewer.id)
        // if instance_ids:
        //     comments = comments.filter(or_(PostReply.instance_id.not_in(instance_ids),
        //                                       PostReply.instance_id == None))
        // blocked_accounts = blocked_users(viewer.id)
        // if blocked_accounts:
        //     comments = comments.filter(PostReply.user_id.not_in(blocked_accounts))
        // ```
        //
        // Neither is exempt for admins or moderators: upstream applies them
        // before the threshold rule and outside its `is_admin_or_staff()` guard.
        // The `exempt` flag only relaxes the *score* threshold, which is the
        // one rule upstream wraps in the admin check.
        //
        // The instance filter keeps upstream's `== None` allowance, for the same
        // reason the post filter does: a NULL instance_id is a local reply, and
        // `NULL NOT IN (...)` is NULL, so without the allowance one block row
        // would hide every local reply in the thread.
        if let Some(uid) = self.viewer_id {
            if self.hide_blocked_instances {
                // Upstream's reply filter is
                // `or_(PostReply.instance_id.not_in(instance_ids),
                //      PostReply.instance_id == None)`
                // (app/post/util.py:155, and the same pair in
                // `get_comment_branch` at :214), and `instance_ids` is
                // `blocked_or_banned_instances(viewer.id)` -- the blocks AND the
                // bans (app/utils.py:1595-1599). So the banned instances are
                // part of the same filter, not a separate one.
                //
                // The NULL allowance is upstream's own and is kept here: a
                // reply whose origin was never recorded is not on a blocked
                // instance, and upstream says so. (The post filter has no such
                // allowance -- app/api/alpha/utils/post.py:141 -- and the port
                // now matches that too, because the write paths stamp the
                // instance.)
                predicates.push(format!(
                    "AND ({alias}.instance_id IS NULL OR {alias}.instance_id NOT IN \
                     (SELECT * FROM ( \
                        SELECT ib.instance_id AS id FROM instance_block ib WHERE ib.user_id = {uid} \
                        UNION \
                        SELECT ban.instance_id AS id FROM instance_ban ban WHERE ban.user_id = {uid} \
                      ) blocked_instances))"
                ));
            }
            if self.hide_blocked_users {
                predicates.push(format!(
                    "AND {alias}.user_id NOT IN \
                     (SELECT ub.blocked_id FROM user_block ub WHERE ub.user_id = {uid})"
                ));
            }
        }
        if let Some(threshold) = self.reply_hide_threshold {
            if !exempt {
                predicates.push(format!(
                    "AND ({alias}.score > {threshold} OR {alias}.collapsible = FALSE)"
                ));
            }
        }
        predicates
    }

    /// Whether this viewer receives a reply collapsed.
    ///
    /// pyfedi's rendering rule, `app/templates/post/_post_reply_teaser.html:12`:
    ///
    /// ```text
    /// collapsed = ((score <= reply_collapse_threshold and collapsible)
    ///              or deleted) and not no_collapse                       # signed in
    /// collapsed = (score <= -10 and collapsible) and not no_collapse     # not signed in
    /// ```
    /// `no_collapse` is set for the admin and moderator views, which is the same
    /// exemption the hide filter makes — a moderator reads the thread as it is.
    /// The `deleted` term is the signed-in branch only; upstream does not collapse
    /// a deleted reply for a reader who is not signed in.
    pub fn reply_is_collapsed(
        &self,
        score: i32,
        collapsible: bool,
        deleted: bool,
        exempt: bool,
    ) -> bool {
        if exempt {
            return false;
        }
        let low = score <= self.reply_collapse_threshold && collapsible;
        if self.authenticated {
            low || deleted
        } else {
            low
        }
    }

    /// Whether the viewer moderates the community this thread belongs to, which
    /// both halves of the rule above exempt. One query, and the caller may hold
    /// the answer for a whole listing.
    pub async fn moderates(
        pool: &PgPool,
        viewer: Option<i64>,
        community_id: Option<i64>,
    ) -> AppResult<bool> {
        let (Some(user_id), Some(community_id)) = (viewer, community_id) else {
            return Ok(false);
        };
        let role: Option<Option<i32>> = sqlx::query_scalar(
            "SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2",
        )
        .bind(user_id)
        .bind(community_id)
        .fetch_optional(pool)
        .await?;
        Ok(role.flatten().unwrap_or(0) >= 2)
    }
}

/// A viewer's view of one thread: their settings, whether they moderate the community
/// it lives in, and whether they are an instance admin/staff.
///
/// Both halves of pyfedi's collapse behaviour exempt a viewer who is *either* a community
/// moderator *or* an instance admin/staff (`is_admin_or_staff()`, `app/post/util.py:162`),
/// so the answer belongs with the settings rather than being re-derived per reply — a
/// listing resolves it once and every reply in it agrees.
///
/// The two fields are deliberately separate. `moderator` also answers the *authority*
/// question (`CommentResponse::can_moderate`, locking, distinguishing); `is_admin_or_staff`
/// answers only the *visibility* question. Folding them together would hand an instance
/// admin a moderator's powers in every community, which is not what upstream does.
pub struct ThreadView {
    pub visibility: ViewerVisibility,
    pub moderator: bool,
    pub is_admin_or_staff: bool,
}

impl ThreadView {
    /// Whether this viewer is exempt from both reply visibility rules — the one place
    /// that question is answered, so the hide rule and the collapse rule cannot disagree.
    pub fn reply_filter_exempt(&self) -> bool {
        self.moderator || self.is_admin_or_staff
    }

    pub async fn for_community(
        pool: &PgPool,
        viewer: Option<i64>,
        community_id: Option<i64>,
    ) -> AppResult<Self> {
        let visibility = viewer_visibility(pool, viewer).await?;
        let moderator = ViewerVisibility::moderates(pool, viewer, community_id).await?;
        // An anonymous viewer is not an admin -- false, not a default that merely looks safe.
        let is_admin_or_staff = match viewer {
            Some(v) => is_admin_or_staff(pool, v).await?,
            None => false,
        };
        Ok(Self {
            visibility,
            moderator,
            is_admin_or_staff,
        })
    }

    /// Resolve the view from a post id, for handlers that hold a reply and not
    /// its community.
    pub async fn for_post(pool: &PgPool, viewer: Option<i64>, post_id: i64) -> AppResult<Self> {
        // `post.community_id` is nullable (`ON DELETE SET NULL`), so the column
        // itself can be NULL: the scalar has to be read as `Option<i64>` and
        // then flattened, or the decode of a NULL into `i64` fails the request
        // for a post whose community was deleted.
        let community_id: Option<i64> =
            sqlx::query_scalar::<_, Option<i64>>("SELECT community_id FROM post WHERE id = $1")
                .bind(post_id)
                .fetch_optional(pool)
                .await?
                .flatten();
        Self::for_community(pool, viewer, community_id).await
    }

    pub fn collapsed(&self, score: i32, collapsible: bool, deleted: bool) -> bool {
        self.visibility
            .reply_is_collapsed(score, collapsible, deleted, self.reply_filter_exempt())
    }
}

/// Move a post into another community, and record who did it.
///
/// Both doors end the same way — the post's `community_id` changes and the mod log says who
/// moved it and from where — so the effect lives here once and the two callers keep only their
/// own permission rule: the local route (`post_move.rs`) requires a moderator of BOTH
/// communities, while upstream's inbound rule (`app/activitypub/routes.py:1558`) accepts the
/// post's author or a moderator of the origin. `via_ap` is the column that tells a moderator
/// reading the log that the mover was a peer rather than somebody in this browser.
///
/// This is a `post.rs` function, and not a `post_move.rs` one, because the lib declares
/// `post` and the bin declares both — the inbound handler is compiled into both crates.
pub async fn move_post_to_community(
    pool: &PgPool,
    post_id: i64,
    source_community_id: i64,
    target_community_id: i64,
    actor_user_id: i64,
    via_ap: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE post SET community_id = $1 WHERE id = $2")
        .bind(target_community_id)
        .bind(post_id)
        .execute(pool)
        .await?;

    // The replies move with the post.
    //
    // Upstream's `Post.move_to` does exactly this (`app/models.py:2796`):
    //
    //     db.session.execute(text('UPDATE post_reply SET community_id = :community_id,
    //                             instance_id = :instance_id WHERE post_id = :post_id'), ...)
    //
    // A reply carries its own copy of the community id, and a reply left behind
    // pointing at the old community is a reply that no listing of the new
    // community can find and no moderation query of the old one can reach --
    // the same orphan shape this file's other half guards against, reached by
    // a different door. The instance id moves with it for the same reason: it
    // is the reply's copy of the community's instance, and the instance-block
    // filter reads it as a `not_in`, so a stale value filters the reply
    // against the wrong instance's blocks.
    let target_instance_id: Option<i64> =
        sqlx::query_scalar("SELECT instance_id FROM community WHERE id = $1")
            .bind(target_community_id)
            .fetch_optional(pool)
            .await?
            .flatten();
    sqlx::query(
        "UPDATE post_reply SET community_id = $1, instance_id = $2 WHERE post_id = $3",
    )
    .bind(target_community_id)
    .bind(target_instance_id)
    .bind(post_id)
    .execute(pool)
    .await?;

    let reason =
        format!("Moved from community {source_community_id} to community {target_community_id}");
    crate::modlog::add_modlog_entry(
        pool,
        "move_post",
        Some(post_id),
        None,
        Some(target_community_id),
        Some(actor_user_id),
        None,
        Some(reason.as_str()),
        via_ap,
    )
    .await?;

    Ok(())
}

/// Whether this user is an instance admin.
///
/// This lives in the **lib** because `ThreadView` does: the identical queries in
/// `domain::require_admin` and `alpha_user_reply::is_admin_user` sit in the binary's module
/// tree (`src/main.rs`), which a lib module cannot reach. Three copies of one question is two
/// too many; folding them together is a small follow-up, named here rather than pretended away.
///
/// Upstream's rule, taken from `User.is_admin()` (`app/models.py:1255`): **the first user is
/// an admin unconditionally**, and otherwise a user holding the `Admin` role is one. The id-1
/// half is what makes a fresh instance administrable at all -- the operator's own account needs
/// no role row, which is exactly how upstream bootstraps. Without it the only endpoint that
/// grants a role (`POST /api/admin/users/{id}/role`, gated by `domain::require_admin`) cannot
/// be called by anyone on a new deployment.
///
/// Upstream's `is_admin_or_staff()` also accepts the `Staff` role, which upstream's setup
/// command creates (`app/cli.py:210`, weight 2, with its own permissions) and this port does
/// not create at all -- a real narrowing, stated instead of the false one this replaces (which
/// claimed no such user could exist on a single instance). Note `is_instance_admin()` in
/// upstream is a *different* concept (a remote instance's admin, `InstanceRole`), which is the
/// table the old comment was groping for.
/// Returns the concrete `sqlx::Error` rather than this crate's `AppError` on purpose: the
/// binary re-declares these modules (`mod error;` in `main.rs` alongside `pub mod error;` in
/// `lib.rs`), so there are two distinct `AppError` types in the graph and a lib-typed error
/// cannot be `?`-converted in bin code. Every caller converts `sqlx::Error` already.
pub async fn is_admin_or_staff(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    if user_id == 1 {
        return Ok(true); // upstream: `if self.id == 1: return True`
    }
    let is_admin: bool = sqlx::query_scalar(
        r#"
        SELECT EXISTS (
            SELECT 1
            FROM user_role ur
            JOIN role r ON r.id = ur.role_id
            WHERE ur.user_id = $1
              AND LOWER(r.name) = 'admin'
        )
        "#,
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(is_admin)
}

/// This instance's own row id, by the domain it answers for.
///
/// The local id is **not** 1: `instance::ensure_local_instance` exists because two "federated
/// instances" lists both guessed `id = 1`, which holds only until something else inserts a row
/// first. Read it from the domain the server answers for (`activitypub::base_url`), which is the
/// same identity `ensure_local_instance` keys on. `None` means the row is missing, and callers
/// must decide what that means rather than assume an id.
pub async fn local_instance_id(pool: &PgPool) -> Result<Option<i64>, sqlx::Error> {
    let domain = crate::activitypub::base_url()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    sqlx::query_scalar("SELECT id FROM instance WHERE domain = $1")
        .bind(domain)
        .fetch_optional(pool)
        .await
}

/// The instance id to stamp on a row this server created.
///
/// Upstream stamps the author's own instance on every local post
/// (`Post(user_id=..., instance_id=user.instance_id, ...)`, app/shared/post.py:208)
/// and on the reply that a local user writes. The port stamped nothing, so a
/// local post, reply, community or user had a NULL `instance_id`.
///
/// That NULL is not cosmetic. Every "is this on a blocked instance?" filter
/// upstream writes is a `not_in` over the blocked instance ids, and `NULL NOT IN
/// (1, 2)` is NULL, not true — so an unstamped row is invisible to the
/// `WHERE` clause that is supposed to keep it visible. It also makes the row
/// indistinguishable from a remote one to the instance filters, and it is why
/// the community listing's instance filter (upstream's
/// `Community.instance_id.not_in(...)`, which has no NULL allowance) would
/// exclude every local community.
///
/// `ensure_local_instance` is what guarantees the row exists; if the instance
/// row is missing, the stamp is skipped and the row stays NULL rather than
/// pointing at an id that does not exist.
pub async fn stamp_local_instance(conn: &mut PgConnection) -> Result<Option<i64>, sqlx::Error> {
    let domain = crate::activitypub::base_url()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    // `ensure_local_instance` returns the id and is idempotent (ON CONFLICT
    // DO UPDATE), so it is both the guarantee that the row exists and the
    // value to stamp. It can only fail if the `instance` table is missing,
    // which is a schema problem, not a runtime condition.
    // The instance row is created if it is missing. `instance` is a
    // binary-only module in this crate, so this does the same upsert
    // `instance::ensure_local_instance` does rather than calling it: the
    // post module is compiled into the library as well as the binary, and
    // the library does not see the binary's modules.
    // The `software` value is the one the instance row is supposed to carry:
    // the instance lists read it, and a local row that says "unknown" (or
    // anything else) is shown as a foreign server
    // (`instance_row_tests` asserts the exact value).
    //
    // The conflict arm does not overwrite `software`: `instance::
    // ensure_local_instance` is the authority on that column, and this upsert
    // is only a way to get the id of the row that already exists.
    // `instance::ensure_local_instance` is the single definition of "the row
    // this instance answers for": it creates the row if it is missing and
    // keeps its `software` column right (the instance lists read that
    // column, and `instance_row_tests` asserts the exact value). A second
    // definition of the same upsert here would be a second answer to the same
    // question, and the two would drift — as they did once already, when a
    // copy of this function named the software 'ferrisfeed' and the local row
    // had to say 'piefed-rs'.
    let id = crate::instance::ensure_local_instance_in(conn, &domain)
        .await
        .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    Ok(Some(id))
}

/// Stamp the local instance on every local row that has none.
///
/// The write paths stamp `instance_id` as they insert, but rows written
/// BEFORE that change carry a NULL. A NULL is not "local": every instance
/// filter upstream writes is a `not_in`, and `NULL NOT IN (1, 2)` is NULL, not
/// true — so a NULL row falls out of the filter rather than being recognised
/// as local. That is the difference between "this post is on an instance you
/// blocked" and "this post's origin was never recorded", and only the second
/// one is true.
///
/// Which rows are local is decided by their AUTHOR, not by their own column:
/// a post whose author is a local user is a local post, whatever the post's
/// own instance_id says. That is upstream's rule too — upstream stamps
/// `post.instance_id` from the author at insert (app/shared/post.py:208), so
/// the post's instance and the author's instance are the same thing.
///
/// This runs once at startup and is idempotent, so it is safe to re-run.
pub async fn backfill_local_instances(pool: &PgPool) -> Result<(), sqlx::Error> {
    let Some(local_id) = stamp_local_instance(&mut *pool.acquire().await?).await? else {
        return Ok(());
    };

    // Users: a local user is one with no ap_id (a remote actor always has one).
    sqlx::query(
        "UPDATE \"user\" SET instance_id = $1 WHERE instance_id IS NULL AND ap_id IS NULL",
    )
    .bind(local_id)
    .execute(pool)
    .await?;

    // Posts and replies: local when the author is local.
    sqlx::query(
        "UPDATE post SET instance_id = $1 \
         WHERE instance_id IS NULL \
           AND user_id IN (SELECT id FROM \"user\" WHERE instance_id = $1)",
    )
    .bind(local_id)
    .execute(pool)
    .await?;

    sqlx::query(
        "UPDATE post_reply SET instance_id = $1 \
         WHERE instance_id IS NULL \
           AND user_id IN (SELECT id FROM \"user\" WHERE instance_id = $1)",
    )
    .bind(local_id)
    .execute(pool)
    .await?;

    // Communities: local when the owner is local.
    sqlx::query(
        "UPDATE community SET instance_id = $1 \
         WHERE instance_id IS NULL \
           AND user_id IN (SELECT id FROM \"user\" WHERE instance_id = $1)",
    )
    .bind(local_id)
    .execute(pool)
    .await?;

    Ok(())
}

/// Every admin's id -- upstream's `Site.admins()` (`app/models.py:3919`): the `Admin` role,
/// **or the first user**, excluding deleted and banned accounts.
///
/// Upstream's version joins `user_role` *inner*, so a first user holding no role row drops out
/// of the notification list -- contradicting upstream's own `is_admin()`, which answers `True`
/// before it looks at any role. A `LEFT JOIN` is the faithful reading of that predicate, and it
/// is the difference between a fresh instance's operator being told a conversation was reported
/// and never hearing about it.
pub async fn admin_ids(pool: &PgPool) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        r#"
        SELECT DISTINCT u.id
        FROM "user" u
        LEFT JOIN user_role ur ON ur.user_id = u.id
        LEFT JOIN role r ON r.id = ur.role_id
        WHERE u.deleted = false AND u.banned = false
          AND (u.id = 1 OR LOWER(r.name) = 'admin')
        ORDER BY u.id
        "#,
    )
    .fetch_all(pool)
    .await
}

/// The bot / reposter provenance to stamp on a post, taken from the author at
/// the moment of posting — pyfedi computes exactly this in `app/shared/post.py`:
///     `from_bot=user.bot or user.bot_override,
///      from_reposter=user.reposter or user.reposter_override`
/// The `*_override` flags exist so a moderator can mark an account that does not
/// self-identify as one.
pub(crate) async fn author_provenance(
    conn: &mut PgConnection,
    user_id: i64,
) -> AppResult<(bool, bool)> {
    let row: Option<(bool, bool)> = sqlx::query_as(
        r#"
        SELECT COALESCE(bot, FALSE) OR COALESCE(bot_override, FALSE),
               COALESCE(reposter, FALSE) OR COALESCE(reposter_override, FALSE)
        FROM "user" WHERE id = $1
        "#,
    )
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;

    Ok(row.unwrap_or((false, false)))
}

/// pyfedi's tag rules, applied once, where tags enter: trimmed, no leading `#`,
/// lowercased, non-empty, at most 100 characters, deduplicated.
///
/// Normalising on the way in rather than on the way out is what makes `#Photo`
/// and `photo` the same tag instead of two — and it is the same rule
/// `POST /api/tags` applies, so both routes agree on what a tag name is.
fn normalise_tags(tags: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in tags {
        let name = raw.trim().trim_start_matches('#').trim().to_lowercase();
        if name.is_empty() || name.len() > 100 {
            continue;
        }
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Attach hashtags to a post, creating any tag that does not exist yet.
async fn attach_tags(conn: &mut PgConnection, post_id: i64, tags: &[String]) -> AppResult<()> {
    for name in tags {
        let tag_id = sqlx::query_scalar::<_, i64>(
            "INSERT INTO tag (name) VALUES ($1) \
             ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
        )
        .bind(name)
        .fetch_one(&mut *conn)
        .await?;
        sqlx::query(
            "INSERT INTO post_tag (post_id, tag_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(post_id)
        .bind(tag_id)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "UPDATE tag SET post_count = (SELECT COUNT(*) FROM post_tag pt \
                 JOIN post p ON p.id = pt.post_id \
                 WHERE pt.tag_id = $1 AND p.deleted = FALSE) WHERE id = $1",
        )
        .bind(tag_id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The community's default hashtag, if it has one. `NULLIF(TRIM(...), '')` because
/// the column is `NOT NULL DEFAULT ''`, and an empty hashtag is not a hashtag.
async fn community_default_hashtag(pool: &PgPool, community_id: i64) -> AppResult<Option<String>> {
    let found: Option<Option<String>> =
        sqlx::query_scalar("SELECT NULLIF(TRIM(default_hashtag), '') FROM community WHERE id = $1")
            .bind(community_id)
            .fetch_optional(pool)
            .await?;
    Ok(found.flatten())
}

/// Fetch a single post by id, joined with community name and author username.
/// Returns NotFound if the post doesn't exist or is soft-deleted.
async fn fetch_post(pool: &PgPool, post_id: i64) -> AppResult<PostResponse> {
    sqlx::query_as::<_, PostResponse>(
        r#"
        SELECT
            p.id,
            p.title,
            p.body,
            p.body_html,
            p.url,
            p.slug,
            p.community_id,
            c.name AS community_name,
            p.user_id,
            u.user_name AS author_username,
            p.created_at,
            p.posted_at,
            p.edited_at,
            p.score,
            p.up_votes,
            p.down_votes,
            -- Counted, not read. `post.reply_count` is a stored column that no
            -- write path maintains: the deployed UI showed "0 comments" above a
            -- thread with two, because the number came from a column the comment
            -- endpoint never touched. The replies themselves are the truth.
            (SELECT COUNT(*) FROM post_reply pr
              WHERE pr.post_id = p.id AND pr.deleted = FALSE)::int AS reply_count,
            p.comments_enabled,
            p.nsfw,
            p.nsfl,
            p.sticky,
            p.instance_sticky,
            p.deleted,
            p.ai_generated,
            p.from_bot,
            p.from_reposter,
            p.flair_id,
            p.type,
            COALESCE((SELECT array_agg(t.name ORDER BY t.name)
                      FROM post_tag pt JOIN tag t ON t.id = pt.tag_id
                      WHERE pt.post_id = p.id), ARRAY[]::text[]) AS tags
        FROM post p
        LEFT JOIN community c ON c.id = p.community_id
        LEFT JOIN "user" u ON u.id = p.user_id
        WHERE p.id = $1 AND p.deleted = FALSE
        "#,
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Post {} not found", post_id)))
}

// ---------------------------------------------------------------------------
// 1. GET /api/posts — list posts
// ---------------------------------------------------------------------------

pub async fn list_posts(
    State(pool): State<PgPool>,
    auth: OptionalAuthUser,
    Query(params): Query<ListPostsQuery>,
) -> AppResult<Json<PostListResponse>> {
    let page = params.page.unwrap_or(1).max(1);
    let per_page = params.per_page.unwrap_or(50).clamp(1, 200);
    let offset = (page - 1) * per_page;

    // Viewer-dependent filtering: a logged-in reader who set bot or reposter
    // posts to "Hide" does not receive them (pyfedi filters the same way in
    // `app/api/alpha/utils/post.py`).
    let viewer_id = auth.0.as_ref().map(|u| u.user_id);
    let visibility = viewer_visibility(&pool, viewer_id).await?;

    let sort = params.sort.as_deref().unwrap_or("hot");

    // The view filter narrows the set to a group of communities
    // (`app/main/routes.py:117-141`).
    let view_filter = params.view_filter.as_deref().unwrap_or("all");
    let view_sql = if view_filter == "all" || view_filter.is_empty() {
        String::new()
    } else {
        view_filter_sql(view_filter, viewer_id, local_instance_id(&pool).await?)
    };

    let ordering = order_clause_for(sort);
    let order_clause = ordering.order;
    // A sort may narrow the set as well as order it (`utils.py:3681-3702`), so
    // the fragment has to reach the count query too.
    let sort_filter = ordering.filter;

    // Count query. The viewer's filters apply here as well as to the page —
    // otherwise `total` advertises posts the page deliberately withholds.
    let visibility_sql = visibility.predicates().join(" ");

    // The count carries the community join too: `local` and `popular` are
    // predicates on the community, so a count without it would advertise rows
    // the page does not show.
    let count_sql = format!(
        "SELECT COUNT(*) FROM post p LEFT JOIN community c ON c.id = p.community_id \
         WHERE p.deleted = FALSE {} {} {} {}",
        if params.community_id.is_some() {
            "AND p.community_id = $1"
        } else {
            ""
        },
        visibility_sql,
        sort_filter,
        view_sql
    );

    let total: i64 = if let Some(cid) = params.community_id {
        sqlx::query_scalar::<_, i64>(&count_sql)
            .bind(cid)
            .fetch_one(&pool)
            .await?
    } else {
        sqlx::query_scalar::<_, i64>(&count_sql)
            .fetch_one(&pool)
            .await?
    };

    let community_filter = if params.community_id.is_some() {
        "AND p.community_id = $1"
    } else {
        ""
    };

    let query_str = format!(
        "{} WHERE p.deleted = FALSE {} {} {} {} ORDER BY {} LIMIT {} OFFSET {}",
        POST_PROJECTION, community_filter, visibility_sql, sort_filter, view_sql, order_clause,
        per_page, offset
    );

    let posts = if let Some(cid) = params.community_id {
        sqlx::query_as::<_, PostResponse>(&query_str)
            .bind(cid)
            .fetch_all(&pool)
            .await?
    } else {
        sqlx::query_as::<_, PostResponse>(&query_str)
            .fetch_all(&pool)
            .await?
    };

    Ok(Json(PostListResponse {
        posts,
        total,
        page,
        per_page,
    }))
}

// ---------------------------------------------------------------------------
// 2. GET /api/posts/:id — get single post
// ---------------------------------------------------------------------------

pub async fn get_post(
    State(pool): State<PgPool>,
    Path(post_id): Path<i64>,
) -> AppResult<Json<PostResponse>> {
    let post = fetch_post(&pool, post_id).await?;
    Ok(Json(post))
}

// ---------------------------------------------------------------------------
// 3. POST /api/posts — create post
// ---------------------------------------------------------------------------

pub async fn create_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<CreatePostRequest>,
) -> AppResult<Json<PostResponse>> {
    // Validate title
    if req.title.trim().is_empty() {
        return Err(AppError::Validation("Title cannot be empty".into()));
    }

    // Check community exists
    require_community_exists(&pool, req.community_id).await?;

    // Check user is not banned
    require_not_banned(&pool, auth.user_id, req.community_id).await?;

    // The author's bot / reposter provenance is stamped on the post so that a
    // reader can filter it later (pyfedi `app/shared/post.py`). It is read at
    // creation rather than at read time on purpose: the flag describes the post
    // as it was posted, so un-flagging an account does not retroactively change
    // posts that were already marked.
    // One transaction over the writes that make a post: the row, its ranking,
    // and its tags. The insert used to commit on its own and the ranking was a
    // second statement, so a failure between them (a ranking expression that
    // raises, a full disk) left a committed post that no listing could sort —
    // posts 20 and 21 in this database are exactly that, from row 14.
    //
    // `insert_post` takes the connection rather than the pool so the same
    // definition serves this transaction and RSS ingestion; there is one
    // "create a post", not two that drift.
    let mut tx = pool.begin().await?;
    let post_id = insert_post(
        &mut tx,
        auth.user_id,
        req.community_id,
        &req.title,
        req.body.as_deref(),
        req.url.as_deref(),
        &req.post_type.unwrap_or_else(|| "link".to_string()),
        req.nsfw.unwrap_or(false),
        req.language_id,
        None,
    )
    .await?;

    // Fetch the full post with joined names for the response
    // Tags: the post's own, or the community's default when it brings none.
    //
    // The default is upstream's `form.tags.data = community.default_hashtag`, but
    // applied on the server rather than only in the compose form, so it holds for
    // API clients and federated deliveries too: a community about photography
    // should federate under #photography whatever wrote the post. Applied before
    // the read below, so the response is the post as stored rather than as sent.
    let mut tags = normalise_tags(req.tags.clone().unwrap_or_default());
    if tags.is_empty() {
        if let Some(default) = community_default_hashtag(&pool, req.community_id).await? {
            tags = normalise_tags(std::iter::once(default));
        }
    }
    if !tags.is_empty() {
        attach_tags(&mut tx, post_id, &tags).await?;
    }

    tx.commit().await?;
    crate::site_activity::mark_site_active();

    let full_post = fetch_post(&pool, post_id).await?;

    // ── ActivityPub: enqueue a Create activity to the author's followers ──
    crate::activitypub::enqueue_post_create(&pool, auth.user_id, post_id).await?;

    Ok(Json(full_post))
}

/// Insert a post and return its id. **The single definition of "create a
/// post"**: the HTTP handler above and RSS ingestion both call it, so the
/// provenance stamp, the slug and the rendered `body_html` cannot drift between
/// the two — `body_html` was read by four handlers and computed by none for
/// exactly that reason (see `markdown.rs`).
#[allow(clippy::too_many_arguments)]
pub async fn insert_post(
    conn: &mut PgConnection,
    author_id: i64,
    community_id: i64,
    title: &str,
    body: Option<&str>,
    url: Option<&str>,
    post_type: &str,
    nsfw: bool,
    language_id: Option<i64>,
    flair_id: Option<i64>,
) -> AppResult<i64> {
    let (from_bot, from_reposter) = author_provenance(&mut *conn, author_id).await?;
    let slug = slugify(title);

    // Stamp the author's instance before writing, so every local post carries a
    // real instance_id rather than NULL. NULL must never land here: the listing
    // filters treat NULL as "remote, unblocked" only because the post filter
    // keeps NULL posts visible (see comment at HideFilter::predicates). Without
    // this stamp, every local post is NULL and the post listing hides them all.
    let local_instance = crate::post::stamp_local_instance(&mut *conn).await?;

    let post_id = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO post (
            user_id, community_id, instance_id, title, slug, body, body_html, url,
            nsfw, language_id, type, comments_enabled, deleted,
            created_at, posted_at, score, up_votes, down_votes, reply_count,
            from_bot, from_reposter, flair_id,
            search_vector
        )
        VALUES (
            $1, $2, $3, $4, $5, $6, $7, $8,
            $9, $10, $11, TRUE, FALSE,
            NOW(), NOW(), 0, 0, 0, 0,
            $12, $13, $14,
            to_tsvector('simple', $4 || ' ' || COALESCE($6, ''))
        )
        RETURNING id
        "#,
    )
    .bind(author_id)
    .bind(community_id)
    .bind(local_instance)
    .bind(title)
    .bind(&slug)
    .bind(body)
    .bind(crate::markdown::to_html_opt(body))
    .bind(url)
    .bind(nsfw)
    .bind(language_id)
    .bind(post_type)
    .bind(from_bot)
    .bind(from_reposter)
    .bind(flair_id)
    .fetch_one(&mut *conn)
    .await?;

    // Upstream ranks the post as it inserts (`app/models.py:2153`). Doing it here
    // rather than in the INSERT keeps one definition of the formula
    // (`post_ranking`), and it matters for the listing: a post left at the
    // column's `DEFAULT 0.0` sorts below every voted post in "hot" no matter how
    // new it is.
    refresh_post_ranking(&mut *conn, post_id).await?;

    Ok(post_id)
}

// ---------------------------------------------------------------------------
// 4. PUT /api/posts/:id — edit post
// ---------------------------------------------------------------------------

pub async fn edit_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(post_id): Path<i64>,
    Json(req): Json<EditPostRequest>,
) -> AppResult<Json<PostResponse>> {
    // Fetch existing post to check ownership
    let existing = fetch_post(&pool, post_id).await?;

    require_community_mod_or_author(&pool, auth.user_id, existing.user_id, existing.community_id)
        .await?;

    // Build dynamic update
    let mut sets: Vec<String> = Vec::new();
    let mut idx: u8 = 1;

    if req.title.is_some() {
        idx += 1;
        sets.push(format!("title = ${}", idx));
    }
    if req.body.is_some() {
        idx += 1;
        sets.push(format!("body = ${}", idx));
        idx += 1;
        sets.push(format!("body_html = ${}", idx));
    }
    if req.nsfw.is_some() {
        idx += 1;
        sets.push(format!("nsfw = ${}", idx));
    }

    if sets.is_empty() {
        return Err(AppError::Validation("Nothing to update".into()));
    }

    sets.push("edited_at = NOW()".into());

    // We always have post_id as $1 in the WHERE clause
    let set_clause = sets.join(", ");
    let sql = format!(
        "UPDATE post SET {} WHERE id = $1 AND deleted = FALSE RETURNING id",
        set_clause
    );

    let mut query = sqlx::query_scalar::<_, i64>(&sql).bind(post_id);

    if let Some(ref title) = req.title {
        if title.trim().is_empty() {
            return Err(AppError::Validation("Title cannot be empty".into()));
        }
        query = query.bind(title);
    }
    if let Some(ref body) = req.body {
        query = query.bind(body);
        query = query.bind(crate::markdown::to_html(body));
    }
    if let Some(nsfw) = req.nsfw {
        query = query.bind(nsfw);
    }

    query
        .fetch_optional(&pool)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Post {} not found", post_id)))?;

    // Recalculate slug if title was changed
    if let Some(ref title) = req.title {
        let new_slug = slugify(title);
        sqlx::query("UPDATE post SET slug = $1 WHERE id = $2")
            .bind(&new_slug)
            .bind(post_id)
            .execute(&pool)
            .await?;
    }

    // ── ActivityPub: the community's remote followers hold a copy of this post ──
    crate::activitypub::enqueue_post_update(&pool, post_id).await?;

    let post = fetch_post(&pool, post_id).await?;
    Ok(Json(post))
}

// ---------------------------------------------------------------------------
// 5. DELETE /api/posts/:id — soft delete
// ---------------------------------------------------------------------------

pub async fn delete_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(post_id): Path<i64>,
) -> AppResult<Json<MessageResponse>> {
    let existing = fetch_post(&pool, post_id).await?;

    // Only author or admin can delete
    if existing.user_id != Some(auth.user_id) {
        require_admin(&pool, auth.user_id).await?;
    }

    // ── ActivityPub: tell the community's remote followers it is gone. Before the soft delete,
    // which is what lets the builder read the row through the same query the Create used. ──
    crate::activitypub::enqueue_post_delete(&pool, post_id).await?;

    let rows = sqlx::query(
        "UPDATE post SET deleted = TRUE, deleted_by = $1 WHERE id = $2 AND deleted = FALSE",
    )
    .bind(auth.user_id)
    .bind(post_id)
    .execute(&pool)
    .await?
    .rows_affected();

    if rows == 0 {
        return Err(AppError::NotFound(format!("Post {} not found", post_id)));
    }

    Ok(Json(MessageResponse {
        message: "Post deleted".into(),
    }))
}

// ---------------------------------------------------------------------------
// 6. POST /api/posts/:id/lock/:mode — lock/unlock comments
// ---------------------------------------------------------------------------

pub async fn lock_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((post_id, mode)): Path<(i64, String)>,
) -> AppResult<Json<MessageResponse>> {
    let existing = fetch_post(&pool, post_id).await?;
    require_community_mod(&pool, auth.user_id, existing.community_id).await?;

    let enabled = match mode.as_str() {
        "lock" => false,
        "unlock" => true,
        _ => {
            return Err(AppError::BadRequest(
                "Mode must be 'lock' or 'unlock'".into(),
            ))
        }
    };

    // The state, the moderators' log and the announcement are one shared effect, so this route
    // and the alpha surface cannot drift apart.
    set_post_reply_state(&pool, post_id, enabled, auth.user_id).await?;

    Ok(Json(MessageResponse {
        message: format!("Comments {}", if enabled { "unlocked" } else { "locked" }),
    }))
}

// ---------------------------------------------------------------------------
// 7. POST /api/posts/:id/feature/:mode — feature/unfeature (sticky)
// ---------------------------------------------------------------------------

pub async fn feature_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((post_id, mode)): Path<(i64, String)>,
) -> AppResult<Json<MessageResponse>> {
    let existing = fetch_post(&pool, post_id).await?;
    require_community_mod(&pool, auth.user_id, existing.community_id).await?;

    let sticky = match mode.as_str() {
        "feature" => true,
        "unfeature" => false,
        _ => {
            return Err(AppError::BadRequest(
                "Mode must be 'feature' or 'unfeature'".into(),
            ))
        }
    };

    let rows = sqlx::query("UPDATE post SET sticky = $1 WHERE id = $2 AND deleted = FALSE")
        .bind(sticky)
        .bind(post_id)
        .execute(&pool)
        .await?
        .rows_affected();

    if rows == 0 {
        return Err(AppError::NotFound(format!("Post {} not found", post_id)));
    }

    Ok(Json(MessageResponse {
        message: format!("Post {}", if sticky { "featured" } else { "unfeatured" }),
    }))
}

// ---------------------------------------------------------------------------
// 8. POST /api/posts/:id/pin/:mode — pin/unpin (instance-wide sticky)
// ---------------------------------------------------------------------------

pub async fn pin_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((post_id, mode)): Path<(i64, String)>,
) -> AppResult<Json<MessageResponse>> {
    let existing = fetch_post(&pool, post_id).await?;
    require_community_mod(&pool, auth.user_id, existing.community_id).await?;

    let pinned = match mode.as_str() {
        "pin" => true,
        "unpin" => false,
        _ => return Err(AppError::BadRequest("Mode must be 'pin' or 'unpin'".into())),
    };

    let rows =
        sqlx::query("UPDATE post SET instance_sticky = $1 WHERE id = $2 AND deleted = FALSE")
            .bind(pinned)
            .bind(post_id)
            .execute(&pool)
            .await?
            .rows_affected();

    if rows == 0 {
        return Err(AppError::NotFound(format!("Post {} not found", post_id)));
    }

    Ok(Json(MessageResponse {
        message: format!("Post {}", if pinned { "pinned" } else { "unpinned" }),
    }))
}

// ---------------------------------------------------------------------------
// 9. POST /api/posts/:id/hide/:mode — hide/unhide
// ---------------------------------------------------------------------------

pub async fn hide_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((post_id, mode)): Path<(i64, String)>,
) -> AppResult<Json<MessageResponse>> {
    // Verify post exists
    fetch_post(&pool, post_id).await?;

    match mode.as_str() {
        "hide" => {
            sqlx::query(
                r#"
                INSERT INTO hidden_posts (user_id, hidden_post_id, interacted_at)
                VALUES ($1, $2, NOW())
                ON CONFLICT (user_id, hidden_post_id) DO NOTHING
                "#,
            )
            .bind(auth.user_id)
            .bind(post_id)
            .execute(&pool)
            .await?;
        }
        "unhide" => {
            sqlx::query("DELETE FROM hidden_posts WHERE user_id = $1 AND hidden_post_id = $2")
                .bind(auth.user_id)
                .bind(post_id)
                .execute(&pool)
                .await?;
        }
        _ => {
            return Err(AppError::BadRequest(
                "Mode must be 'hide' or 'unhide'".into(),
            ))
        }
    }

    Ok(Json(MessageResponse {
        message: format!(
            "Post {}",
            if mode == "hide" { "hidden" } else { "unhidden" }
        ),
    }))
}

// 9b. POST /api/posts/:id/read/:mode — mark read/unread
// ---------------------------------------------------------------------------

/// Record (or clear) that this reader has read a post.
///
/// pyfedi keeps this in `read_posts` and calls it `mark_post_read`
/// (`app/shared/post.py:1306`), appending only when the reader has not already
/// read the post — hence the `ON CONFLICT DO NOTHING` rather than an update.
/// `read = false` is upstream's own "unread" direction (`data['read']` can be
/// False, `app/api/alpha/utils/post.py:1877`).
///
/// The row is what makes a stored setting real: this port has been saving and
/// serving `user.hide_read_posts` on two surfaces while nothing ever wrote the
/// read state the setting filters on, so turning it on changed nothing and
/// looked exactly like a filter that was off.
pub async fn mark_post_read(
    pool: &PgPool,
    user_id: i64,
    post_id: i64,
    read: bool,
) -> AppResult<()> {
    if read {
        sqlx::query(
            r#"
            INSERT INTO read_posts (user_id, read_post_id, interacted_at)
            VALUES ($1, $2, NOW())
            ON CONFLICT (user_id, read_post_id) DO NOTHING
            "#,
        )
        .bind(user_id)
        .bind(post_id)
        .execute(pool)
        .await?;
    } else {
        sqlx::query("DELETE FROM read_posts WHERE user_id = $1 AND read_post_id = $2")
            .bind(user_id)
            .bind(post_id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

pub async fn mark_read(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((post_id, mode)): Path<(i64, String)>,
) -> AppResult<Json<MessageResponse>> {
    fetch_post(&pool, post_id).await?;

    let read = match mode.as_str() {
        "read" => true,
        "unread" => false,
        _ => {
            return Err(AppError::BadRequest(
                "Mode must be 'read' or 'unread'".into(),
            ))
        }
    };

    mark_post_read(&pool, auth.user_id, post_id, read).await?;

    Ok(Json(MessageResponse {
        message: format!("Post marked {}", if read { "read" } else { "unread" }),
    }))
}

// ---------------------------------------------------------------------------
// 10. POST /api/posts/:id/bookmark — toggle bookmark
// ---------------------------------------------------------------------------

pub async fn toggle_bookmark(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(post_id): Path<i64>,
) -> AppResult<Json<BookmarkResponse>> {
    // Verify post exists
    fetch_post(&pool, post_id).await?;

    // Try to delete existing bookmark
    let deleted = sqlx::query("DELETE FROM post_bookmark WHERE user_id = $1 AND post_id = $2")
        .bind(auth.user_id)
        .bind(post_id)
        .execute(&pool)
        .await?
        .rows_affected();

    let bookmarked = if deleted > 0 {
        false
    } else {
        // Insert new bookmark
        sqlx::query(
            "INSERT INTO post_bookmark (user_id, post_id, created_at) VALUES ($1, $2, NOW())",
        )
        .bind(auth.user_id)
        .bind(post_id)
        .execute(&pool)
        .await?;
        true
    };

    Ok(Json(BookmarkResponse { bookmarked }))
}

// ---------------------------------------------------------------------------
// 11. POST /api/posts/:id/translate — translate post body (placeholder)
// ---------------------------------------------------------------------------

pub async fn translate_post(
    State(pool): State<PgPool>,
    _auth: AuthUser,
    Path(post_id): Path<i64>,
    Json(req): Json<TranslateRequest>,
) -> AppResult<Json<TranslateResponse>> {
    let post = fetch_post(&pool, post_id).await?;
    let original = post.body.unwrap_or_default();

    Ok(Json(TranslateResponse {
        original: original.clone(),
        translated: format!(
            "[Translation to '{}' not implemented] {}",
            req.target_language, original
        ),
    }))
}

// ---------------------------------------------------------------------------
// 12. GET /api/posts/:id/cross-posts — get cross-posts
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct CrossPostInfo {
    pub id: i64,
    pub title: String,
    pub community_name: Option<String>,
    pub author_username: Option<String>,
    pub created_at: DateTime<Utc>,
    pub score: i32,
}

pub async fn cross_posts(
    State(pool): State<PgPool>,
    _auth: AuthUser,
    Path(post_id): Path<i64>,
) -> AppResult<Json<Vec<CrossPostInfo>>> {
    // Get the cross_posts array from the post
    let cross_ids = sqlx::query_scalar::<_, Option<Vec<i64>>>(
        "SELECT cross_posts FROM post WHERE id = $1 AND deleted = FALSE",
    )
    .bind(post_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Post {} not found", post_id)))?;

    let ids = match cross_ids {
        Some(ids) if !ids.is_empty() => ids,
        _ => return Ok(Json(Vec::new())),
    };

    // Fetch details for each cross-post
    let mut results = Vec::with_capacity(ids.len());
    for cid in &ids {
        if let Ok(Some(info)) = sqlx::query_as::<_, CrossPostInfo>(
            r#"
            SELECT
                p.id,
                p.title,
                c.name AS community_name,
                u.user_name AS author_username,
                p.created_at,
                p.score
            FROM post p
            LEFT JOIN community c ON c.id = p.community_id
            LEFT JOIN "user" u ON u.id = p.user_id
            WHERE p.id = $1 AND p.deleted = FALSE
            "#,
        )
        .bind(cid)
        .fetch_optional(&pool)
        .await
        {
            results.push(info);
        }
    }

    Ok(Json(results))
}

#[cfg(test)]
mod ordering_tests {
    use super::order_clause_for;

    /// The vocabulary is `app/utils.py:3678-3707` in full. A missing arm would
    /// fall into the `hot` catch-all and silently serve the feed order under
    /// another name — which is exactly what `active`, `scaled` and the eight
    /// `top*` values did before this row.
    const VOCABULARY: [&str; 13] = [
        "hot", "scaled", "top_1h", "top_6h", "top_12h", "top", "top_1w", "top_1m", "top_1y",
        "top_all", "new", "old", "active",
    ];

    #[test]
    fn every_sort_has_its_own_arm() {
        for sort in VOCABULARY {
            let o = order_clause_for(sort);
            assert!(
                !o.order.is_empty(),
                "{sort} produced an empty ORDER BY"
            );
        }
        // The catch-all must be `hot`'s order and not `new`'s: before the row,
        // `hot` fell through to `posted_at DESC` and "hot" was "new".
        assert_eq!(order_clause_for("hot").order, order_clause_for("").order);
        assert_eq!(order_clause_for("nonsense").order, order_clause_for("hot").order);
        assert_ne!(order_clause_for("hot").order, order_clause_for("new").order);
    }

    #[test]
    fn the_orders_disagree_with_each_other() {
        // Two sorts that order by the same clause are one sort with two names.
        let mut seen: Vec<&str> = vec![];
        for sort in VOCABULARY {
            let o = order_clause_for(sort);
            let key = format!("{}|{}", o.order, o.filter);
            assert!(!seen.contains(&key.as_str()), "{sort} duplicates {key}");
            seen.push(&*Box::leak(key.into_boxed_str()));
        }
    }

    #[test]
    fn a_windowed_sort_narrows_its_set() {
        for sort in ["top_1h", "top_6h", "top_12h", "top", "top_1w", "top_1m", "top_1y"] {
            let o = order_clause_for(sort);
            assert!(
                o.filter.contains("p.posted_at >"),
                "{sort} must restrict the window, got {:?}",
                o.filter
            );
        }
        assert_eq!(order_clause_for("top_all").filter, "");
        assert!(order_clause_for("active").filter.contains("p.reply_count > 0"));
        assert!(order_clause_for("scaled").filter.contains("p.ranking_scaled IS NOT NULL"));
    }
}

#[cfg(test)]
mod scale_by_tests {
    use super::scale_by;

    /// `app/models.py:897-913`, boundary by boundary.
    #[test]
    fn the_buckets_are_upstreams() {
        // A community with one subscriber or none is always worth three.
        assert_eq!(scale_by(0, Some(100.0)), 3);
        assert_eq!(scale_by(1, Some(100.0)), 3);
        // No large community to compare against: no bonus.
        assert_eq!(scale_by(50, None), 0);
        assert_eq!(scale_by(50, Some(0.0)), 0);
        // influence < 0.05 -> 4
        assert_eq!(scale_by(4, Some(100.0)), 4);
        // < 0.25 -> 3
        assert_eq!(scale_by(20, Some(100.0)), 3);
        // < 0.60 -> 2
        assert_eq!(scale_by(50, Some(100.0)), 2);
        // < 1.0 -> 1
        assert_eq!(scale_by(99, Some(100.0)), 1);
        // the largest community earns nothing
        assert_eq!(scale_by(100, Some(100.0)), 0);
        assert_eq!(scale_by(200, Some(100.0)), 0);
    }
}

#[cfg(test)]
mod view_filter_tests {
    use super::view_filter_sql;

    /// `app/main/routes.py:117-141`, value by value.
    #[test]
    fn each_filter_narrows_its_own_way() {
        assert_eq!(view_filter_sql("all", Some(7), Some(3)), "");
        assert_eq!(view_filter_sql("", Some(7), Some(3)), "");
        // local: this instance's communities, not the hard-coded id 1 upstream
        // uses — here the local instance is 3.
        let local = view_filter_sql("local", None, Some(3));
        assert!(local.contains("c.instance_id = 3"), "{local}");
        assert!(local.contains("c.private = FALSE"), "{local}");
        // popular
        let popular = view_filter_sql("popular", None, Some(3));
        assert!(popular.contains("c.show_popular = TRUE"), "{popular}");
        assert!(popular.contains("c.low_quality = FALSE"), "{popular}");
        // subscribed: the viewer's unbanned memberships
        let sub = view_filter_sql("subscribed", Some(42), Some(3));
        assert!(sub.contains("cm.user_id = 42"), "{sub}");
        // Bans live in `community_ban` here, not on the membership row.
        assert!(sub.contains("community_ban"), "{sub}");
        assert!(sub.contains("cb.user_id = 42"), "{sub}");
    }

    /// A filter that cannot be satisfied must return nothing rather than
    /// everything: an anonymous "subscribed" feed is empty, not "all".
    #[test]
    fn an_unanswerable_filter_is_empty() {
        assert_eq!(view_filter_sql("subscribed", None, Some(3)), "AND FALSE");
        assert_eq!(view_filter_sql("local", None, None), "AND FALSE");
    }

    /// These fragments are concatenated into a query whose positional parameters
    /// are already in use ($1 is the community). A `$` here would shift them.
    #[test]
    fn no_fragment_uses_a_positional_parameter() {
        for f in ["all", "local", "popular", "subscribed", "nonsense"] {
            for uid in [None, Some(1)] {
                for local in [None, Some(3)] {
                    let sql = view_filter_sql(f, uid, local);
                    assert!(!sql.contains('$'), "{f} emitted a placeholder: {sql}");
                }
            }
        }
    }
}
