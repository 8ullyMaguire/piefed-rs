use axum::{
    extract::{Path, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

#[derive(Debug, Deserialize)]
pub struct CreatePollRequest {
    pub post_id: i64,
    pub choices: Vec<String>,
    pub end_poll: DateTime<Utc>,
    pub mode: Option<String>, // "single" (default) or "multiple"
}

#[derive(Debug, Deserialize)]
pub struct VoteRequest {
    pub poll_choice_ids: Vec<i64>,
}

#[derive(Debug, Serialize)]
pub struct PollResponse {
    pub post_id: i64,
    pub end_poll: Option<DateTime<Utc>>,
    pub mode: String,
    pub choices: Vec<PollChoiceResponse>,
    pub total_votes: i64,
}

#[derive(Debug, Serialize)]
pub struct PollChoiceResponse {
    pub id: i64,
    pub body: String,
    pub vote_count: i64,
    pub percentage: f64,
}

#[derive(Debug, sqlx::FromRow)]
struct PollChoiceRow {
    id: i64,
    body: String,
    vote_count: i64,
}

/// POST /api/polls — Create a poll attached to a post.
pub async fn create(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<CreatePollRequest>,
) -> AppResult<Json<PollResponse>> {
    if req.choices.len() < 2 {
        return Err(AppError::Validation(
            "A poll must have at least 2 choices".into(),
        ));
    }
    if req.choices.len() > 20 {
        return Err(AppError::Validation(
            "A poll can have at most 20 choices".into(),
        ));
    }

    let mode = req.mode.as_deref().unwrap_or("single");
    if mode != "single" && mode != "multiple" {
        return Err(AppError::Validation(
            "mode must be \"single\" or \"multiple\"".into(),
        ));
    }

    // Verify the post exists and the user owns it
    let post_user_id: Option<i64> = sqlx::query_scalar("SELECT user_id FROM post WHERE id = $1")
        .bind(req.post_id)
        .fetch_optional(&pool)
        .await?;

    match post_user_id {
        Some(owner_id) if owner_id == auth.user_id => {}
        Some(_) => return Err(AppError::Forbidden("Forbidden".to_string())),
        None => return Err(AppError::BadRequest("Post not found".to_string())),
    }

    // Verify no poll already exists for this post
    let existing: Option<i64> = sqlx::query_scalar("SELECT post_id FROM poll WHERE post_id = $1")
        .bind(req.post_id)
        .fetch_optional(&pool)
        .await?;

    if existing.is_some() {
        return Err(AppError::Conflict(
            "Poll already exists for this post".into(),
        ));
    }

    // Create poll
    sqlx::query("INSERT INTO poll (post_id, end_poll, mode) VALUES ($1, $2, $3)")
        .bind(req.post_id)
        .bind(req.end_poll)
        .bind(mode)
        .execute(&pool)
        .await?;

    // Create choices
    let mut choices = Vec::new();
    for choice_text in &req.choices {
        let row = sqlx::query_as::<_, PollChoiceRow>(
            // `vote_count` is INTEGER (INT4) in the schema and the API's shape is i64 (INT8):
            // without the cast sqlx refuses the row with `ColumnDecode ... INT4`, which surfaced
            // as `500 {"error":"Database error"}` on every poll creation. Cast here rather than
            // changing the column or the public shape.
            "INSERT INTO poll_choice (post_id, body, vote_count) VALUES ($1, $2, 0) \
             RETURNING id, body, vote_count::bigint AS vote_count",
        )
        .bind(req.post_id)
        .bind(choice_text)
        .fetch_one(&pool)
        .await?;
        choices.push(PollChoiceResponse {
            id: row.id,
            body: row.body,
            vote_count: row.vote_count,
            percentage: 0.0,
        });
    }

    Ok(Json(PollResponse {
        post_id: req.post_id,
        end_poll: Some(req.end_poll),
        mode: mode.to_string(),
        choices,
        total_votes: 0,
    }))
}

/// POST /api/polls/vote — Vote on a poll.
/// Cast one or more votes, and return the `post_id` of the poll they belong to.
///
/// Extracted from the handler below so the alpha API route can share it: that
/// route was written against `poll_option` and `poll_vote`, tables this schema
/// has never had (pyfedi calls them `poll_choice` and `poll_choice_vote`), so
/// every call to it failed against the real database while the port's own
/// `/api/polls` voting worked. Two implementations of one rule is how they
/// drift; there is now one.
///
/// `replace = false` appends to the reader's existing choices, which is what an
/// upstream single-choice-per-call request means for a `multiple` poll
/// (`app/api/alpha/utils/post.py:1949`). A `single` poll always replaces: it
/// cannot hold two votes from one reader.
pub async fn cast_votes(
    pool: &PgPool,
    user_id: i64,
    choice_ids: &[i64],
    replace: bool,
) -> AppResult<i64> {
    if choice_ids.is_empty() {
        return Err(AppError::Validation(
            "At least one choice must be selected".into(),
        ));
    }

    // Look up which poll these choices belong to
    let post_id: i64 = sqlx::query_scalar("SELECT post_id FROM poll_choice WHERE id = $1")
        .bind(choice_ids[0])
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Poll choice not found".into()))?;

    // Verify all choices belong to the same poll
    for &choice_id in &choice_ids[1..] {
        let cid: Option<i64> = sqlx::query_scalar("SELECT post_id FROM poll_choice WHERE id = $1")
            .bind(choice_id)
            .fetch_optional(pool)
            .await?;
        if cid != Some(post_id) {
            return Err(AppError::Validation(
                "All choices must belong to the same poll".into(),
            ));
        }
    }

    // Get poll info
    let poll_info: (Option<DateTime<Utc>>, String) =
        sqlx::query_as("SELECT end_poll, mode FROM poll WHERE post_id = $1")
            .bind(post_id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| AppError::NotFound("Poll not found".into()))?;

    let (end_poll, mode) = poll_info;

    // Check expiry
    if let Some(end) = end_poll {
        if Utc::now() > end {
            return Err(AppError::BadRequest("This poll has expired".into()));
        }
    }

    // Validate mode
    if mode == "single" && choice_ids.len() > 1 {
        return Err(AppError::Validation(
            "This poll only allows a single choice".into(),
        ));
    }

    // Replace rather than append when asked to, and always for a single-choice
    // poll, which cannot hold two votes from one reader.
    let replace = replace || mode == "single";
    if replace {
        sqlx::query(
            "DELETE FROM poll_choice_vote WHERE user_id = $1 AND poll_choice_id IN (SELECT id FROM poll_choice WHERE post_id = $2)",
        )
        .bind(user_id)
        .bind(post_id)
        .execute(pool)
        .await?;
    }

    // Insert new votes
    for &choice_id in choice_ids {
        sqlx::query(
            "INSERT INTO poll_choice_vote (poll_choice_id, user_id) VALUES ($1, $2)
             ON CONFLICT (poll_choice_id, user_id) DO NOTHING",
        )
        .bind(choice_id)
        .bind(user_id)
        .execute(pool)
        .await?;
    }

    // Update vote counts on poll_choice
    sqlx::query(
        "UPDATE poll_choice SET vote_count = (SELECT COUNT(*) FROM poll_choice_vote WHERE poll_choice_id = poll_choice.id) WHERE post_id = $1",
    )
    .bind(post_id)
    .execute(pool)
    .await?;

    // Update latest_vote timestamp on poll
    sqlx::query("UPDATE poll SET latest_vote = NOW() WHERE post_id = $1")
        .bind(post_id)
        .execute(pool)
        .await?;

    Ok(post_id)
}

pub async fn vote(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<VoteRequest>,
) -> AppResult<Json<PollResponse>> {
    // The batch endpoint replaces: it carries the reader's whole selection.
    let post_id = cast_votes(&pool, auth.user_id, &req.poll_choice_ids, true).await?;
    get_poll_results_inner(&pool, post_id).await
}

/// GET /api/polls/:post_id — Get poll results.
pub async fn get_poll_results(
    State(pool): State<PgPool>,
    Path(post_id): Path<i64>,
) -> AppResult<Json<PollResponse>> {
    get_poll_results_inner(&pool, post_id).await
}

async fn get_poll_results_inner(pool: &PgPool, post_id: i64) -> AppResult<Json<PollResponse>> {
    let poll_info: (Option<DateTime<Utc>>, String) =
        sqlx::query_as("SELECT end_poll, mode FROM poll WHERE post_id = $1")
            .bind(post_id)
            .fetch_optional(pool)
            .await?
            .ok_or_else(|| AppError::NotFound("Poll not found".into()))?;

    let (end_poll, mode) = poll_info;

    let choices_raw = sqlx::query_as::<_, PollChoiceRow>(
        "SELECT id, body, vote_count::bigint AS vote_count FROM poll_choice WHERE post_id = $1 ORDER BY id",
    )
    .bind(post_id)
    .fetch_all(pool)
    .await?;

    let total_votes: i64 = choices_raw.iter().map(|c| c.vote_count).sum();

    let choices = choices_raw
        .into_iter()
        .map(|c| PollChoiceResponse {
            id: c.id,
            body: c.body,
            vote_count: c.vote_count,
            percentage: if total_votes > 0 {
                (c.vote_count as f64 / total_votes as f64) * 100.0
            } else {
                0.0
            },
        })
        .collect();

    Ok(Json(PollResponse {
        post_id,
        end_poll,
        mode,
        choices,
        total_votes,
    }))
}
