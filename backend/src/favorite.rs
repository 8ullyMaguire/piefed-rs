use axum::{
    extract::{Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::HashMap;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

#[derive(Debug, Deserialize)]
pub struct ToggleFavoriteRequest {
    pub target_type: String, // "post" or "comment"
    pub target_id: i64,
}

#[derive(Debug, Serialize)]
pub struct ToggleFavoriteResponse {
    pub favorited: bool,
}

#[derive(Debug, Serialize)]
pub struct FavoriteItem {
    pub id: i64,
    pub target_type: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct FavoriteListResponse {
    pub items: Vec<FavoriteItem>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

/// POST /api/favorites — Toggle a bookmark/favorite on a post or comment.
pub async fn toggle_favorite(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<ToggleFavoriteRequest>,
) -> AppResult<Json<ToggleFavoriteResponse>> {
    if req.target_type != "post" && req.target_type != "comment" {
        return Err(AppError::Validation(
            "target_type must be \"post\" or \"comment\"".into(),
        ));
    }

    match req.target_type.as_str() {
        "post" => {
            // Check the post exists
            let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM post WHERE id = $1")
                .bind(req.target_id)
                .fetch_optional(&pool)
                .await?;
            if exists.is_none() {
                return Err(AppError::NotFound("Post not found".into()));
            }

            let already: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM post_bookmark WHERE user_id = $1 AND post_id = $2)",
            )
            .bind(auth.user_id)
            .bind(req.target_id)
            .fetch_one(&pool)
            .await?;

            if already {
                sqlx::query("DELETE FROM post_bookmark WHERE user_id = $1 AND post_id = $2")
                    .bind(auth.user_id)
                    .bind(req.target_id)
                    .execute(&pool)
                    .await?;
                Ok(Json(ToggleFavoriteResponse { favorited: false }))
            } else {
                sqlx::query("INSERT INTO post_bookmark (user_id, post_id) VALUES ($1, $2)")
                    .bind(auth.user_id)
                    .bind(req.target_id)
                    .execute(&pool)
                    .await?;
                Ok(Json(ToggleFavoriteResponse { favorited: true }))
            }
        }
        "comment" => {
            let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM post_reply WHERE id = $1")
                .bind(req.target_id)
                .fetch_optional(&pool)
                .await?;
            if exists.is_none() {
                return Err(AppError::NotFound("Comment not found".into()));
            }

            let already: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM post_reply_bookmark WHERE user_id = $1 AND post_reply_id = $2)",
            )
            .bind(auth.user_id)
            .bind(req.target_id)
            .fetch_one(&pool)
            .await?;

            if already {
                sqlx::query(
                    "DELETE FROM post_reply_bookmark WHERE user_id = $1 AND post_reply_id = $2",
                )
                .bind(auth.user_id)
                .bind(req.target_id)
                .execute(&pool)
                .await?;
                Ok(Json(ToggleFavoriteResponse { favorited: false }))
            } else {
                sqlx::query(
                    "INSERT INTO post_reply_bookmark (user_id, post_reply_id) VALUES ($1, $2)",
                )
                .bind(auth.user_id)
                .bind(req.target_id)
                .execute(&pool)
                .await?;
                Ok(Json(ToggleFavoriteResponse { favorited: true }))
            }
        }
        _ => unreachable!(),
    }
}

/// GET /api/favorites — List the authenticated user's bookmarks.
pub async fn list_favorites(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Query(params): Query<HashMap<String, String>>,
) -> AppResult<Json<FavoriteListResponse>> {
    let target_type = params.get("type").map(|s| s.as_str()).unwrap_or("post");
    let page: i64 = params
        .get("page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1)
        .max(1);
    let per_page: i64 = params
        .get("per_page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(25)
        .min(100);
    let offset = (page - 1) * per_page;

    match target_type {
        "post" => {
            let total: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM post_bookmark WHERE user_id = $1")
                    .bind(auth.user_id)
                    .fetch_one(&pool)
                    .await?;

            let rows: Vec<(i64, DateTime<Utc>)> = sqlx::query_as(
                "SELECT post_id, created_at FROM post_bookmark WHERE user_id = $1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
            )
            .bind(auth.user_id)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&pool)
            .await?;

            let items = rows
                .into_iter()
                .map(|(id, created_at)| FavoriteItem {
                    id,
                    target_type: "post".to_string(),
                    created_at,
                })
                .collect();

            Ok(Json(FavoriteListResponse {
                items,
                total,
                page,
                per_page,
            }))
        }
        "comment" => {
            let total: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM post_reply_bookmark WHERE user_id = $1")
                    .bind(auth.user_id)
                    .fetch_one(&pool)
                    .await?;

            let rows: Vec<(i64, DateTime<Utc>)> = sqlx::query_as(
                "SELECT post_reply_id, created_at FROM post_reply_bookmark WHERE user_id = $1 ORDER BY created_at DESC LIMIT $2 OFFSET $3",
            )
            .bind(auth.user_id)
            .bind(per_page)
            .bind(offset)
            .fetch_all(&pool)
            .await?;

            let items = rows
                .into_iter()
                .map(|(id, created_at)| FavoriteItem {
                    id,
                    target_type: "comment".to_string(),
                    created_at,
                })
                .collect();

            Ok(Json(FavoriteListResponse {
                items,
                total,
                page,
                per_page,
            }))
        }
        _ => Err(AppError::Validation(
            "type must be \"post\" or \"comment\"".into(),
        )),
    }
}
