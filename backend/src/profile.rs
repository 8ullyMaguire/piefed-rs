use axum::{
    extract::{Multipart, Path, Query, State},
    Json,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::auth_middleware::{AuthUser, OptionalAuthUser};
use crate::error::{AppError, AppResult};

// ---------------------------------------------------------------------------
// Request / Response types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct PaginationParams {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

impl PaginationParams {
    fn offset_limit(&self) -> (i64, i64) {
        let page = self.page.unwrap_or(1).max(1);
        let per_page = self.per_page.unwrap_or(20).clamp(1, 100);
        ((page - 1) * per_page, per_page)
    }
}

#[derive(Debug, Serialize)]
pub struct PublicProfileResponse {
    pub id: i64,
    pub username: String,
    pub title: Option<String>,
    pub about: Option<String>,
    pub avatar_url: Option<String>,
    pub cover_url: Option<String>,
    pub post_count: i32,
    pub reply_count: i32,
    pub reputation: f64,
    pub created: DateTime<Utc>,
    pub num_followers: i32,
    pub num_following: i32,
    pub is_following: bool,
    /// `<link rel="alternate" type="application/activity+json">` target
    /// upstream adds to profile pages (5e99cef3): `user.profile_id()`, i.e.
    /// the actor URL or `SERVER_URL/u/<name>` for a local account.
    pub alternate_url: String,
    /// Which hours of the day this account votes at — pyfedi v1.9.0's
    /// "voting pattern graph on user profiles to help spot automated voting"
    /// (`app/user/routes.py:168-190`). 24 entries, hour 0..23, always present.
    ///
    /// Upstream draws it only for a signed-in reader (`if current_user.is_authenticated`)
    /// because the series is a moderation aid, not profile copy; this port computes it for
    /// the same reason and publishes it as data the SPA can chart. `total` is the count over
    /// the last 30 days, so a reader can tell "no votes in hour 4" from "no votes at all".
    pub voting_pattern: Vec<HourVotes>,
    pub voting_pattern_total: i64,
}

#[derive(Debug, Serialize, Clone)]
pub struct HourVotes {
    pub hour: i32,
    pub votes: i64,
}

/// The series behind [`PublicProfileResponse::voting_pattern`].
///
/// Upstream's SQL, verbatim in shape (`app/user/routes.py:170-190`): a
/// `generate_series(0, 23)` LEFT JOINed to the union of `post_vote` and
/// `post_reply_vote` over the last 30 days, excluding self-votes
/// (`v.author_id != v.user_id`) — a user upvoting their own posts is not the pattern the
/// graph is for.
async fn voting_pattern(pool: &PgPool, user_id: i64) -> AppResult<(Vec<HourVotes>, i64)> {
    // Authorship lives on the post and the reply (`post.user_id`, `post_reply.user_id`),
    // not on the vote — `post_vote` and `post_reply_vote` carry only `user_id`,
    // `post_id` / `post_reply_id`, `value` and `created_at` — so the self-vote exclusion
    // is a join, not a column read.
    let rows: Vec<(i32, i64)> = sqlx::query_as(
        r#"
        WITH votes AS (
            SELECT pv.user_id, pv.created_at, p.user_id AS author_id
            FROM post_vote pv
            JOIN post p ON p.id = pv.post_id
            WHERE pv.created_at >= NOW() - interval '30 days'
            UNION ALL
            SELECT prv.user_id, prv.created_at, pr.user_id AS author_id
            FROM post_reply_vote prv
            JOIN post_reply pr ON pr.id = prv.post_reply_id
            WHERE prv.created_at >= NOW() - interval '30 days'
        )
        SELECT h.hour_of_day::int, COUNT(v.user_id)::bigint
        FROM generate_series(0, 23) AS h(hour_of_day)
        LEFT JOIN votes v
          ON EXTRACT(HOUR FROM v.created_at) = h.hour_of_day
         AND v.author_id <> v.user_id
         AND v.user_id = $1
        GROUP BY h.hour_of_day
        ORDER BY h.hour_of_day
        "#,
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let total = rows.iter().map(|(_, count)| *count).sum();
    Ok((
        rows.into_iter()
            .map(|(hour, votes)| HourVotes { hour, votes })
            .collect(),
        total,
    ))
}

#[derive(Debug, Deserialize)]
pub struct UpdateProfileRequest {
    pub about: Option<String>,
    pub title: Option<String>,
    pub matrix_user_id: Option<String>,
    pub timezone: Option<String>,
    pub theme: Option<String>,
    pub font: Option<String>,
    pub interface_language: Option<String>,
    pub keywords: Option<String>,
    pub vote_privately: Option<bool>,
    pub can_send_pm: Option<bool>,
    pub bot: Option<bool>,
    pub searchable: Option<bool>,
    pub indexable: Option<bool>,
    pub hide_read_posts: Option<bool>,
    pub show_subscribed_communities: Option<bool>,
    pub markdown_editor: Option<bool>,
    pub default_sort: Option<String>,
    pub default_comment_sort: Option<String>,
    pub default_filter: Option<String>,
    pub receive_message_mode: Option<String>,
    pub code_style: Option<String>,
    pub page_length: Option<i32>,
    pub reply_collapse_threshold: Option<i32>,
    pub reply_hide_threshold: Option<i32>,
    pub feed_auto_follow: Option<bool>,
    pub feed_auto_leave: Option<bool>,
    pub accept_private_messages: Option<i32>,
    pub additional_css: Option<String>,
    pub community_keyword_filter: Option<String>,
    pub suppress_crossposts: Option<bool>,
    pub ignore_bots: Option<i32>,
    /// Self-declared: "this profile is a reposter" (pyfedi `user/forms.py`).
    /// Stamped onto every post this account creates as `from_reposter`, so a
    /// reader who hides reposts does not see them. `reposter_override` is the
    /// moderator equivalent and is not self-serviceable.
    pub reposter: Option<bool>,
    /// Posts by reposters: 0 = Show, 1 = Hide, 2 = Blur, 3 = Transparent.
    pub ignore_reposters: Option<i32>,
    pub alt_user_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSettingsRequest {
    pub hide_nsfw: Option<i32>,
    pub hide_nsfl: Option<i32>,
    pub hide_gen_ai: Option<i32>,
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
    pub vote_privately: Option<bool>,
    pub can_send_pm: Option<bool>,
    pub bot: Option<bool>,
    pub searchable: Option<bool>,
    pub indexable: Option<bool>,
    pub hide_read_posts: Option<bool>,
    pub show_subscribed_communities: Option<bool>,
    pub markdown_editor: Option<bool>,
    pub code_style: Option<String>,
    pub page_length: Option<i32>,
    pub reply_collapse_threshold: Option<i32>,
    pub reply_hide_threshold: Option<i32>,
    pub feed_auto_follow: Option<bool>,
    pub feed_auto_leave: Option<bool>,
    pub accept_private_messages: Option<i32>,
    pub additional_css: Option<String>,
    pub community_keyword_filter: Option<String>,
    pub suppress_crossposts: Option<bool>,
    pub ignore_bots: Option<i32>,
    pub reposter: Option<bool>,
    pub ignore_reposters: Option<i32>,
    pub allow_community_themes: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct UserSettingsResponse {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub title: Option<String>,
    pub about: Option<String>,
    pub avatar_url: Option<String>,
    pub cover_url: Option<String>,
    pub matrix_user_id: Option<String>,
    pub timezone: Option<String>,
    pub theme: Option<String>,
    pub font: Option<String>,
    pub interface_language: Option<String>,
    pub keywords: Option<String>,
    pub hide_nsfw: i32,
    pub hide_nsfl: i32,
    pub hide_gen_ai: i32,
    pub default_sort: String,
    pub default_comment_sort: String,
    pub default_filter: String,
    pub newsletter: bool,
    pub email_unread: bool,
    pub receive_message_mode: String,
    pub vote_privately: bool,
    pub can_send_pm: bool,
    pub bot: bool,
    pub searchable: bool,
    pub indexable: bool,
    pub hide_read_posts: bool,
    pub show_subscribed_communities: bool,
    pub markdown_editor: bool,
    pub code_style: Option<String>,
    pub page_length: Option<i32>,
    pub reply_collapse_threshold: i32,
    pub reply_hide_threshold: i32,
    pub feed_auto_follow: bool,
    pub feed_auto_leave: bool,
    pub accept_private_messages: i32,
    pub additional_css: Option<String>,
    pub community_keyword_filter: Option<String>,
    pub suppress_crossposts: bool,
    pub ignore_bots: i32,
    /// Posts by reposters: 0 = Show, 1 = Hide, 2 = Blur, 3 = Transparent.
    pub ignore_reposters: i32,
    /// Self-declared: this account's posts are stamped `from_reposter`.
    pub reposter: bool,
    pub allow_community_themes: bool,
    pub finished_onboarding: bool,
    pub unread_notifications: i32,
    pub reputation: f64,
    pub post_count: i32,
    pub reply_count: i32,
    pub num_followers: i32,
    pub num_following: i32,
    pub created: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct FollowUserResponse {
    pub status: String,
    pub following: bool,
}

#[derive(Debug, Serialize)]
pub struct FollowerEntry {
    pub username: String,
    pub followed_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct FollowerListResponse {
    pub followers: Vec<FollowerEntry>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Serialize)]
pub struct FollowingListResponse {
    pub following: Vec<FollowerEntry>,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
}

#[derive(Debug, Serialize)]
pub struct BlockResponse {
    pub blocked: bool,
}

#[derive(Debug, Deserialize)]
pub struct ReportUserRequest {
    pub reasons: String,
    pub description: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct UploadResponse {
    pub avatar_url: Option<String>,
    pub cover_url: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GenericOkResponse {
    pub status: String,
}

// ---------------------------------------------------------------------------
// Internal SQL row types
// ---------------------------------------------------------------------------

#[derive(Debug, sqlx::FromRow)]
struct ProfileRow {
    id: i64,
    user_name: String,
    title: Option<String>,
    about: Option<String>,
    avatar_id: Option<i64>,
    cover_id: Option<i64>,
    post_count: i32,
    post_reply_count: i32,
    reputation: f64,
    created: DateTime<Utc>,
    num_followers: i32,
    num_following: i32,
    ap_profile_id: Option<String>,
}

fn profile_alternate_url(ap_profile_id: Option<String>, user_name: &str) -> String {
    match ap_profile_id {
        Some(url) if !url.is_empty() => url,
        _ => format!(
            "{}/u/{}",
            crate::config::ap_base().trim_end_matches('/'),
            user_name.to_lowercase()
        ),
    }
}

/// Upstream `user_settings()` interface-language choices
/// (`app/user/routes.py:625-642`), including the Persian entry added in
/// 40f02e5b. The SPA reads this list through `GET /api/languages/interface`.
pub const INTERFACE_LANGUAGES: &[(&str, &str)] = &[
    ("", "Auto-detect"),
    ("eu", "Basque"),
    ("ca", "Catalan"),
    ("ceb", "Cebuano"),
    ("zh", "Chinese"),
    ("en", "English"),
    ("fil", "Filipino / Tagalog"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("de", "German"),
    ("hi", "Hindi"),
    ("ja", "Japanese"),
    ("es", "Spanish"),
    ("fa", "Persian"),
    ("pl", "Polish"),
    ("uk", "Ukrainian"),
];

pub async fn interface_languages() -> Json<serde_json::Value> {
    let choices: Vec<serde_json::Value> = INTERFACE_LANGUAGES
        .iter()
        .map(|(code, name)| serde_json::json!({"code": code, "name": name}))
        .collect();
    Json(serde_json::json!({"interface_languages": choices}))
}

#[derive(Debug, sqlx::FromRow)]
struct SettingsRow {
    id: i64,
    user_name: String,
    email: String,
    title: Option<String>,
    about: Option<String>,
    avatar_id: Option<i64>,
    cover_id: Option<i64>,
    matrix_user_id: Option<String>,
    timezone: Option<String>,
    theme: Option<String>,
    font: Option<String>,
    interface_language: Option<String>,
    keywords: Option<String>,
    hide_nsfw: i32,
    hide_nsfl: i32,
    hide_gen_ai: i32,
    default_sort: String,
    default_comment_sort: String,
    default_filter: String,
    newsletter: bool,
    email_unread: bool,
    receive_message_mode: String,
    vote_privately: bool,
    can_send_pm: bool,
    bot: bool,
    searchable: bool,
    indexable: bool,
    hide_read_posts: bool,
    show_subscribed_communities: bool,
    markdown_editor: bool,
    code_style: Option<String>,
    page_length: Option<i32>,
    reply_collapse_threshold: i32,
    reply_hide_threshold: i32,
    feed_auto_follow: bool,
    feed_auto_leave: bool,
    accept_private_messages: i32,
    additional_css: Option<String>,
    community_keyword_filter: Option<String>,
    suppress_crossposts: bool,
    ignore_bots: i32,
    ignore_reposters: Option<i32>,
    reposter: Option<bool>,
    allow_community_themes: bool,
    finished_onboarding: bool,
    unread_notifications: i32,
    reputation: f64,
    post_count: i32,
    post_reply_count: i32,
    num_followers: i32,
    num_following: i32,
    created: DateTime<Utc>,
    last_seen: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct FileUrlRow {
    path: Option<String>,
}

// ---------------------------------------------------------------------------
// Helper: resolve avatar/cover URLs from file IDs
// ---------------------------------------------------------------------------

async fn resolve_avatar_url(pool: &PgPool, avatar_id: Option<i64>) -> Option<String> {
    match avatar_id {
        Some(id) => {
            let row = sqlx::query_as::<_, FileUrlRow>("SELECT path FROM file WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten();
            row.and_then(|r| r.path)
        }
        None => None,
    }
}

async fn resolve_cover_url(pool: &PgPool, cover_id: Option<i64>) -> Option<String> {
    resolve_avatar_url(pool, cover_id).await
}

// ---------------------------------------------------------------------------
// 1. GET /api/users/:username — Public user profile
// ---------------------------------------------------------------------------

pub async fn get_profile(
    State(pool): State<PgPool>,
    Path(username): Path<String>,
    OptionalAuthUser(maybe_user): OptionalAuthUser,
) -> AppResult<Json<PublicProfileResponse>> {
    let row = sqlx::query_as::<_, ProfileRow>(
        r#"
        SELECT id, user_name, title, about, avatar_id, cover_id,
               post_count, post_reply_count, reputation, created,
               num_followers, num_following, ap_profile_id
        FROM "user"
        WHERE user_name = $1 AND deleted = FALSE
        "#,
    )
    .bind(&username)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("User '{}' not found", username)))?;

    let avatar_url = resolve_avatar_url(&pool, row.avatar_id).await;
    let cover_url = resolve_cover_url(&pool, row.cover_id).await;

    // Determine if the authenticated user is following this profile user
    let is_following = match &maybe_user {
        Some(auth) => {
            let exists: Option<(i32,)> = sqlx::query_as(
                r#"
                SELECT 1 FROM user_follower
                WHERE user_id = $1 AND follower_id = $2
                "#,
            )
            .bind(row.id)
            .bind(auth.user_id)
            .fetch_optional(&pool)
            .await
            .unwrap_or(None);
            exists.is_some()
        }
        None => false,
    };

    let (voting_pattern, voting_pattern_total) = voting_pattern(&pool, row.id).await?;
    let alternate_url = profile_alternate_url(row.ap_profile_id.clone(), &row.user_name);

    Ok(Json(PublicProfileResponse {
        id: row.id,
        username: row.user_name,
        title: row.title,
        about: row.about,
        avatar_url,
        cover_url,
        post_count: row.post_count,
        reply_count: row.post_reply_count,
        reputation: row.reputation,
        created: row.created,
        num_followers: row.num_followers,
        num_following: row.num_following,
        is_following,
        alternate_url,
        voting_pattern,
        voting_pattern_total,
    }))
}

// ---------------------------------------------------------------------------
// 2. PUT /api/users/me/profile — Update own profile
// ---------------------------------------------------------------------------

pub async fn update_profile(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<UpdateProfileRequest>,
) -> AppResult<Json<PublicProfileResponse>> {
    // Dynamic update: only touch columns whose Option is Some
    let result = sqlx::query_as::<_, ProfileRow>(
        r#"
        UPDATE "user" SET
            about           = COALESCE($2,  about),
            title           = COALESCE($3,  title),
            matrix_user_id  = COALESCE($4,  matrix_user_id),
            timezone        = COALESCE($5,  timezone),
            theme           = COALESCE($6,  theme),
            font            = COALESCE($7,  font),
            interface_language = COALESCE($8,  interface_language),
            keywords        = COALESCE($9,  keywords),
            vote_privately  = COALESCE($10, vote_privately),
            can_send_pm     = COALESCE($11, can_send_pm),
            bot             = COALESCE($12, bot),
            searchable      = COALESCE($13, searchable),
            indexable       = COALESCE($14, indexable),
            hide_read_posts = COALESCE($15, hide_read_posts),
            show_subscribed_communities = COALESCE($16, show_subscribed_communities),
            markdown_editor = COALESCE($17, markdown_editor),
            default_sort            = COALESCE($18, default_sort),
            default_comment_sort    = COALESCE($19, default_comment_sort),
            default_filter          = COALESCE($20, default_filter),
            receive_message_mode    = COALESCE($21, receive_message_mode),
            code_style              = COALESCE($22, code_style),
            page_length             = COALESCE($23, page_length),
            reply_collapse_threshold = COALESCE($24, reply_collapse_threshold),
            reply_hide_threshold     = COALESCE($25, reply_hide_threshold),
            feed_auto_follow         = COALESCE($26, feed_auto_follow),
            feed_auto_leave          = COALESCE($27, feed_auto_leave),
            accept_private_messages  = COALESCE($28, accept_private_messages),
            additional_css           = COALESCE($29, additional_css),
            community_keyword_filter = COALESCE($30, community_keyword_filter),
            suppress_crossposts      = COALESCE($31, suppress_crossposts),
            ignore_bots              = COALESCE($32, ignore_bots),
            alt_user_name            = COALESCE($33, alt_user_name),
            reposter                 = COALESCE($34, reposter),
            ignore_reposters         = COALESCE($35, ignore_reposters)
        WHERE id = $1
        RETURNING id, user_name, title, about, avatar_id, cover_id,
                  post_count, post_reply_count, reputation, created,
                  num_followers, num_following, ap_profile_id
        "#,
    )
    .bind(auth.user_id)
    .bind(&req.about)
    .bind(&req.title)
    .bind(&req.matrix_user_id)
    .bind(&req.timezone)
    .bind(&req.theme)
    .bind(&req.font)
    .bind(&req.interface_language)
    .bind(&req.keywords)
    .bind(req.vote_privately)
    .bind(req.can_send_pm)
    .bind(req.bot)
    .bind(req.searchable)
    .bind(req.indexable)
    .bind(req.hide_read_posts)
    .bind(req.show_subscribed_communities)
    .bind(req.markdown_editor)
    .bind(&req.default_sort)
    .bind(&req.default_comment_sort)
    .bind(&req.default_filter)
    .bind(&req.receive_message_mode)
    .bind(&req.code_style)
    .bind(req.page_length)
    .bind(req.reply_collapse_threshold)
    .bind(req.reply_hide_threshold)
    .bind(req.feed_auto_follow)
    .bind(req.feed_auto_leave)
    .bind(req.accept_private_messages)
    .bind(&req.additional_css)
    .bind(&req.community_keyword_filter)
    .bind(req.suppress_crossposts)
    .bind(req.ignore_bots)
    .bind(&req.alt_user_name)
    .bind(req.reposter)
    .bind(req.ignore_reposters)
    .fetch_one(&pool)
    .await?;

    let avatar_url = resolve_avatar_url(&pool, result.avatar_id).await;
    let cover_url = resolve_cover_url(&pool, result.cover_id).await;
    let alternate_url = profile_alternate_url(result.ap_profile_id.clone(), &result.user_name);

    Ok(Json(PublicProfileResponse {
        id: result.id,
        username: result.user_name,
        title: result.title,
        about: result.about,
        avatar_url,
        cover_url,
        post_count: result.post_count,
        reply_count: result.post_reply_count,
        reputation: result.reputation,
        created: result.created,
        num_followers: result.num_followers,
        num_following: result.num_following,
        is_following: false,
        alternate_url,
        // Updating your profile is not a place that asks about voting patterns; the
        // series is a read of `/api/users/{username}` (see `voting_pattern`).
        voting_pattern: Vec::new(),
        voting_pattern_total: 0,
    }))
}

// ---------------------------------------------------------------------------
// 3. GET /api/users/me/settings — Get own user settings
// ---------------------------------------------------------------------------

pub async fn get_settings(
    State(pool): State<PgPool>,
    auth: AuthUser,
) -> AppResult<Json<UserSettingsResponse>> {
    let row = sqlx::query_as::<_, SettingsRow>(
        r#"
        SELECT id, user_name, email, title, about, avatar_id, cover_id,
               matrix_user_id, timezone, theme, font, interface_language,
               keywords, hide_nsfw, hide_nsfl, hide_gen_ai,
               default_sort, default_comment_sort, default_filter,
               newsletter, email_unread, receive_message_mode,
               vote_privately, can_send_pm, bot, searchable, indexable,
               hide_read_posts, show_subscribed_communities, markdown_editor,
               code_style, page_length, reply_collapse_threshold,
               reply_hide_threshold, feed_auto_follow, feed_auto_leave,
               accept_private_messages, additional_css,
               community_keyword_filter, suppress_crossposts, ignore_bots,
               ignore_reposters, reposter,
               allow_community_themes, finished_onboarding,
               unread_notifications, reputation, post_count, post_reply_count,
               num_followers, num_following, created, last_seen
        FROM "user"
        WHERE id = $1 AND deleted = FALSE
        "#,
    )
    .bind(auth.user_id)
    .fetch_optional(&pool)
    .await?
    .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

    let avatar_url = resolve_avatar_url(&pool, row.avatar_id).await;
    let cover_url = resolve_cover_url(&pool, row.cover_id).await;

    Ok(Json(UserSettingsResponse {
        id: row.id,
        username: row.user_name,
        email: row.email,
        title: row.title,
        about: row.about,
        avatar_url,
        cover_url,
        matrix_user_id: row.matrix_user_id,
        timezone: row.timezone,
        theme: row.theme,
        font: row.font,
        interface_language: row.interface_language,
        keywords: row.keywords,
        hide_nsfw: row.hide_nsfw,
        hide_nsfl: row.hide_nsfl,
        hide_gen_ai: row.hide_gen_ai,
        default_sort: row.default_sort,
        default_comment_sort: row.default_comment_sort,
        default_filter: row.default_filter,
        newsletter: row.newsletter,
        email_unread: row.email_unread,
        receive_message_mode: row.receive_message_mode,
        vote_privately: row.vote_privately,
        can_send_pm: row.can_send_pm,
        bot: row.bot,
        searchable: row.searchable,
        indexable: row.indexable,
        hide_read_posts: row.hide_read_posts,
        show_subscribed_communities: row.show_subscribed_communities,
        markdown_editor: row.markdown_editor,
        code_style: row.code_style,
        page_length: row.page_length,
        reply_collapse_threshold: row.reply_collapse_threshold,
        reply_hide_threshold: row.reply_hide_threshold,
        feed_auto_follow: row.feed_auto_follow,
        feed_auto_leave: row.feed_auto_leave,
        accept_private_messages: row.accept_private_messages,
        additional_css: row.additional_css,
        community_keyword_filter: row.community_keyword_filter,
        suppress_crossposts: row.suppress_crossposts,
        ignore_bots: row.ignore_bots,
        ignore_reposters: row.ignore_reposters.unwrap_or(0),
        reposter: row.reposter.unwrap_or(false),
        allow_community_themes: row.allow_community_themes,
        finished_onboarding: row.finished_onboarding,
        unread_notifications: row.unread_notifications,
        reputation: row.reputation,
        post_count: row.post_count,
        reply_count: row.post_reply_count,
        num_followers: row.num_followers,
        num_following: row.num_following,
        created: row.created,
        last_seen: row.last_seen,
    }))
}

// ---------------------------------------------------------------------------
// 4. PUT /api/users/me/settings — Update own user settings
// ---------------------------------------------------------------------------

pub async fn update_settings(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Json(req): Json<UpdateSettingsRequest>,
) -> AppResult<Json<GenericOkResponse>> {
    sqlx::query(
        r#"
        UPDATE "user" SET
            hide_nsfw                    = COALESCE($2,  hide_nsfw),
            hide_nsfl                    = COALESCE($3,  hide_nsfl),
            hide_gen_ai                  = COALESCE($4,  hide_gen_ai),
            default_sort                 = COALESCE($5,  default_sort),
            default_comment_sort         = COALESCE($6,  default_comment_sort),
            default_filter               = COALESCE($7,  default_filter),
            newsletter                   = COALESCE($8,  newsletter),
            email_unread                 = COALESCE($9,  email_unread),
            theme                        = COALESCE($10, theme),
            font                         = COALESCE($11, font),
            interface_language           = COALESCE($12, interface_language),
            timezone                     = COALESCE($13, timezone),
            receive_message_mode         = COALESCE($14, receive_message_mode),
            vote_privately               = COALESCE($15, vote_privately),
            can_send_pm                  = COALESCE($16, can_send_pm),
            bot                          = COALESCE($17, bot),
            searchable                   = COALESCE($18, searchable),
            indexable                    = COALESCE($19, indexable),
            hide_read_posts              = COALESCE($20, hide_read_posts),
            show_subscribed_communities  = COALESCE($21, show_subscribed_communities),
            markdown_editor              = COALESCE($22, markdown_editor),
            code_style                   = COALESCE($23, code_style),
            page_length                  = COALESCE($24, page_length),
            reply_collapse_threshold     = COALESCE($25, reply_collapse_threshold),
            reply_hide_threshold         = COALESCE($26, reply_hide_threshold),
            feed_auto_follow             = COALESCE($27, feed_auto_follow),
            feed_auto_leave              = COALESCE($28, feed_auto_leave),
            accept_private_messages      = COALESCE($29, accept_private_messages),
            additional_css               = COALESCE($30, additional_css),
            community_keyword_filter     = COALESCE($31, community_keyword_filter),
            suppress_crossposts          = COALESCE($32, suppress_crossposts),
            ignore_bots                  = COALESCE($33, ignore_bots),
            allow_community_themes       = COALESCE($34, allow_community_themes),
            reposter                     = COALESCE($35, reposter),
            ignore_reposters             = COALESCE($36, ignore_reposters)
        WHERE id = $1 AND deleted = FALSE
        "#,
    )
    .bind(auth.user_id)
    .bind(req.hide_nsfw)
    .bind(req.hide_nsfl)
    .bind(req.hide_gen_ai)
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
    .bind(req.vote_privately)
    .bind(req.can_send_pm)
    .bind(req.bot)
    .bind(req.searchable)
    .bind(req.indexable)
    .bind(req.hide_read_posts)
    .bind(req.show_subscribed_communities)
    .bind(req.markdown_editor)
    .bind(&req.code_style)
    .bind(req.page_length)
    .bind(req.reply_collapse_threshold)
    .bind(req.reply_hide_threshold)
    .bind(req.feed_auto_follow)
    .bind(req.feed_auto_leave)
    .bind(req.accept_private_messages)
    .bind(&req.additional_css)
    .bind(&req.community_keyword_filter)
    .bind(req.suppress_crossposts)
    .bind(req.ignore_bots)
    .bind(req.allow_community_themes)
    .bind(req.reposter)
    .bind(req.ignore_reposters)
    .execute(&pool)
    .await?;

    Ok(Json(GenericOkResponse {
        status: "ok".to_string(),
    }))
}

// ---------------------------------------------------------------------------
// 5. POST /api/users/:username/follow — Follow user
// ---------------------------------------------------------------------------

pub async fn follow_user(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(username): Path<String>,
) -> AppResult<Json<FollowUserResponse>> {
    let target = lookup_user_id(&pool, &username).await?;

    if target == auth.user_id {
        return Err(AppError::BadRequest(
            "You cannot follow yourself".to_string(),
        ));
    }

    // Insert the follow relationship (ignore if already following)
    let result = sqlx::query(
        r#"
        INSERT INTO user_follower (user_id, follower_id)
        VALUES ($1, $2)
        ON CONFLICT (user_id, follower_id) DO NOTHING
        "#,
    )
    .bind(target)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    // Only increment counts and create notification when a new row was inserted
    if result.rows_affected() > 0 {
        // Increment follower/following counts
        sqlx::query(
            r#"
            UPDATE "user" SET num_followers = num_followers + 1 WHERE id = $1
            "#,
        )
        .bind(target)
        .execute(&pool)
        .await?;

        sqlx::query(
            r#"
            UPDATE "user" SET num_following = num_following + 1 WHERE id = $1
            "#,
        )
        .bind(auth.user_id)
        .execute(&pool)
        .await?;

        // Create notification for the target user.
        //
        // pyfedi: NOTIF_FOLLOW (13, app/constants.py:69) with subtype
        // 'new_follower' (app/models.py:1033). This row said 7 — NOTIF_MESSAGE,
        // "I have a new chat message" — so a new follower was filed as an
        // unread chat message. Migration 012 repairs the rows that predate it.
        sqlx::query(
            r#"
            INSERT INTO notification (user_id, author_id, title, url, notif_type, subtype)
            VALUES ($1, $2, $3, $4, 13, 'new_follower')
            "#,
        )
        .bind(target)
        .bind(auth.user_id)
        .bind(format!("{} followed you", auth.username))
        .bind(format!("/user/{}", auth.username))
        .execute(&pool)
        .await?;
    }

    // ── ActivityPub: send Follow activity to the target's inbox ──
    let target_ap_url: Option<String> =
        sqlx::query_scalar("SELECT ap_public_url FROM \"user\" WHERE id = $1")
            .bind(target)
            .fetch_optional(&pool)
            .await?;
    if let Some(target_ap_url) = target_ap_url {
        if !target_ap_url.is_empty() {
            crate::activitypub::enqueue_follow(&pool, auth.user_id, &target_ap_url).await?;
        }
    }

    Ok(Json(FollowUserResponse {
        status: "ok".to_string(),
        following: true,
    }))
}

// ---------------------------------------------------------------------------
// 6. POST /api/users/:username/unfollow — Unfollow user
// ---------------------------------------------------------------------------
pub async fn unfollow_user(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(username): Path<String>,
) -> AppResult<Json<FollowUserResponse>> {
    let target = lookup_user_id(&pool, &username).await?;

    let result = sqlx::query(
        r#"
        DELETE FROM user_follower
        WHERE user_id = $1 AND follower_id = $2
        "#,
    )
    .bind(target)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    if result.rows_affected() > 0 {
        // Two statements, one query string — the same defect the block route
        // had: Postgres rejects multiple commands in a prepared statement
        // (SQLSTATE 42601), so `POST /api/users/{username}/unfollow` answered
        // 500 on every call that actually removed a follow. The DELETE had
        // already committed by then, so the follow was gone and the caller was
        // told it had failed.
        sqlx::query(
            r#"
            UPDATE "user" SET num_followers = GREATEST(num_followers - 1, 0) WHERE id = $1
            "#,
        )
        .bind(target)
        .execute(&pool)
        .await?;
        sqlx::query(
            r#"
            UPDATE "user" SET num_following = GREATEST(num_following - 1, 0) WHERE id = $1
            "#,
        )
        .bind(auth.user_id)
        .execute(&pool)
        .await?;

        // ── ActivityPub: withdraw the Follow we announced ──
        //
        // The Follow went out when the follow was made (`follow_user` calls
        // `enqueue_follow`). Upstream withdraws it the same way
        // (`app/shared/tasks/follows.py:145`): an `Undo` whose object is the
        // original Follow. Without this, the peer keeps the subscription and
        // keeps delivering this user's posts to them.
        let target_ap_url: Option<String> =
            sqlx::query_scalar("SELECT ap_public_url FROM \"user\" WHERE id = $1")
                .bind(target)
                .fetch_optional(&pool)
                .await?;
        if let Some(target_ap_url) = target_ap_url.filter(|u| !u.is_empty()) {
            if let Err(e) = crate::activitypub::enqueue_undo_follow(
                &pool,
                auth.user_id,
                &target_ap_url,
                crate::activitypub::TargetKind::User,
            )
            .await
            {
                // The follow is already gone locally; a failed notice is a
                // delivery problem, not a failed request.
                tracing::warn!(
                    target = %target_ap_url,
                    error = %e,
                    "unfollow applied locally but its ActivityPub Undo could not be queued"
                );
            }
        }
    }

    Ok(Json(FollowUserResponse {
        status: "ok".to_string(),
        following: false,
    }))
}

// ---------------------------------------------------------------------------
// 7. GET /api/users/:username/followers — List followers
// ---------------------------------------------------------------------------

pub async fn list_followers(
    State(pool): State<PgPool>,
    Path(username): Path<String>,
    Query(params): Query<PaginationParams>,
) -> AppResult<Json<FollowerListResponse>> {
    let target = lookup_user_id(&pool, &username).await?;
    let (offset, limit) = params.offset_limit();

    let total: (i64,) = sqlx::query_as(
        r#"
        SELECT COUNT(*) FROM user_follower WHERE user_id = $1
        "#,
    )
    .bind(target)
    .fetch_one(&pool)
    .await?;

    let rows: Vec<(String, DateTime<Utc>)> = sqlx::query_as(
        r#"
        SELECT u.user_name, f.created_at
        FROM user_follower f
        JOIN "user" u ON u.id = f.follower_id
        WHERE f.user_id = $1
        ORDER BY f.created_at DESC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(target)
    .bind(limit)
    .bind(offset)
    .fetch_all(&pool)
    .await?;

    let followers = rows
        .into_iter()
        .map(|(username, created_at)| FollowerEntry {
            username,
            followed_at: created_at,
        })
        .collect();

    Ok(Json(FollowerListResponse {
        followers,
        total: total.0,
        page: params.page.unwrap_or(1).max(1),
        per_page: limit,
    }))
}

// ---------------------------------------------------------------------------
// 8. GET /api/users/:username/following — List who user follows
// ---------------------------------------------------------------------------

pub async fn list_following(
    State(pool): State<PgPool>,
    Path(username): Path<String>,
    Query(params): Query<PaginationParams>,
) -> AppResult<Json<FollowingListResponse>> {
    let target = lookup_user_id(&pool, &username).await?;
    let (offset, limit) = params.offset_limit();

    let total: (i64,) = sqlx::query_as(
        r#"
        SELECT COUNT(*) FROM user_follower WHERE follower_id = $1
        "#,
    )
    .bind(target)
    .fetch_one(&pool)
    .await?;

    let rows: Vec<(String, DateTime<Utc>)> = sqlx::query_as(
        r#"
        SELECT u.user_name, f.created_at
        FROM user_follower f
        JOIN "user" u ON u.id = f.user_id
        WHERE f.follower_id = $1
        ORDER BY f.created_at DESC
        LIMIT $2 OFFSET $3
        "#,
    )
    .bind(target)
    .bind(limit)
    .bind(offset)
    .fetch_all(&pool)
    .await?;

    let following = rows
        .into_iter()
        .map(|(username, created_at)| FollowerEntry {
            username,
            followed_at: created_at,
        })
        .collect();

    Ok(Json(FollowingListResponse {
        following,
        total: total.0,
        page: params.page.unwrap_or(1).max(1),
        per_page: limit,
    }))
}

// ---------------------------------------------------------------------------
// 9. POST /api/users/:username/block — Block/unblock user
// ---------------------------------------------------------------------------

pub async fn block_user(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(username): Path<String>,
) -> AppResult<Json<BlockResponse>> {
    let target = lookup_user_id(&pool, &username).await?;

    if target == auth.user_id {
        return Err(AppError::BadRequest(
            "You cannot block yourself".to_string(),
        ));
    }

    // Check if already blocked
    let existing: Option<(i64, i64)> = sqlx::query_as(
        r#"
        SELECT user_id, blocked_id FROM user_block
        WHERE user_id = $1 AND blocked_id = $2
        "#,
    )
    .bind(auth.user_id)
    .bind(target)
    .fetch_optional(&pool)
    .await?;

    if existing.is_some() {
        // Already blocked — unblock
        sqlx::query(
            r#"
            DELETE FROM user_block WHERE user_id = $1 AND blocked_id = $2
            "#,
        )
        .bind(auth.user_id)
        .bind(target)
        .execute(&pool)
        .await?;

        Ok(Json(BlockResponse { blocked: false }))
    } else {
        // Not blocked — block
        sqlx::query(
            r#"
            INSERT INTO user_block (user_id, blocked_id) VALUES ($1, $2)
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(auth.user_id)
        .bind(target)
        .execute(&pool)
        .await?;

        // Also remove any follow relationships in both directions
        sqlx::query(
            r#"
            DELETE FROM user_follower
            WHERE (user_id = $1 AND follower_id = $2)
               OR (user_id = $2 AND follower_id = $1)
            "#,
        )
        .bind(auth.user_id)
        .bind(target)
        .execute(&pool)
        .await?;

        // Adjust follower/following counts if relationships were removed.
        //
        // These are FOUR statements, and they were sent as ONE query string
        // separated by semicolons. Postgres rejects that in a prepared
        // statement: `cannot insert multiple commands into a prepared
        // statement` (SQLSTATE 42601). So `POST /api/users/{username}/block`
        // answered 500 on every call — the block was never written, and
        // because the failure came before the commit the user was told
        // "Database error" and nothing was blocked. One statement per
        // `sqlx::query` is the rule; a multi-statement string is the bug.
        for id in [auth.user_id, target] {
            sqlx::query(
                r#"
                UPDATE "user" SET num_followers = GREATEST(
                    (SELECT COUNT(*)::int FROM user_follower WHERE user_id = $1), 0
                ) WHERE id = $1
                "#,
            )
            .bind(id)
            .execute(&pool)
            .await?;
            sqlx::query(
                r#"
                UPDATE "user" SET num_following = GREATEST(
                    (SELECT COUNT(*)::int FROM user_follower WHERE follower_id = $1), 0
                ) WHERE id = $1
                "#,
            )
            .bind(id)
            .execute(&pool)
            .await?;
        }

        Ok(Json(BlockResponse { blocked: true }))
    }
}

// ---------------------------------------------------------------------------
// 10. POST /api/users/:username/report — Report user
// ---------------------------------------------------------------------------

pub async fn report_user(
    State(pool): State<PgPool>,
    auth: AuthUser,
    Path(username): Path<String>,
    Json(req): Json<ReportUserRequest>,
) -> AppResult<Json<GenericOkResponse>> {
    let target = lookup_user_id(&pool, &username).await?;

    let report_id: i64 = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO report (reporter_id, suspect_user_id, reasons, description, type, status)
        VALUES ($1, $2, $3, $4, 0, 0)
        RETURNING id
        "#,
    )
    .bind(auth.user_id)
    .bind(target)
    .bind(&req.reasons)
    .bind(&req.description)
    .fetch_one(&pool)
    .await?;
    // A user report has no community, so it goes to the instance's admins.
    // The report is already stored: a notification that fails must not turn a
    // recorded report into an error for the person who filed it.
    if let Err(e) = crate::community::notify_report(&pool, report_id).await {
        tracing::warn!(report_id, error = %e, "report stored, but notifying its readers failed");
    }


    // Increment the report counter on the suspect user
    sqlx::query(
        r#"
        UPDATE "user" SET reports = reports + 1 WHERE id = $1
        "#,
    )
    .bind(target)
    .execute(&pool)
    .await?;

    Ok(Json(GenericOkResponse {
        status: "ok".to_string(),
    }))
}

// ---------------------------------------------------------------------------
// 11. POST /api/users/me/avatar — Upload avatar
// ---------------------------------------------------------------------------

pub async fn upload_avatar(
    State(pool): State<PgPool>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> AppResult<Json<UploadResponse>> {
    let (file_id, path) = process_multipart_upload(&mut multipart, &pool, &auth).await?;

    // Set this file as avatar, unset any previous avatar
    sqlx::query(
        r#"
        UPDATE file SET avatar_for_user = NULL
        WHERE avatar_for_user = $1
        "#,
    )
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    sqlx::query(
        r#"
        UPDATE file SET avatar_for_user = $2 WHERE id = $1
        "#,
    )
    .bind(file_id)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    sqlx::query(
        r#"
        UPDATE "user" SET avatar_id = $2 WHERE id = $1
        "#,
    )
    .bind(auth.user_id)
    .bind(file_id)
    .execute(&pool)
    .await?;

    Ok(Json(UploadResponse {
        avatar_url: Some(path),
        cover_url: None,
    }))
}

// ---------------------------------------------------------------------------
// 12. POST /api/users/me/cover — Upload cover image
// ---------------------------------------------------------------------------

pub async fn upload_cover(
    State(pool): State<PgPool>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> AppResult<Json<UploadResponse>> {
    let (file_id, path) = process_multipart_upload(&mut multipart, &pool, &auth).await?;

    // Set this file as cover, unset any previous cover
    sqlx::query(
        r#"
        UPDATE file SET cover_for_user = NULL
        WHERE cover_for_user = $1
        "#,
    )
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    sqlx::query(
        r#"
        UPDATE file SET cover_for_user = $2 WHERE id = $1
        "#,
    )
    .bind(file_id)
    .bind(auth.user_id)
    .execute(&pool)
    .await?;

    sqlx::query(
        r#"
        UPDATE "user" SET cover_id = $2 WHERE id = $1
        "#,
    )
    .bind(auth.user_id)
    .bind(file_id)
    .execute(&pool)
    .await?;

    Ok(Json(UploadResponse {
        avatar_url: None,
        cover_url: Some(path),
    }))
}

// ---------------------------------------------------------------------------
// Private helpers
// ---------------------------------------------------------------------------

/// Look up a user ID by username. Returns NotFound if the user does not exist.
async fn lookup_user_id(pool: &PgPool, username: &str) -> AppResult<i64> {
    let row: Option<(i64,)> = sqlx::query_as(
        r#"
        SELECT id FROM "user" WHERE user_name = $1 AND deleted = FALSE
        "#,
    )
    .bind(username)
    .fetch_optional(pool)
    .await?;

    row.map(|r| r.0)
        .ok_or_else(|| AppError::NotFound(format!("User '{}' not found", username)))
}

/// Process a multipart upload, insert into the file table, return (file_id, path).
async fn process_multipart_upload(
    multipart: &mut Multipart,
    pool: &PgPool,
    auth: &AuthUser,
) -> AppResult<(i64, String)> {
    let mut filename = String::new();
    let mut media_type = String::new();
    let mut data: Vec<u8> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Multipart error: {}", e)))?
    {
        filename = field.file_name().unwrap_or("upload").to_string();
        media_type = field
            .content_type()
            .map(|m| m.to_string())
            .unwrap_or_else(|| "application/octet-stream".to_string());
        data = field
            .bytes()
            .await
            .map_err(|e| AppError::BadRequest(format!("Failed to read upload: {}", e)))?
            .to_vec();
    }

    if data.is_empty() {
        return Err(AppError::BadRequest("No file data uploaded".to_string()));
    }

    let size = data.len() as i32;
    let path = format!("/uploads/{}", filename);

    let row: (i64, Option<String>) = sqlx::query_as(
        r#"
        INSERT INTO file (user_id, path, size, media_type)
        VALUES ($1, $2, $3, $4)
        RETURNING id, path
        "#,
    )
    .bind(auth.user_id)
    .bind(&path)
    .bind(size)
    .bind(&media_type)
    .fetch_one(pool)
    .await?;

    Ok((row.0, row.1.unwrap_or(path)))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pagination_params_defaults() {
        let params = PaginationParams {
            page: None,
            per_page: None,
        };
        let (offset, limit) = params.offset_limit();
        assert_eq!(offset, 0);
        assert_eq!(limit, 20);
    }

    #[test]
    fn test_pagination_params_clamped() {
        let params = PaginationParams {
            page: Some(0),
            per_page: Some(200),
        };
        let (offset, limit) = params.offset_limit();
        assert_eq!(offset, 0); // page 0 clamped to 1, offset = 0
        assert_eq!(limit, 100); // clamped to max 100
    }

    #[test]
    fn test_pagination_params_page3() {
        let params = PaginationParams {
            page: Some(3),
            per_page: Some(10),
        };
        let (offset, limit) = params.offset_limit();
        assert_eq!(offset, 20);
        assert_eq!(limit, 10);
    }

    #[test]
    fn test_update_profile_request_deserialize_partial() {
        let json = r#"{"about": "Hello world"}"#;
        let req: UpdateProfileRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.about.as_deref(), Some("Hello world"));
        assert!(req.title.is_none());
        assert!(req.theme.is_none());
    }

    #[test]
    fn test_update_settings_request_deserialize_partial() {
        let json = r#"{"hide_nsfw": 0, "default_sort": "new"}"#;
        let req: UpdateSettingsRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.hide_nsfw, Some(0));
        assert_eq!(req.default_sort.as_deref(), Some("new"));
        assert!(req.newsletter.is_none());
    }

    #[test]
    fn test_report_request_deserialize() {
        let json = r#"{"reasons": "spam", "description": "Posting ads"}"#;
        let req: ReportUserRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.reasons, "spam");
        assert_eq!(req.description.as_deref(), Some("Posting ads"));
    }

    #[test]
    fn test_report_request_no_description() {
        let json = r#"{"reasons": "harassment"}"#;
        let req: ReportUserRequest = serde_json::from_str(json).unwrap();
        assert_eq!(req.reasons, "harassment");
        assert!(req.description.is_none());
    }

    #[test]
    fn test_profile_response_serialize() {
        let resp = PublicProfileResponse {
            id: 1,
            username: "testuser".to_string(),
            title: Some("Test Title".to_string()),
            about: Some("About me".to_string()),
            avatar_url: None,
            cover_url: None,
            post_count: 42,
            reply_count: 100,
            reputation: 5.5,
            created: Utc::now(),
            num_followers: 10,
            num_following: 5,
            is_following: true,
            alternate_url: "http://localhost:8006/u/testuser".to_string(),
            voting_pattern: vec![HourVotes { hour: 0, votes: 3 }],
            voting_pattern_total: 3,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"username\":\"testuser\""));
        assert!(json.contains("\"is_following\":true"));
        assert!(json.contains("\"post_count\":42"));
        // Email is NOT in the response
        assert!(!json.contains("email"));
    }

    #[test]
    fn test_settings_response_no_private_keys() {
        let resp = UserSettingsResponse {
            id: 1,
            username: "u".to_string(),
            email: "e@e.com".to_string(),
            title: None,
            about: None,
            avatar_url: None,
            cover_url: None,
            matrix_user_id: None,
            timezone: None,
            theme: None,
            font: None,
            interface_language: None,
            keywords: None,
            hide_nsfw: 1,
            hide_nsfl: 1,
            hide_gen_ai: 2,
            default_sort: "hot".to_string(),
            default_comment_sort: "hot".to_string(),
            default_filter: "subscribed".to_string(),
            newsletter: true,
            email_unread: true,
            receive_message_mode: "Closed".to_string(),
            vote_privately: false,
            can_send_pm: true,
            bot: false,
            searchable: true,
            indexable: true,
            hide_read_posts: false,
            show_subscribed_communities: false,
            markdown_editor: true,
            code_style: None,
            page_length: None,
            reply_collapse_threshold: -10,
            reply_hide_threshold: -20,
            feed_auto_follow: true,
            feed_auto_leave: true,
            accept_private_messages: 3,
            additional_css: None,
            community_keyword_filter: None,
            suppress_crossposts: false,
            ignore_bots: 0,
            ignore_reposters: 0,
            reposter: false,
            allow_community_themes: true,
            finished_onboarding: false,
            unread_notifications: 0,
            reputation: 0.0,
            post_count: 0,
            reply_count: 0,
            num_followers: 0,
            num_following: 0,
            created: Utc::now(),
            last_seen: Utc::now(),
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"email\":\"e@e.com\""));
        // Private keys must never appear
        assert!(!json.contains("private_key"));
        assert!(!json.contains("password"));
    }

    #[test]
    fn test_follow_response_serialize() {
        let resp = FollowUserResponse {
            status: "ok".to_string(),
            following: true,
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"following\":true"));
    }

    #[test]
    fn test_block_response_serialize() {
        let resp = BlockResponse { blocked: true };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"blocked\":true"));
    }
}
