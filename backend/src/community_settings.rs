use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Row type for reading community settings
// ---------------------------------------------------------------------------

#[derive(Debug, FromRow)]
struct CommunitySettingsRow {
    id: i64,
    name: String,
    title: Option<String>,
    description: Option<String>,
    rules: Option<String>,
    content_warning: Option<String>,
    nsfw: Option<bool>,
    nsfl: Option<bool>,
    ai_generated: Option<bool>,
    low_quality: Option<bool>,
    default_layout: Option<String>,
    default_post_type: Option<String>,
    posting_warning: String,
    posting_warning_override: String,
    downvote_accept_mode: Option<String>,
    rss_url: Option<String>,
    can_be_archived: Option<bool>,
    always_translate: Option<bool>,
    post_url_type: Option<String>,
    question_answer: Option<bool>,
    show_popular: Option<bool>,
    show_all: Option<bool>,
    ignore_remote_language: Option<bool>,
    ignore_remote_gen_ai: Option<bool>,
    restricted_to_mods: Option<bool>,
    local_only: Option<bool>,
    private: Option<bool>,
    invitations: Option<bool>,
    new_mods_wanted: Option<bool>,
    searchable: Option<bool>,
    private_mods: Option<bool>,
    un_moderated: Option<bool>,
    subscriptions_count: Option<i32>,
    post_count: Option<i32>,
}

// ---------------------------------------------------------------------------
// Response type
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct CommunitySettingsResponse {
    pub id: i64,
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub rules: Option<String>,
    pub content_warning: Option<String>,
    pub nsfw: bool,
    pub nsfl: bool,
    pub ai_generated: bool,
    pub low_quality: bool,
    pub default_layout: Option<String>,
    pub default_post_type: Option<String>,
    /// The warning a moderator wrote for this community. Text, not a flag:
    /// pyfedi `app/models.py` declares `posting_warning = db.Column(db.String(512))`
    /// and flashes the string on the create-post page.
    pub posting_warning: String,
    /// Shown instead of `posting_warning` when set — pyfedi
    /// `community/routes.py` flashes `posting_warning_override or posting_warning`.
    pub posting_warning_override: String,
    pub downvote_accept_mode: Option<String>,
    pub rss_url: Option<String>,
    pub can_be_archived: bool,
    pub always_translate: bool,
    pub post_url_type: Option<String>,
    pub question_answer: bool,
    pub show_popular: bool,
    pub show_all: bool,
    pub ignore_remote_language: bool,
    pub ignore_remote_gen_ai: bool,
    pub restricted_to_mods: bool,
    pub local_only: bool,
    pub private: bool,
    pub invitations: bool,
    pub new_mods_wanted: bool,
    pub searchable: bool,
    pub private_mods: bool,
    pub un_moderated: bool,
    pub subscriptions_count: i32,
    pub post_count: i32,
}

impl From<CommunitySettingsRow> for CommunitySettingsResponse {
    fn from(r: CommunitySettingsRow) -> Self {
        Self {
            id: r.id,
            name: r.name,
            title: r.title,
            description: r.description,
            rules: r.rules,
            content_warning: r.content_warning,
            nsfw: r.nsfw.unwrap_or(false),
            nsfl: r.nsfl.unwrap_or(false),
            ai_generated: r.ai_generated.unwrap_or(false),
            low_quality: r.low_quality.unwrap_or(false),
            default_layout: r.default_layout,
            default_post_type: r.default_post_type,
            posting_warning: r.posting_warning,
            posting_warning_override: r.posting_warning_override,
            downvote_accept_mode: r.downvote_accept_mode,
            rss_url: r.rss_url,
            can_be_archived: r.can_be_archived.unwrap_or(false),
            always_translate: r.always_translate.unwrap_or(false),
            post_url_type: r.post_url_type,
            question_answer: r.question_answer.unwrap_or(false),
            show_popular: r.show_popular.unwrap_or(true),
            show_all: r.show_all.unwrap_or(false),
            ignore_remote_language: r.ignore_remote_language.unwrap_or(false),
            ignore_remote_gen_ai: r.ignore_remote_gen_ai.unwrap_or(false),
            restricted_to_mods: r.restricted_to_mods.unwrap_or(false),
            local_only: r.local_only.unwrap_or(false),
            private: r.private.unwrap_or(false),
            invitations: r.invitations.unwrap_or(false),
            new_mods_wanted: r.new_mods_wanted.unwrap_or(false),
            searchable: r.searchable.unwrap_or(true),
            private_mods: r.private_mods.unwrap_or(false),
            un_moderated: r.un_moderated.unwrap_or(false),
            subscriptions_count: r.subscriptions_count.unwrap_or(0),
            post_count: r.post_count.unwrap_or(0),
        }
    }
}

// ---------------------------------------------------------------------------
// Request type (all fields optional for partial update)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct UpdateCommunitySettingsRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub rules: Option<String>,
    pub content_warning: Option<String>,
    pub nsfw: Option<bool>,
    pub nsfl: Option<bool>,
    pub ai_generated: Option<bool>,
    pub low_quality: Option<bool>,
    pub default_layout: Option<String>,
    pub default_post_type: Option<String>,
    /// The moderator's warning for this community ('' = none). See
    /// `CommunitySettingsResponse::posting_warning`.
    pub posting_warning: Option<String>,
    /// Replaces `posting_warning` when non-empty.
    pub posting_warning_override: Option<String>,
    pub downvote_accept_mode: Option<String>,
    pub rss_url: Option<String>,
    pub can_be_archived: Option<bool>,
    pub always_translate: Option<bool>,
    pub post_url_type: Option<String>,
    pub question_answer: Option<bool>,
    pub show_popular: Option<bool>,
    pub show_all: Option<bool>,
    pub ignore_remote_language: Option<bool>,
    pub ignore_remote_gen_ai: Option<bool>,
    pub restricted_to_mods: Option<bool>,
    pub local_only: Option<bool>,
    pub private: Option<bool>,
    pub invitations: Option<bool>,
    pub new_mods_wanted: Option<bool>,
    pub searchable: Option<bool>,
    pub private_mods: Option<bool>,
    pub un_moderated: Option<bool>,
}

// ---------------------------------------------------------------------------
// Helper: check moderator status (role >= 2 means mod or owner)
// ---------------------------------------------------------------------------

pub(crate) async fn require_community_mod(
    pool: &PgPool,
    user_id: i64,
    community_id: i64,
) -> AppResult<()> {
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
// GET /api/communities/:id/settings
// ---------------------------------------------------------------------------

pub async fn get_settings(
    State(pool): State<PgPool>,
    Path(community_id): Path<i64>,
) -> AppResult<Json<CommunitySettingsResponse>> {
    let row = sqlx::query_as::<_, CommunitySettingsRow>(
        r#"
        SELECT
            id, name, title, description, rules, content_warning,
            nsfw, nsfl, ai_generated, low_quality,
            default_layout, default_post_type, posting_warning,
            posting_warning_override,
            downvote_accept_mode, rss_url, can_be_archived,
            always_translate, post_url_type, question_answer,
            show_popular, show_all, ignore_remote_language,
            ignore_remote_gen_ai, restricted_to_mods, local_only,
            private, invitations, new_mods_wanted, searchable,
            private_mods, un_moderated,
            subscriptions_count, post_count
        FROM community
        WHERE id = $1
        "#,
    )
    .bind(community_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Community {} not found", community_id)))?;

    Ok(Json(row.into()))
}

// ---------------------------------------------------------------------------
// POST /api/communities/:id/settings — Update settings (mod only)
// ---------------------------------------------------------------------------

pub async fn update_settings(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(community_id): Path<i64>,
    Json(req): Json<UpdateCommunitySettingsRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // Verify the community exists
    let exists =
        sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM community WHERE id = $1)")
            .bind(community_id)
            .fetch_one(&pool)
            .await?;

    if !exists {
        return Err(AppError::NotFound(format!(
            "Community {} not found",
            community_id
        )));
    }

    // Must be a moderator
    require_community_mod(&pool, auth.user_id, community_id).await?;

    // pyfedi validates these in the form (`app/admin/forms.py`):
    //     posting_warning          = StringField(..., [Optional(), Length(min=3, max=512)])
    //     posting_warning_override = StringField(..., [Optional(), Length(min=0, max=512)])
    // `Optional()` skips the other validators when the field is empty, so an
    // empty string is *allowed* and means "clear it" — only a non-empty value
    // has to be 3 characters. Counted in characters, not bytes: the column is
    // VARCHAR(512), which counts characters, so a 400-character warning with
    // accents is fine and must not be rejected here.
    if let Some(warning) = req.posting_warning.as_deref() {
        let len = warning.chars().count();
        if !warning.is_empty() && !(3..=512).contains(&len) {
            return Err(AppError::Validation(
                "posting_warning must be empty or 3-512 characters".to_string(),
            ));
        }
    }
    if let Some(override_text) = req.posting_warning_override.as_deref() {
        if override_text.chars().count() > 512 {
            return Err(AppError::Validation(
                "posting_warning_override must be at most 512 characters".to_string(),
            ));
        }
    }

    // Build dynamic SET clauses for only the fields that were provided.
    // We use COALESCE to keep the existing value when the field is None.
    sqlx::query(
        r#"
        UPDATE community SET
            title                   = COALESCE($2,  title),
            description             = COALESCE($3,  description),
            rules                   = COALESCE($4,  rules),
            content_warning         = COALESCE($5,  content_warning),
            nsfw                    = COALESCE($6,  nsfw),
            nsfl                    = COALESCE($7,  nsfl),
            ai_generated            = COALESCE($8,  ai_generated),
            low_quality             = COALESCE($9,  low_quality),
            default_layout          = COALESCE($10, default_layout),
            default_post_type       = COALESCE($11, default_post_type),
            posting_warning         = COALESCE($12, posting_warning),
            downvote_accept_mode    = COALESCE($13, downvote_accept_mode),
            rss_url                 = COALESCE($14, rss_url),
            can_be_archived         = COALESCE($15, can_be_archived),
            always_translate        = COALESCE($16, always_translate),
            post_url_type           = COALESCE($17, post_url_type),
            question_answer         = COALESCE($18, question_answer),
            show_popular            = COALESCE($19, show_popular),
            show_all                = COALESCE($20, show_all),
            ignore_remote_language  = COALESCE($21, ignore_remote_language),
            ignore_remote_gen_ai    = COALESCE($22, ignore_remote_gen_ai),
            restricted_to_mods      = COALESCE($23, restricted_to_mods),
            local_only              = COALESCE($24, local_only),
            private                 = COALESCE($25, private),
            invitations             = COALESCE($26, invitations),
            new_mods_wanted         = COALESCE($27, new_mods_wanted),
            searchable              = COALESCE($28, searchable),
            private_mods            = COALESCE($29, private_mods),
            un_moderated            = COALESCE($30, un_moderated),
            posting_warning_override = COALESCE($31, posting_warning_override)
        WHERE id = $1
        "#,
    )
    .bind(community_id)
    .bind(&req.title)
    .bind(&req.description)
    .bind(&req.rules)
    .bind(&req.content_warning)
    .bind(req.nsfw)
    .bind(req.nsfl)
    .bind(req.ai_generated)
    .bind(req.low_quality)
    .bind(&req.default_layout)
    .bind(&req.default_post_type)
    .bind(req.posting_warning)
    .bind(&req.downvote_accept_mode)
    .bind(&req.rss_url)
    .bind(req.can_be_archived)
    .bind(req.always_translate)
    .bind(&req.post_url_type)
    .bind(req.question_answer)
    .bind(req.show_popular)
    .bind(req.show_all)
    .bind(req.ignore_remote_language)
    .bind(req.ignore_remote_gen_ai)
    .bind(req.restricted_to_mods)
    .bind(req.local_only)
    .bind(req.private)
    .bind(req.invitations)
    .bind(req.new_mods_wanted)
    .bind(req.searchable)
    .bind(req.private_mods)
    .bind(req.un_moderated)
    .bind(&req.posting_warning_override)
    .execute(&pool)
    .await?;

    Ok(Json(serde_json::json!({
        "success": true,
        "message": "Community settings updated"
    })))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_update_request_deserialize_partial() {
        let json = r#"{"nsfw": true, "private": true}"#;
        let req: UpdateCommunitySettingsRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.nsfw, Some(true));
        assert_eq!(req.private, Some(true));
        assert!(req.title.is_none());
    }

    #[test]
    fn test_settings_response_defaults() {
        let row = CommunitySettingsRow {
            id: 1,
            name: "test".to_string(),
            title: Some("Test".to_string()),
            description: None,
            rules: None,
            content_warning: None,
            nsfw: None,
            nsfl: None,
            ai_generated: None,
            low_quality: None,
            default_layout: None,
            default_post_type: Some("link".to_string()),
            posting_warning: String::new(),
            posting_warning_override: String::new(),
            downvote_accept_mode: Some("anyone".to_string()),
            rss_url: None,
            can_be_archived: None,
            always_translate: None,
            post_url_type: Some("any".to_string()),
            question_answer: None,
            show_popular: None,
            show_all: None,
            ignore_remote_language: None,
            ignore_remote_gen_ai: None,
            restricted_to_mods: None,
            local_only: None,
            private: None,
            invitations: None,
            new_mods_wanted: None,
            searchable: None,
            private_mods: None,
            un_moderated: None,
            subscriptions_count: None,
            post_count: None,
        };
        let resp: CommunitySettingsResponse = row.into();
        assert_eq!(resp.name, "test");
        assert!(resp.nsfw == false);
        assert!(resp.show_popular == true);
        assert!(resp.searchable == true);
    }
}
