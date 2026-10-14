use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};

use crate::auth_middleware::AuthUser;
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Row type for reading user settings
// ---------------------------------------------------------------------------

#[derive(Debug, FromRow)]
struct UserSettingsRow {
    user_id: i64,
    user_name: String,
    hide_nsfw: Option<i32>,
    hide_nsfl: Option<i32>,
    hide_gen_ai: Option<i32>,
    hide_low_quality: Option<bool>,
    hide_read_posts: Option<bool>,
    default_sort: Option<String>,
    default_comment_sort: Option<String>,
    default_filter: Option<String>,
    newsletter: Option<bool>,
    email_unread: Option<bool>,
    theme: Option<String>,
    font: Option<String>,
    interface_language: Option<String>,
    timezone: Option<String>,
    receive_message_mode: Option<String>,
    accept_private_messages: Option<i32>,
    vote_privately: Option<bool>,
    can_send_pm: Option<bool>,
    searchable: Option<bool>,
    indexable: Option<bool>,
    markdown_editor: Option<bool>,
    allow_community_themes: Option<bool>,
    community_keyword_filter: Option<String>,
    reply_collapse_threshold: Option<i32>,
    reply_hide_threshold: Option<i32>,
    feed_auto_follow: Option<bool>,
    feed_auto_leave: Option<bool>,
    ignore_bots: Option<i32>,
    suppress_crossposts: Option<bool>,
    show_subscribed_communities: Option<bool>,
    page_length: Option<i32>,
    additional_css: Option<String>,
    code_style: Option<String>,
    ignore_reposters: Option<i32>,
}

// ---------------------------------------------------------------------------
// Response type
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct UserSettingsResponse {
    pub user_id: i64,
    pub username: String,
    pub hide_nsfw: i32,
    pub hide_nsfl: i32,
    pub hide_gen_ai: i32,
    pub hide_low_quality: bool,
    pub hide_read_posts: bool,
    pub default_sort: Option<String>,
    pub default_comment_sort: Option<String>,
    pub default_filter: Option<String>,
    pub newsletter: bool,
    pub email_unread: bool,
    pub theme: Option<String>,
    pub font: Option<String>,
    pub interface_language: Option<String>,
    pub timezone: Option<String>,
    pub receive_message_mode: Option<String>,
    pub accept_private_messages: Option<i32>,
    pub vote_privately: bool,
    pub can_send_pm: bool,
    pub searchable: bool,
    pub indexable: bool,
    pub markdown_editor: bool,
    pub allow_community_themes: bool,
    pub community_keyword_filter: Option<String>,
    pub reply_collapse_threshold: i32,
    pub reply_hide_threshold: i32,
    pub feed_auto_follow: bool,
    pub feed_auto_leave: bool,
    /// Posts by bots: 0 = Show, 1 = Hide, 2 = Blur, 3 = Transparent
    /// (pyfedi `hide_type_choices`). Not a boolean — Blur and Transparent are
    /// states a boolean cannot express.
    pub ignore_bots: i32,
    pub suppress_crossposts: bool,
    pub show_subscribed_communities: bool,
    pub page_length: i32,
    pub additional_css: Option<String>,
    pub code_style: Option<String>,
    /// Posts by reposters, on the same 0-3 scale as `ignore_bots`.
    pub ignore_reposters: i32,
}

impl From<UserSettingsRow> for UserSettingsResponse {
    fn from(r: UserSettingsRow) -> Self {
        Self {
            user_id: r.user_id,
            username: r.user_name,
            hide_nsfw: r.hide_nsfw.unwrap_or(1),
            hide_nsfl: r.hide_nsfl.unwrap_or(1),
            hide_gen_ai: r.hide_gen_ai.unwrap_or(2),
            hide_low_quality: r.hide_low_quality.unwrap_or(false),
            hide_read_posts: r.hide_read_posts.unwrap_or(false),
            default_sort: r.default_sort,
            default_comment_sort: r.default_comment_sort,
            default_filter: r.default_filter,
            newsletter: r.newsletter.unwrap_or(false),
            email_unread: r.email_unread.unwrap_or(false),
            theme: r.theme,
            font: r.font,
            interface_language: r.interface_language,
            timezone: r.timezone,
            receive_message_mode: r.receive_message_mode,
            accept_private_messages: r.accept_private_messages,
            vote_privately: r.vote_privately.unwrap_or(false),
            can_send_pm: r.can_send_pm.unwrap_or(true),
            searchable: r.searchable.unwrap_or(true),
            indexable: r.indexable.unwrap_or(true),
            markdown_editor: r.markdown_editor.unwrap_or(true),
            allow_community_themes: r.allow_community_themes.unwrap_or(false),
            community_keyword_filter: r.community_keyword_filter,
            reply_collapse_threshold: r.reply_collapse_threshold.unwrap_or(0),
            reply_hide_threshold: r.reply_hide_threshold.unwrap_or(0),
            feed_auto_follow: r.feed_auto_follow.unwrap_or(false),
            feed_auto_leave: r.feed_auto_leave.unwrap_or(false),
            ignore_bots: r.ignore_bots.unwrap_or(0),
            suppress_crossposts: r.suppress_crossposts.unwrap_or(false),
            show_subscribed_communities: r.show_subscribed_communities.unwrap_or(false),
            page_length: r.page_length.unwrap_or(25),
            additional_css: r.additional_css,
            code_style: r.code_style,
            ignore_reposters: r.ignore_reposters.unwrap_or(0),
        }
    }
}

// ---------------------------------------------------------------------------
// Request type (all fields optional for partial update)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct UpdateUserSettingsRequest {
    pub hide_nsfw: Option<i32>,
    pub hide_nsfl: Option<i32>,
    pub hide_gen_ai: Option<i32>,
    pub hide_low_quality: Option<bool>,
    pub hide_read_posts: Option<bool>,
    pub default_sort: Option<String>,
    pub default_comment_sort: Option<String>,
    pub default_filter: Option<String>,
    pub newsletter: Option<bool>,
    pub email_unread: Option<bool>,
    pub theme: Option<String>,
    pub font: Option<String>,
    pub interface_language: Option<String>,
    pub timezone: Option<String>,
    pub receive_message_mode: Option<String>,
    pub accept_private_messages: Option<i32>,
    pub vote_privately: Option<bool>,
    pub can_send_pm: Option<bool>,
    pub searchable: Option<bool>,
    pub indexable: Option<bool>,
    pub markdown_editor: Option<bool>,
    pub allow_community_themes: Option<bool>,
    pub community_keyword_filter: Option<String>,
    pub reply_collapse_threshold: Option<i32>,
    pub reply_hide_threshold: Option<i32>,
    pub feed_auto_follow: Option<bool>,
    pub feed_auto_leave: Option<bool>,
    pub ignore_bots: Option<i32>,
    pub suppress_crossposts: Option<bool>,
    pub show_subscribed_communities: Option<bool>,
    pub page_length: Option<i32>,
    pub additional_css: Option<String>,
    pub code_style: Option<String>,
    pub ignore_reposters: Option<i32>,
}

// ---------------------------------------------------------------------------
// GET /api/users/me/settings — Get current user's settings
// ---------------------------------------------------------------------------

pub async fn get_settings(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<UserSettingsResponse>> {
    let row = sqlx::query_as::<_, UserSettingsRow>(
        r#"
        SELECT
            id                          AS user_id,
            user_name,
            hide_nsfw, hide_nsfl, hide_gen_ai,
            hide_low_quality, hide_read_posts,
            default_sort, default_comment_sort, default_filter,
            newsletter, email_unread,
            theme, font, interface_language, timezone,
            receive_message_mode, accept_private_messages,
            vote_privately, can_send_pm,
            searchable, indexable, markdown_editor,
            allow_community_themes, community_keyword_filter,
            reply_collapse_threshold, reply_hide_threshold,
            feed_auto_follow, feed_auto_leave,
            ignore_bots, ignore_reposters, suppress_crossposts,
            show_subscribed_communities, page_length,
            additional_css, code_style
        FROM "user"
        WHERE id = $1
        "#,
    )
    .bind(auth.user_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("User not found".into()))?;

    Ok(Json(row.into()))
}

// ---------------------------------------------------------------------------
// POST /api/users/me/settings — Update current user's settings
// ---------------------------------------------------------------------------

pub async fn update_settings(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<UpdateUserSettingsRequest>,
) -> AppResult<Json<serde_json::Value>> {
    // COALESCE keeps existing value when field is None (not provided)
    sqlx::query(
        r#"
        UPDATE "user" SET
            hide_nsfw                   = COALESCE($2,   hide_nsfw),
            hide_nsfl                   = COALESCE($3,   hide_nsfl),
            hide_gen_ai                 = COALESCE($4,   hide_gen_ai),
            hide_low_quality            = COALESCE($5,   hide_low_quality),
            hide_read_posts             = COALESCE($6,   hide_read_posts),
            default_sort                = COALESCE($7,   default_sort),
            default_comment_sort        = COALESCE($8,   default_comment_sort),
            default_filter              = COALESCE($9,   default_filter),
            newsletter                  = COALESCE($10,  newsletter),
            email_unread                = COALESCE($11,  email_unread),
            theme                       = COALESCE($12,  theme),
            font                        = COALESCE($13,  font),
            interface_language          = COALESCE($14,  interface_language),
            timezone                    = COALESCE($15,  timezone),
            receive_message_mode        = COALESCE($16,  receive_message_mode),
            accept_private_messages     = COALESCE($17,  accept_private_messages),
            vote_privately              = COALESCE($18,  vote_privately),
            can_send_pm                 = COALESCE($19,  can_send_pm),
            searchable                  = COALESCE($20,  searchable),
            indexable                   = COALESCE($21,  indexable),
            markdown_editor             = COALESCE($22,  markdown_editor),
            allow_community_themes      = COALESCE($23,  allow_community_themes),
            community_keyword_filter    = COALESCE($24,  community_keyword_filter),
            reply_collapse_threshold    = COALESCE($25,  reply_collapse_threshold),
            reply_hide_threshold        = COALESCE($26,  reply_hide_threshold),
            feed_auto_follow            = COALESCE($27,  feed_auto_follow),
            feed_auto_leave             = COALESCE($28,  feed_auto_leave),
            ignore_bots                 = COALESCE($29,  ignore_bots),
            suppress_crossposts         = COALESCE($30,  suppress_crossposts),
            show_subscribed_communities = COALESCE($31,  show_subscribed_communities),
            page_length                 = COALESCE($32,  page_length),
            additional_css              = COALESCE($33,  additional_css),
            code_style                  = COALESCE($34,  code_style),
            ignore_reposters            = COALESCE($35,  ignore_reposters)
        WHERE id = $1
        "#,
    )
    .bind(auth.user_id)
    .bind(req.hide_nsfw)
    .bind(req.hide_nsfl)
    .bind(req.hide_gen_ai)
    .bind(req.hide_low_quality)
    .bind(req.hide_read_posts)
    .bind(&req.default_sort)
    .bind(&req.default_comment_sort)
    .bind(&req.default_filter)
    .bind(req.newsletter)
    .bind(req.email_unread)
    .bind(&req.theme)
    .bind(&req.font)
    .bind(&req.interface_language)
    .bind(&req.timezone)
    .bind(&req.receive_message_mode)
    .bind(&req.accept_private_messages)
    .bind(req.vote_privately)
    .bind(req.can_send_pm)
    .bind(req.searchable)
    .bind(req.indexable)
    .bind(req.markdown_editor)
    .bind(req.allow_community_themes)
    .bind(&req.community_keyword_filter)
    .bind(req.reply_collapse_threshold)
    .bind(req.reply_hide_threshold)
    .bind(req.feed_auto_follow)
    .bind(req.feed_auto_leave)
    .bind(req.ignore_bots)
    .bind(req.suppress_crossposts)
    .bind(req.show_subscribed_communities)
    .bind(req.page_length)
    .bind(&req.additional_css)
    .bind(&req.code_style)
    .bind(req.ignore_reposters)
    .execute(&pool)
    .await?;

    Ok(Json(serde_json::json!({
        "success": true,
        "message": "User settings updated"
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
        let json = r#"{"hide_nsfw": 1, "theme": "dark"}"#;
        let req: UpdateUserSettingsRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.hide_nsfw, Some(1));
        assert_eq!(req.theme, Some("dark".to_string()));
        assert!(req.newsletter.is_none());
    }

    #[test]
    fn test_settings_response_defaults() {
        let row = UserSettingsRow {
            user_id: 1,
            user_name: "alice".to_string(),
            hide_nsfw: None,
            hide_nsfl: None,
            hide_gen_ai: None,
            hide_low_quality: None,
            hide_read_posts: None,
            default_sort: None,
            default_comment_sort: None,
            default_filter: None,
            newsletter: None,
            email_unread: None,
            theme: None,
            font: None,
            interface_language: None,
            timezone: None,
            receive_message_mode: None,
            accept_private_messages: None,
            vote_privately: None,
            can_send_pm: None,
            searchable: None,
            indexable: None,
            markdown_editor: None,
            allow_community_themes: None,
            community_keyword_filter: None,
            reply_collapse_threshold: None,
            reply_hide_threshold: None,
            feed_auto_follow: None,
            feed_auto_leave: None,
            ignore_bots: None,
            suppress_crossposts: None,
            show_subscribed_communities: None,
            page_length: None,
            additional_css: None,
            code_style: None,
            ignore_reposters: None,
        };
        let resp: UserSettingsResponse = row.into();
        assert_eq!(resp.username, "alice");
        assert!(resp.can_send_pm == true);
        assert!(resp.searchable == true);
        assert!(resp.markdown_editor == true);
        assert!(resp.page_length == 25);
    }
}
