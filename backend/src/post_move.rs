use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use sqlx::PgPool;

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request type
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct MovePostRequest {
    /// The community to move the post into
    pub target_community_id: i64,
}

// ---------------------------------------------------------------------------
// Helper: check moderator status (role >= 2 means mod or owner)
// ---------------------------------------------------------------------------

async fn require_community_mod(pool: &PgPool, user_id: i64, community_id: i64) -> AppResult<()> {
    // The crate's one moderator check. It reads the same `role >= 2` member row AND the
    // community's owner, a branch this copy lacked: an owner whose row is missing was
    // refused here while every other surface admitted them.
    if crate::community::is_community_mod(pool, user_id, community_id).await? {
        Ok(())
    } else {
        Err(AppError::Forbidden("Forbidden".to_string()))
    }
}

// ---------------------------------------------------------------------------
// POST /api/posts/:id/move — Move a post to another community
// ---------------------------------------------------------------------------

pub async fn move_post(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(post_id): Path<i64>,
    Json(req): Json<MovePostRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // 1. Fetch the post to find its current community
    let post = sqlx::query_as::<_, (i64, i64, String)>(
        r#"
        SELECT id, community_id, title
        FROM post
        WHERE id = $1 AND deleted = FALSE
        "#,
    )
    .bind(post_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Post {} not found", post_id)))?;

    let post_id_fetched = post.0;
    let source_community_id = post.1;
    let _title = post.2;

    // 2. Validate target community exists and is different
    let target_exists =
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM community WHERE id = $1)")
            .bind(req.target_community_id)
            .fetch_one(&pool)
            .await?;

    if !target_exists {
        return Err(AppError::NotFound(format!(
            "Target community {} not found",
            req.target_community_id
        )));
    }

    if source_community_id == req.target_community_id {
        return Err(AppError::BadRequest(
            "Post is already in the target community".into(),
        ));
    }

    // 3. Require moderator of BOTH source and target communities.
    //
    // This is the LOCAL rule and it differs from upstream's inbound one on purpose: a
    // self-service move is authorised by the standing the mover holds now, while an inbound
    // `Move` was already authorised by the origin instance (and is often the post's own
    // author, who needs no standing at all). Both doors share the effect below; only the
    // permission rules differ, and each says why.
    require_community_mod(&pool, auth.user_id, source_community_id).await?;
    require_community_mod(&pool, auth.user_id, req.target_community_id).await?;

    // 4. The effect, shared with the inbound `Move` door (`activitypub::handle_move`).
    crate::post::move_post_to_community(
        &pool,
        post_id_fetched,
        source_community_id,
        req.target_community_id,
        auth.user_id,
        false,
    )
    .await?;

    Ok(Json(serde_json::json!({
        "success": true,
        "message": format!("Post {} moved to community {}", post_id_fetched, req.target_community_id)
    })))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_move_request_deserialize() {
        let json = r#"{"target_community_id": 42}"#;
        let req: MovePostRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.target_community_id, 42);
    }

    #[test]
    fn test_move_request_missing_field() {
        let json = r#"{}"#;
        let result = serde_json::from_str::<MovePostRequest>(json);
        assert!(result.is_err());
    }
}
