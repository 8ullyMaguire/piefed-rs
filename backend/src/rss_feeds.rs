//! Community RSS feed configuration, and the admin trigger for a check.
//!
//! pyfedi manages these through server-rendered forms
//! (`app/community/routes.py::community_rss_feed_edit`); this is the JSON
//! equivalent, for community moderators, plus `POST /api/admin/rss/run` which
//! runs the ingestion pass on demand. The pass itself lives in `rss_ingest`.

use axum::{
    extract::{Path, Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::community_settings::require_community_mod;
use crate::error::{AppError, AppResult};
use crate::rss_ingest::{self, IngestSummary};

/// Upstream's form defaults a new feed to an hourly check.
const DEFAULT_CHECK_FREQUENCY_MINUTES: i32 = 60;

/// A check frequency below this is a way to get a community blocked by whatever
/// the feed's host thinks of abusive crawlers, and nobody wants faster than
/// this from a feed that changes a few times a day.
const MIN_CHECK_FREQUENCY_MINUTES: i32 = 5;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct FeedResponse {
    pub id: i64,
    pub community_id: i64,
    pub title: Option<String>,
    pub url: Option<String>,
    pub check_frequency: Option<i32>,
    pub flair_id: Option<i64>,
    pub next_check: DateTime<Utc>,
    pub last_error: Option<DateTime<Utc>>,
    pub error_count: i32,
}

#[derive(Debug, Deserialize)]
pub struct FeedRequest {
    pub title: String,
    pub url: String,
    pub check_frequency: Option<i32>,
    pub flair_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct RunParams {
    pub limit: Option<i64>,
    /// Run only this feed. The ticker always sweeps everything; this is for
    /// "pull this one now".
    pub feed_id: Option<i64>,
}

// ---------------------------------------------------------------------------
// GET /api/communities/:id/rss-feeds
// ---------------------------------------------------------------------------

pub async fn list_feeds(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(community_id): Path<i64>,
) -> AppResult<Json<Vec<FeedResponse>>> {
    require_community_mod(&pool, auth.user_id, community_id).await?;
    let feeds = sqlx::query_as::<_, FeedResponse>(
        r#"
        SELECT id, community_id, title, url, check_frequency, flair_id,
               next_check, last_error, error_count
        FROM rss_feed
        WHERE community_id = $1
        ORDER BY title
        "#,
    )
    .bind(community_id)
    .fetch_all(&pool)
    .await?;
    Ok(Json(feeds))
}

// ---------------------------------------------------------------------------
// POST /api/communities/:id/rss-feeds
// ---------------------------------------------------------------------------

pub async fn create_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(community_id): Path<i64>,
    Json(req): Json<FeedRequest>,
) -> AppResult<Json<FeedResponse>> {
    require_community_mod(&pool, auth.user_id, community_id).await?;
    validate_feed_request(&pool, community_id, &req).await?;

    let feed = sqlx::query_as::<_, FeedResponse>(
        r#"
        INSERT INTO rss_feed
            (community_id, title, url, check_frequency, flair_id, next_check, error_count)
        VALUES ($1, $2, $3, $4, $5, NOW(), 0)
        RETURNING id, community_id, title, url, check_frequency, flair_id,
                  next_check, last_error, error_count
        "#,
    )
    .bind(community_id)
    .bind(req.title.trim())
    .bind(req.url.trim())
    .bind(
        req.check_frequency
            .unwrap_or(DEFAULT_CHECK_FREQUENCY_MINUTES),
    )
    .bind(req.flair_id)
    .fetch_one(&pool)
    .await?;

    Ok(Json(feed))
}

// ---------------------------------------------------------------------------
// PUT /api/communities/:id/rss-feeds/:feed_id
// ---------------------------------------------------------------------------

pub async fn update_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((community_id, feed_id)): Path<(i64, i64)>,
    Json(req): Json<FeedRequest>,
) -> AppResult<Json<FeedResponse>> {
    require_community_mod(&pool, auth.user_id, community_id).await?;
    validate_feed_request(&pool, community_id, &req).await?;

    // Upstream resets `error_count` on every edit — "to make it possible to
    // revive a previously-broken feed". A feed that has hit the 30-error
    // ceiling is otherwise unreachable, since the sweep skips it forever.
    let feed = sqlx::query_as::<_, FeedResponse>(
        r#"
        UPDATE rss_feed
        SET title = $3,
            url = $4,
            check_frequency = $5,
            flair_id = $6,
            error_count = 0,
            last_error = NULL,
            next_check = NOW()
        WHERE id = $2 AND community_id = $1
        RETURNING id, community_id, title, url, check_frequency, flair_id,
                  next_check, last_error, error_count
        "#,
    )
    .bind(community_id)
    .bind(feed_id)
    .bind(req.title.trim())
    .bind(req.url.trim())
    .bind(
        req.check_frequency
            .unwrap_or(DEFAULT_CHECK_FREQUENCY_MINUTES),
    )
    .bind(req.flair_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("Feed not found".into()))?;

    Ok(Json(feed))
}

// ---------------------------------------------------------------------------
// DELETE /api/communities/:id/rss-feeds/:feed_id
// ---------------------------------------------------------------------------

pub async fn delete_feed(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path((community_id, feed_id)): Path<(i64, i64)>,
) -> AppResult<Json<serde_json::Value>> {
    require_community_mod(&pool, auth.user_id, community_id).await?;
    let result = sqlx::query("DELETE FROM rss_feed WHERE id = $1 AND community_id = $2")
        .bind(feed_id)
        .bind(community_id)
        .execute(&pool)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound("Feed not found".into()));
    }
    Ok(Json(serde_json::json!({ "success": true })))
}

// ---------------------------------------------------------------------------
// POST /api/admin/rss/run
// ---------------------------------------------------------------------------

pub async fn run_now(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(params): Query<RunParams>,
) -> AppResult<Json<IngestSummary>> {
    crate::admin::require_admin(&pool, auth.user_id).await?;
    // Bounded so an admin click cannot hold the request open over a backlog of
    // hundreds of feeds; the sweep runs again for the rest.
    let limit = params.limit.unwrap_or(25).clamp(1, 200);
    Ok(Json(
        rss_ingest::process_due_feeds(&pool, limit, params.feed_id).await?,
    ))
}

// ---------------------------------------------------------------------------

async fn validate_feed_request(
    pool: &PgPool,
    community_id: i64,
    req: &FeedRequest,
) -> AppResult<()> {
    if req.title.trim().is_empty() {
        return Err(AppError::Validation("Title cannot be empty".into()));
    }
    let url = req.url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(AppError::Validation(
            "Feed URL must start with http:// or https://".into(),
        ));
    }
    if let Some(freq) = req.check_frequency {
        if freq < MIN_CHECK_FREQUENCY_MINUTES {
            return Err(AppError::Validation(format!(
                "check_frequency must be at least {} minutes",
                MIN_CHECK_FREQUENCY_MINUTES
            )));
        }
    }
    // A flair from another community would decorate posts with a label the
    // community cannot see or manage. Upstream only offers the community's own
    // flairs in its form; this is the JSON equivalent of that bound.
    if let Some(flair_id) = req.flair_id {
        let belongs: bool = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM community_flair WHERE id = $1 AND community_id = $2)",
        )
        .bind(flair_id)
        .bind(community_id)
        .fetch_one(pool)
        .await?;
        if !belongs {
            return Err(AppError::Validation(
                "flair_id does not belong to this community".into(),
            ));
        }
    }
    Ok(())
}
