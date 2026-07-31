use axum::{extract::{Path, State}, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as JsonValue};
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

#[derive(Debug, Deserialize)]
pub struct ReactionRequest {
    pub target_type: String, // "post" or "comment"
    pub target_id: i64,
    pub emoji: String,
}

#[derive(Debug, Serialize)]
pub struct ReactionResponse {
    pub reactions: JsonValue,
}

/// POST /api/reactions — Add or remove an emoji reaction on a post or comment.
/// Emoji reactions are stored as JSONB on the `post.emoji_reactions` or
/// `post_reply.emoji_reactions` column. The shape is:
///   { "👍": ["user_id_1", "user_id_2"], "❤️": ["user_id_3"] }
pub async fn react(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<ReactionRequest>,
) -> AppResult<Json<ReactionResponse>> {
    if req.target_type != "post" && req.target_type != "comment" {
        return Err(AppError::Validation(
            "target_type must be \"post\" or \"comment\"".into(),
        ));
    }
    if req.emoji.is_empty() {
        return Err(AppError::Validation("emoji must not be empty".into()));
    }

    let user_id_str = auth.user_id.to_string();

    match req.target_type.as_str() {
        "post" => {
            // Fetch current reactions
            let current: Option<JsonValue> =
                sqlx::query_scalar("SELECT emoji_reactions FROM post WHERE id = $1")
                    .bind(req.target_id)
                    .fetch_optional(&pool)
                    .await?
                    .flatten();

            let mut reactions = current.unwrap_or_else(|| json!({}));

            if let Some(users) = reactions.get_mut(&req.emoji) {
                if let Some(arr) = users.as_array_mut() {
                    if let Some(pos) = arr.iter().position(|v| v.as_str() == Some(&user_id_str)) {
                        // Remove reaction
                        arr.remove(pos);
                        if arr.is_empty() {
                            reactions.as_object_mut().unwrap().remove(&req.emoji);
                        }
                    } else {
                        // Add reaction
                        arr.push(json!(user_id_str));
                    }
                }
            } else {
                // New emoji
                reactions
                    .as_object_mut()
                    .unwrap()
                    .insert(req.emoji.clone(), json!([user_id_str]));
            }

            // Write back
            sqlx::query("UPDATE post SET emoji_reactions = $1 WHERE id = $2")
                .bind(&reactions)
                .bind(req.target_id)
                .execute(&pool)
                .await?;

            Ok(Json(ReactionResponse { reactions }))
        }
        "comment" => {
            let current: Option<JsonValue> =
                sqlx::query_scalar("SELECT emoji_reactions FROM post_reply WHERE id = $1")
                    .bind(req.target_id)
                    .fetch_optional(&pool)
                    .await?
                    .flatten();

            let mut reactions = current.unwrap_or_else(|| json!({}));

            if let Some(users) = reactions.get_mut(&req.emoji) {
                if let Some(arr) = users.as_array_mut() {
                    if let Some(pos) = arr.iter().position(|v| v.as_str() == Some(&user_id_str)) {
                        arr.remove(pos);
                        if arr.is_empty() {
                            reactions.as_object_mut().unwrap().remove(&req.emoji);
                        }
                    } else {
                        arr.push(json!(user_id_str));
                    }
                }
            } else {
                reactions
                    .as_object_mut()
                    .unwrap()
                    .insert(req.emoji.clone(), json!([user_id_str]));
            }

            sqlx::query("UPDATE post_reply SET emoji_reactions = $1 WHERE id = $2")
                .bind(&reactions)
                .bind(req.target_id)
                .execute(&pool)
                .await?;

            Ok(Json(ReactionResponse { reactions }))
        }
        _ => unreachable!(),
    }
}

/// GET /api/reactions/:target_type/:id — Get emoji reactions for a post or comment.
pub async fn get_reactions(
    State(pool): State<PgPool>,
    Path((target_type, target_id)): Path<(String, i64)>,
) -> AppResult<Json<ReactionResponse>> {
    if target_type != "post" && target_type != "comment" {
        return Err(AppError::Validation(
            "target_type must be \"post\" or \"comment\"".into(),
        ));
    }

    let reactions = match target_type.as_str() {
        "post" => {
            sqlx::query_scalar::<_, Option<JsonValue>>(
                "SELECT emoji_reactions FROM post WHERE id = $1",
            )
            .bind(target_id)
            .fetch_optional(&pool)
            .await?
            .flatten()
            .unwrap_or_else(|| json!({}))
        }
        "comment" => {
            sqlx::query_scalar::<_, Option<JsonValue>>(
                "SELECT emoji_reactions FROM post_reply WHERE id = $1",
            )
            .bind(target_id)
            .fetch_optional(&pool)
            .await?
            .flatten()
            .unwrap_or_else(|| json!({}))
        }
        _ => unreachable!(),
    };

    Ok(Json(ReactionResponse { reactions }))
}
