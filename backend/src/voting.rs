use axum::extract::{Path, State};
use axum::Json;
use chrono::{NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ──────────────────────────── Request / Response types ─────────────────────

#[derive(Debug, Deserialize)]
pub struct PostVoteRequest {
    pub post_id: i64,
    /// 1 = upvote, -1 = downvote
    pub value: i32,
}

#[derive(Debug, Deserialize)]
pub struct CommentVoteRequest {
    pub comment_id: i64,
    /// 1 = upvote, -1 = downvote
    pub value: i32,
}

#[derive(Debug, Serialize)]
pub struct VoteResponse {
    pub score: i32,
    pub user_vote: i32,
}

#[derive(Debug, Serialize)]
pub struct VoteCountResponse {
    pub up_votes: i32,
    pub down_votes: i32,
    pub score: i32,
}

// ──────────────────────── Internal helpers ─────────────────────────────────

const DAILY_VOTE_LIMIT: i64 = 100;

/// Validate vote value is 1, -1, or 0.
///
/// 0 is upstream's reversal (`vote_direction == 'reversal'`): the alpha API
/// sends 0 to withdraw the caller's existing vote
/// (`app/api/alpha/utils/post.py:1503`), and it is a no-op when there is none.
fn validate_vote_value(value: i32) -> AppResult<()> {
    if value != 1 && value != -1 && value != 0 {
        return Err(AppError::Validation(
            "Vote value must be 1 (upvote), -1 (downvote) or 0 (reversal)".into(),
        ));
    }
    Ok(())
}

/// Check whether the user is allowed to downvote in the given community.
///
/// `downvote_accept_mode` is the upstream integer scale in the `community`
/// table (pyfedi `app/models.py:619`, constants in `app/constants.py:86-90`):
///   * `-1` (DOWNVOTE_ACCEPT_NONE)       — downvotes are disabled entirely
///   * `0`  (DOWNVOTE_ACCEPT_ALL)        — everyone may downvote (default)
///   * `2`  (DOWNVOTE_ACCEPT_MEMBERS)    — only community members (role ≥ 1)
///   * `4`  (DOWNVOTE_ACCEPT_INSTANCE)   — only users from this instance
///   * `6`  (DOWNVOTE_ACCEPT_TRUSTED)    — same instance, or a trusted instance
///
/// The old TEXT values (`anyone|members|trusted|no_one`) were a port invention;
/// migration 021 converts the column to the integer scale.
/// Shared with the ActivityPub door: a downvote that arrives from a peer is accepted on the
/// same terms as one cast here, so the two cannot drift apart.
pub(crate) async fn check_downvote_allowed(pool: &PgPool, user_id: i64, community_id: i64) -> AppResult<()> {
    let mode: (Option<i32>,) =
        sqlx::query_as("SELECT downvote_accept_mode FROM community WHERE id = $1")
            .bind(community_id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| AppError::NotFound("Community not found".into()))?;
    let user_instance_id = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT instance_id FROM \"user\" WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .flatten();

    match mode.0.unwrap_or(0) {
        0 => Ok(()),
        -1 => Err(AppError::Forbidden("Forbidden".to_string())),
        2 => {
            let is_member: Option<(i32,)> = sqlx::query_as(
                "SELECT role FROM community_member WHERE user_id = $1 AND community_id = $2",
            )
            .bind(user_id)
            .bind(community_id)
            .fetch_optional(pool)
            .await?;

            match is_member {
                Some(_) => Ok(()),
                None => Err(AppError::Forbidden("Forbidden".to_string())),
            }
        }
        4 => {
            let community_instance_id = sqlx::query_scalar::<_, Option<i64>>(
                "SELECT instance_id FROM community WHERE id = $1",
            )
            .bind(community_id)
            .fetch_one(pool)
            .await?;
            if user_instance_id.is_some() && user_instance_id == community_instance_id {
                Ok(())
            } else {
                Err(AppError::Forbidden("Forbidden".to_string()))
            }
        }
        6 => {
            let community_instance_id = sqlx::query_scalar::<_, Option<i64>>(
                "SELECT instance_id FROM community WHERE id = $1",
            )
            .bind(community_id)
            .fetch_one(pool)
            .await?;
            if user_instance_id.is_some() && user_instance_id == community_instance_id {
                return Ok(());
            }
            let trusted: bool = match user_instance_id {
                Some(uid) => sqlx::query_scalar(
                    "SELECT COALESCE((SELECT trusted FROM instance WHERE id = $1), FALSE)",
                )
                .bind(uid)
                .fetch_one(pool)
                .await?,
                None => false,
            };
            if trusted {
                Ok(())
            } else {
                Err(AppError::Forbidden("Forbidden".to_string()))
            }
        }
        _ => Ok(()), // unknown mode → allow (safe default)
    }
}

/// `app/utils.py:2132` and `:2176` — the head of `can_upvote` / `can_downvote`:
///
/// ```python
/// if user is None or community is None or user.banned or user.bot
///         or user.bot_override or user.ban_votes:
///     return False
/// ```
///
/// followed, in both, by `community.id in communities_banned_from(user.id)`.
/// Every arm is here. `ban_votes` had no column at all before migration 018, so
/// this predicate could not have been written earlier: a muted account's vote
/// was accepted and counted.
///
/// A missing community (a post with `community_id IS NULL`) does not refuse:
/// upstream's `community is None` arm refuses, but here a NULL community means a
/// post whose community row is gone, and refusing would make those posts
/// unvotable for everyone. The distinction is recorded rather than assumed —
/// `app/utils.py:2132` is the rule, the NULL-community exemption is this port's.
pub(crate) async fn vote_refused(
    pool: &PgPool,
    user_id: i64,
    community_id: Option<i64>,
) -> AppResult<bool> {
    let flags: Option<(bool, bool, bool, bool)> = sqlx::query_as(
        r#"SELECT COALESCE(banned, FALSE), COALESCE(bot, FALSE),
                  COALESCE(bot_override, FALSE), COALESCE(ban_votes, FALSE)
           FROM "user" WHERE id = $1"#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    let Some((banned, bot, bot_override, ban_votes)) = flags else {
        return Ok(true);
    };
    if banned || bot || bot_override || ban_votes {
        return Ok(true);
    }

    if let Some(community_id) = community_id {
        let banned_here: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM community_ban WHERE user_id = $1 AND community_id = $2)",
        )
        .bind(user_id)
        .bind(community_id)
        .fetch_one(pool)
        .await?;
        if banned_here {
            return Ok(true);
        }
    }

    Ok(false)
}

/// The vote state to report when a vote is refused, so the caller sees the
/// truth rather than the vote it asked for.
async fn current_post_vote(
    pool: &PgPool,
    user_id: i64,
    post_id: i64,
) -> AppResult<(i32, i32)> {
    let score: Option<i32> = sqlx::query_scalar("SELECT score FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_optional(pool)
        .await?;
    let mine: Option<i32> =
        sqlx::query_scalar("SELECT value FROM post_vote WHERE user_id = $1 AND post_id = $2")
            .bind(user_id)
            .bind(post_id)
            .fetch_optional(pool)
            .await?;
    Ok((score.unwrap_or(0), mine.unwrap_or(0)))
}

/// The comment counterpart of `current_post_vote`.
async fn current_comment_vote(
    pool: &PgPool,
    user_id: i64,
    comment_id: i64,
) -> AppResult<(i32, i32)> {
    let score: Option<i32> = sqlx::query_scalar("SELECT score FROM post_reply WHERE id = $1")
        .bind(comment_id)
        .fetch_optional(pool)
        .await?;
    let mine: Option<i32> =
        sqlx::query_scalar("SELECT value FROM post_reply_vote WHERE user_id = $1 AND post_reply_id = $2")
            .bind(user_id)
            .bind(comment_id)
            .fetch_optional(pool)
            .await?;
    Ok((score.unwrap_or(0), mine.unwrap_or(0)))
}

/// Ensure the user hasn't exceeded the daily vote quota.
/// Shared with the ActivityPub door, for the same reason.
pub(crate) async fn check_vote_quota(pool: &PgPool, user_id: i64) -> AppResult<()> {
    let today: NaiveDate = Utc::now().date_naive();

    let count: (i64,) = sqlx::query_as(
        r#"
        SELECT COUNT(*)
        FROM post_vote
        WHERE user_id = $1 AND created_at >= $2
        "#,
    )
    .bind(user_id)
    .bind(today)
    .fetch_one(pool)
    .await?;

    let reply_count: (i64,) = sqlx::query_as(
        r#"
        SELECT COUNT(*)
        FROM post_reply_vote
        WHERE user_id = $1 AND created_at >= $2
        "#,
    )
    .bind(user_id)
    .bind(today)
    .fetch_one(pool)
    .await?;

    if count.0 + reply_count.0 >= DAILY_VOTE_LIMIT {
        return Err(AppError::BadRequest(format!(
            "Daily vote limit of {} reached. Try again tomorrow.",
            DAILY_VOTE_LIMIT,
        )));
    }
    Ok(())
}

// ──────────────────────── Post vote helpers ────────────────────────────────

/// Recalculate and persist post vote counters, then the ranking.
///
/// The counters are one aggregate over `post_vote`; `ranking` is recomputed by
/// `post::refresh_post_ranking`, the single definition of that formula, which the
/// insert path calls too. This used to set `ranking = score + (up - down) * 0.1`,
/// a formula upstream does not have, into a column upstream sorts "hot" by only
/// after using `post_ranking` — and the listing here read `ranking_scaled`, which
/// nothing wrote. Two columns, two names, neither agreeing with upstream.
/// Shared with the ActivityPub door: a vote that arrives from a peer must leave the same
/// row a local vote of the same value leaves, and the only way to guarantee that is for both
/// to call this.
pub(crate) async fn update_post_vote_counts(pool: &PgPool, post_id: i64) -> AppResult<()> {
    sqlx::query(
        r#"
        UPDATE post
        SET
            score      = COALESCE(sub.new_score, 0),
            up_votes   = COALESCE(sub.new_up, 0),
            down_votes = COALESCE(sub.new_down, 0)
        FROM (
            SELECT
                SUM(value)                                    AS new_score,
                SUM(CASE WHEN value = 1  THEN 1 ELSE 0 END)  AS new_up,
                SUM(CASE WHEN value = -1 THEN 1 ELSE 0 END)  AS new_down
            FROM post_vote
            WHERE post_id = $1
        ) sub
        WHERE post.id = $1
        "#,
    )
    .bind(post_id)
    .execute(pool)
    .await?;

    crate::post::refresh_post_ranking(&mut *pool.acquire().await?, post_id).await?;

    Ok(())
}

/// Upsert a post vote, handle toggle semantics, and return (final_score, user_vote).
///
/// Toggle logic:
///   - Same value already exists → remove the vote (toggle off).
///   - Different value exists  → replace with new value.
///   - No existing vote        → insert new vote.
async fn upsert_post_vote(
    pool: &PgPool,
    user_id: i64,
    post_id: i64,
    value: i32,
) -> AppResult<(i32, i32)> {
    // Fetch existing vote (if any)
    let existing: Option<(i32,)> =
        sqlx::query_as("SELECT value FROM post_vote WHERE user_id = $1 AND post_id = $2")
            .bind(user_id)
            .bind(post_id)
            .fetch_optional(pool)
            .await?;

    let effective_value = if value == 0 {
        // Reversal (upstream `vote_direction == 'reversal'`): withdraw the
        // caller's vote. A no-op when there is none to withdraw.
        if existing.is_some() {
            sqlx::query("DELETE FROM post_vote WHERE user_id = $1 AND post_id = $2")
                .bind(user_id)
                .bind(post_id)
                .execute(pool)
                .await?;
        }
        0
    } else {
        match existing {
            Some((old,)) if old == value => {
                // Toggle off — delete the vote
                sqlx::query("DELETE FROM post_vote WHERE user_id = $1 AND post_id = $2")
                    .bind(user_id)
                    .bind(post_id)
                    .execute(pool)
                    .await?;
                0
            }
            Some(_) => {
                // Different value — update
                sqlx::query("UPDATE post_vote SET value = $1 WHERE user_id = $2 AND post_id = $3")
                    .bind(value)
                    .bind(user_id)
                    .bind(post_id)
                    .execute(pool)
                    .await?;
                value
            }
            None => {
                // New vote — insert
                sqlx::query(
                    r#"
                INSERT INTO post_vote (user_id, post_id, value)
                VALUES ($1, $2, $3)
                ON CONFLICT (user_id, post_id) DO UPDATE SET value = $3
                "#,
                )
                .bind(user_id)
                .bind(post_id)
                .bind(value)
                .execute(pool)
                .await?;
                value
            }
        }
    };

    // Recalculate all post vote counters
    update_post_vote_counts(pool, post_id).await?;

    // Read back the final score
    let row: Option<(i32,)> = sqlx::query_as("SELECT score FROM post WHERE id = $1")
        .bind(post_id)
        .fetch_optional(pool)
        .await?;

    let score = row.map(|r| r.0).unwrap_or(0);
    Ok((score, effective_value))
}

// ──────────────────────── Comment vote helpers ─────────────────────────────

/// Recalculate and persist comment vote counters + ranking in a single query.
/// Shared with the ActivityPub door, for the same reason as the post counterpart.
pub(crate) async fn update_comment_vote_counts(pool: &PgPool, comment_id: i64) -> AppResult<()> {
    sqlx::query(
        r#"
        UPDATE post_reply
        SET
            score      = COALESCE(sub.new_score, 0),
            up_votes   = COALESCE(sub.new_up, 0),
            down_votes = COALESCE(sub.new_down, 0),
            ranking    = COALESCE(sub.new_score, 0)::double precision
                         + (COALESCE(sub.new_up, 0) - COALESCE(sub.new_down, 0))::double precision * 0.1
        FROM (
            SELECT
                SUM(value)                                    AS new_score,
                SUM(CASE WHEN value = 1  THEN 1 ELSE 0 END)  AS new_up,
                SUM(CASE WHEN value = -1 THEN 1 ELSE 0 END)  AS new_down
            FROM post_reply_vote
            WHERE post_reply_id = $1
        ) sub
        WHERE post_reply.id = $1
        "#,
    )
    .bind(comment_id)
    .execute(pool)
    .await?;

    Ok(())
}

/// Upsert a comment vote, handle toggle semantics, and return (final_score, user_vote).
async fn upsert_comment_vote(
    pool: &PgPool,
    user_id: i64,
    comment_id: i64,
    value: i32,
) -> AppResult<(i32, i32)> {
    let existing: Option<(i32,)> = sqlx::query_as(
        "SELECT value FROM post_reply_vote WHERE user_id = $1 AND post_reply_id = $2",
    )
    .bind(user_id)
    .bind(comment_id)
    .fetch_optional(pool)
    .await?;

    let effective_value = if value == 0 {
        // Reversal — same rule as a post vote: withdraw, no-op without one.
        if existing.is_some() {
            sqlx::query("DELETE FROM post_reply_vote WHERE user_id = $1 AND post_reply_id = $2")
                .bind(user_id)
                .bind(comment_id)
                .execute(pool)
                .await?;
        }
        0
    } else {
        match existing {
            Some((old,)) if old == value => {
                sqlx::query(
                    "DELETE FROM post_reply_vote WHERE user_id = $1 AND post_reply_id = $2",
                )
                .bind(user_id)
                .bind(comment_id)
                .execute(pool)
                .await?;
                0
            }
            Some(_) => {
                sqlx::query(
                "UPDATE post_reply_vote SET value = $1 WHERE user_id = $2 AND post_reply_id = $3",
            )
            .bind(value)
            .bind(user_id)
            .bind(comment_id)
            .execute(pool)
            .await?;
                value
            }
            None => {
                sqlx::query(
                    r#"
                INSERT INTO post_reply_vote (user_id, post_reply_id, value)
                VALUES ($1, $2, $3)
                ON CONFLICT (user_id, post_reply_id) DO UPDATE SET value = $3
                "#,
                )
                .bind(user_id)
                .bind(comment_id)
                .bind(value)
                .execute(pool)
                .await?;
                value
            }
        }
    };

    update_comment_vote_counts(pool, comment_id).await?;

    let row: Option<(i32,)> = sqlx::query_as("SELECT score FROM post_reply WHERE id = $1")
        .bind(comment_id)
        .fetch_optional(pool)
        .await?;

    let score = row.map(|r| r.0).unwrap_or(0);
    Ok((score, effective_value))
}

// ──────────────────────── Public route handlers ────────────────────────────

/// POST /api/votes/post — Vote on a post.
///
/// (The route is nested at `/votes` in `main.rs:355`; the doc comment said
/// `/api/vote/post`, and following it is how a fixture of mine got a 405.)
///
/// Requires authentication. Validates vote value, checks community downvote
/// policy, enforces a daily quota, then upserts with toggle semantics.
pub async fn vote_post(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<PostVoteRequest>,
) -> AppResult<Json<VoteResponse>> {
    validate_vote_value(req.value)?;

    // Fetch the post to get its community for downvote checks
    let post: (i64, Option<i64>) =
        sqlx::query_as("SELECT id, community_id FROM post WHERE id = $1")
            .bind(req.post_id)
            .fetch_optional(&pool)
            .await?
            .ok_or_else(|| AppError::NotFound("Post not found".into()))?;

    // `can_upvote` / `can_downvote` first (`app/utils.py:2132`, `:2176`): a
    // muted, banned or bot account, or one banned from this community, is
    // refused before the community's downvote policy is even consulted.
    //
    // Upstream refuses silently — `app/shared/post.py:37-41` returns the
    // unchanged voting-buttons partial, and the API door
    // (`app/api/alpha/utils/post.py:1711`) returns the post as it stands. So the
    // status is 200 and nothing is written; the body carries the *current*
    // score and the caller's *current* vote, not the requested one, because a
    // client that reads back its own request would show a vote that does not
    // exist.
    if vote_refused(&pool, auth.user_id, post.1).await? {
        let (score, user_vote) = current_post_vote(&pool, auth.user_id, req.post_id).await?;
        return Ok(Json(VoteResponse { score, user_vote }));
    }

    // If downvoting, enforce community policy
    if req.value == -1 {
        if let Some(comm_id) = post.1 {
            check_downvote_allowed(&pool, auth.user_id, comm_id).await?;
        }
    }

    // Enforce daily vote quota
    check_vote_quota(&pool, auth.user_id).await?;

    // Upsert and recalculate
    let (score, user_vote) = upsert_post_vote(&pool, auth.user_id, req.post_id, req.value).await?;

    // ── ActivityPub: propagate the vote as a Like/Undo-Like activity ──
    crate::activitypub::enqueue_post_vote(&pool, auth.user_id, req.post_id, req.value).await?;

    Ok(Json(VoteResponse { score, user_vote }))
}

/// POST /api/votes/comment — Vote on a comment (post_reply). Same nesting.
///
/// Requires authentication. Same validation and toggle semantics as post voting.
pub async fn vote_comment(
    auth: AuthUser,
    State(pool): State<PgPool>,
    Json(req): Json<CommentVoteRequest>,
) -> AppResult<Json<VoteResponse>> {
    validate_vote_value(req.value)?;

    // Fetch the comment to get its community for downvote checks
    let comment: (i64, Option<i64>) =
        sqlx::query_as("SELECT id, community_id FROM post_reply WHERE id = $1")
            .bind(req.comment_id)
            .fetch_optional(&pool)
            .await?
            .ok_or_else(|| AppError::NotFound("Comment not found".into()))?;

    // Same guard as the post door, same reason (`app/shared/reply.py:22-25`,
    // `app/utils.py:2132`/`:2176`).
    if vote_refused(&pool, auth.user_id, comment.1).await? {
        let (score, user_vote) = current_comment_vote(&pool, auth.user_id, req.comment_id).await?;
        return Ok(Json(VoteResponse { score, user_vote }));
    }

    // If downvoting, enforce community policy
    if req.value == -1 {
        if let Some(comm_id) = comment.1 {
            check_downvote_allowed(&pool, auth.user_id, comm_id).await?;
        }
    }

    // Enforce daily vote quota
    check_vote_quota(&pool, auth.user_id).await?;

    let (score, user_vote) =
        upsert_comment_vote(&pool, auth.user_id, req.comment_id, req.value).await?;

    // ── ActivityPub: propagate the vote as a Like/Undo-Like activity ──
    crate::activitypub::enqueue_comment_vote(&pool, auth.user_id, req.comment_id, req.value)
        .await?;

    Ok(Json(VoteResponse { score, user_vote }))
}

/// GET /api/votes/post/:id — Retrieve aggregate vote counts for a post.
pub async fn get_post_votes(
    State(pool): State<PgPool>,
    Path(post_id): Path<i64>,
) -> AppResult<Json<VoteCountResponse>> {
    let row: Option<(i32, i32, i32)> = sqlx::query_as(
        r#"
        SELECT
            COALESCE(up_votes, 0)   AS up_votes,
            COALESCE(down_votes, 0) AS down_votes,
            COALESCE(score, 0)      AS score
        FROM post
        WHERE id = $1
        "#,
    )
    .bind(post_id)
    .fetch_optional(&pool)
    .await?;

    let (up_votes, down_votes, score) =
        row.ok_or_else(|| AppError::NotFound("Post not found".into()))?;

    Ok(Json(VoteCountResponse {
        up_votes,
        down_votes,
        score,
    }))
}

/// GET /api/votes/comment/:id — Retrieve aggregate vote counts for a comment.
pub async fn get_comment_votes(
    State(pool): State<PgPool>,
    Path(comment_id): Path<i64>,
) -> AppResult<Json<VoteCountResponse>> {
    let row: Option<(i32, i32, i32)> = sqlx::query_as(
        r#"
        SELECT
            COALESCE(up_votes, 0)   AS up_votes,
            COALESCE(down_votes, 0) AS down_votes,
            COALESCE(score, 0)      AS score
        FROM post_reply
        WHERE id = $1
        "#,
    )
    .bind(comment_id)
    .fetch_optional(&pool)
    .await?;

    let (up_votes, down_votes, score) =
        row.ok_or_else(|| AppError::NotFound("Comment not found".into()))?;

    Ok(Json(VoteCountResponse {
        up_votes,
        down_votes,
        score,
    }))
}

// ────────────────────────────── Tests ──────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_vote_value_valid() {
        assert!(validate_vote_value(1).is_ok());
        assert!(validate_vote_value(-1).is_ok());
    }

    #[test]
    fn test_validate_vote_value_invalid() {
        assert!(validate_vote_value(2).is_err());
        assert!(validate_vote_value(-2).is_err());
        assert!(validate_vote_value(100).is_err());
    }

    /// 0 is upstream's reversal (`vote_direction == 'reversal'`): the API sends
    /// 0 to withdraw the caller's vote (`app/api/alpha/utils/post.py:1503`), so
    /// it is a valid request value and was a 400 until G10.
    #[test]
    fn zero_is_a_reversal_and_is_accepted() {
        assert!(validate_vote_value(0).is_ok());
    }

    #[test]
    fn test_vote_request_deserialize() {
        let json = r#"{"post_id": 42, "value": 1}"#;
        let req: PostVoteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.post_id, 42);
        assert_eq!(req.value, 1);
    }

    #[test]
    fn test_comment_vote_request_deserialize() {
        let json = r#"{"comment_id": 99, "value": -1}"#;
        let req: CommentVoteRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.comment_id, 99);
        assert_eq!(req.value, -1);
    }

    #[test]
    fn test_vote_response_serialize() {
        let resp = VoteResponse {
            score: 10,
            user_vote: 1,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"score\":10"));
        assert!(json.contains("\"user_vote\":1"));
    }

    #[test]
    fn test_vote_count_response_serialize() {
        let resp = VoteCountResponse {
            up_votes: 25,
            down_votes: 5,
            score: 20,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"up_votes\":25"));
        assert!(json.contains("\"down_votes\":5"));
        assert!(json.contains("\"score\":20"));
    }
}
