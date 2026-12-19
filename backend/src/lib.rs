#![recursion_limit = "512"]
//! The PieFed-RS application as a library.
//!
//! `main.rs` keeps the process: config, pool, migrations, the background tickers and the
//! listener. Everything a host needs to *compose* the application — the router and the two
//! front-end helpers it falls back to — lives here, so a downstream crate can mount this
//! application inside its own instead of forking it.

// Modules refer to this crate by name (`piefed_backend::post::…`); before the router moved
// here they resolved through the binary linking the library. The alias keeps every call site as
// it was written and means a downstream crate sees the same paths.
extern crate self as piefed_backend;

use axum::{
    routing::{get, post as axum_post},
    Json, Router,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::net::SocketAddr;
use tower_http::cors::{Any, CorsLayer};

pub mod activitypub;
pub mod admin;
pub mod alpha_post_pm;
pub mod alpha_site_comm;
pub mod alpha_user_reply;
pub mod anoobis;
pub mod auth;
pub mod auth_middleware;
pub mod auto_ban;
pub mod blocklist;
pub mod captcha;
pub mod chat;
pub mod comment;
pub mod community;
pub mod community_settings;
pub mod config;
pub mod federation;
pub mod db;
pub mod domain;
pub mod email;
pub mod error;
pub mod event;
pub mod favorite;
pub mod feed;
pub mod hashtag;
pub mod http_signature;
pub mod instance_health;
pub mod instance;
pub mod lemmy_compat;
pub mod ld_signature;
pub mod inbox_lock;
pub mod markdown;
pub mod media;
pub mod ops;
pub mod mentions;
pub mod modlog;
pub mod notification;
pub mod oauth;
pub mod poll;
pub mod post;
pub mod post_move;
pub mod private_message;
pub mod profile;
pub mod reaction;
pub mod rss;
pub mod rss_feeds;
pub mod rss_ingest;
pub mod scheduled_post;
pub mod search;
pub mod send_queue;
pub mod site_activity;
pub mod sitemap;
pub mod tag;
pub mod topic;
pub mod transparency;
pub mod totp;
pub mod user_settings;
pub mod utils;
pub mod video;
pub mod voting;

/// Assemble the whole application: `/api` (the product API), the Lemmy-compatible surface,
/// the ActivityPub surface, RSS, and the SPA fallback with its content-negotiation layer.
///
/// The state is a `PgPool`, which is what every handler in this crate takes; a host that needs
/// more state composes around this router rather than inside it.
pub fn build_router(pool: PgPool) -> Router {
    // ── Auth routes ──────────────────────────────────────────────
    let auth_routes = Router::new()
        .route("/register", get(oauth::register_page).post(auth::register))
        .route("/login", get(oauth::login_page).post(auth::login))
        // The TOTP challenge a password-only login hands back (pyfedi v1.9.0).
        .route("/login/totp", axum_post(totp::login_totp))
        .route("/logout", get(oauth::logout_page).post(auth::logout))
        // OIDC / OAuth connections (pyfedi v1.9.8, app/auth/routes.py).
        .route("/oidc_login", get(oauth::oidc_login))
        .route("/oidc_connect", get(oauth::oidc_connect))
        .route("/oidc_authorize", get(oauth::oidc_authorize))
        .route("/oidc_connect_callback", get(oauth::oidc_connect_callback))
        .route("/discord_login", get(oauth::discord_login))
        .route("/discord_connect", get(oauth::discord_connect))
        .route("/discord_authorize", get(oauth::discord_authorize))
        .route("/discord_connect_callback", get(oauth::discord_connect_callback))
        .route(
            "/reset-password-request",
            axum_post(auth::reset_password_request),
        )
        .route("/reset-password", axum_post(auth::reset_password))
        .route(
            "/verify-email-request",
            axum_post(auth::verify_email_request),
        )
        .route("/verify-email", axum_post(auth::verify_email))
        .route("/me", get(auth::me))
        .with_state(pool.clone());

    // ── Post routes ──────────────────────────────────────────────
    let post_routes = Router::new()
        .route("/", get(post::list_posts))
        .route("/", axum_post(post::create_post))
        .route("/{id}", get(post::get_post))
        .route("/{id}", axum_post(post::edit_post))
        .route("/{id}", axum::routing::delete(post::delete_post))
        .route("/{id}/lock/{mode}", axum_post(post::lock_post))
        .route("/{id}/feature/{mode}", axum_post(post::feature_post))
        .route("/{id}/pin/{mode}", axum_post(post::pin_post))
        .route("/{id}/hide/{mode}", axum_post(post::hide_post))
        .route("/{id}/read/{mode}", axum_post(post::mark_read))
        .route("/{id}/bookmark", axum_post(post::toggle_bookmark))
        .route("/{id}/translate", axum_post(post::translate_post))
        .route("/{id}/cross-posts", get(post::cross_posts))
        .route("/{id}/move", axum_post(post_move::move_post))
        .route("/schedule", axum_post(scheduled_post::schedule))
        .route("/scheduled", get(scheduled_post::list_scheduled))
        .route(
            "/scheduled/{id}/cancel",
            axum_post(scheduled_post::cancel_scheduled),
        )
        .with_state(pool.clone());

    // ── Comment routes ───────────────────────────────────────────
    let comment_routes = Router::new()
        .route("/", get(comment::list_comments))
        .route("/", axum_post(comment::create_comment))
        .route("/{id}", get(comment::get_comment))
        .route("/{id}", axum_post(comment::edit_comment))
        .route("/{id}", axum::routing::delete(comment::delete_comment))
        .route("/{id}/lock/{mode}", axum_post(comment::lock_comment))
        .route("/{id}/distinguish", axum_post(comment::distinguish_comment))
        .route("/{id}/answer/{mode}", axum_post(comment::mark_answer))
        .route(
            "/{id}/collapsible/{mode}",
            axum_post(comment::set_comment_collapsible),
        )
        .route("/{id}/bookmark", axum_post(comment::toggle_bookmark))
        .route("/{id}/report", axum_post(comment::report_comment))
        .with_state(pool.clone());

    // ── Community routes ─────────────────────────────────────────
    let community_routes = Router::new()
        .route("/", get(community::list))
        .route("/", axum_post(community::create))
        .route("/by-name/{name}", get(community::get_by_name))
        .route(
            "/retention",
            get(transparency::community_content_retention),
        )
        .route("/banned", get(transparency::banned_communities))
        .route("/{id}", axum_post(community::edit))
        .route("/{id}", axum::routing::delete(community::delete_community))
        .route("/{id}/join", axum_post(community::join))
        .route("/{id}/leave", axum_post(community::leave))
        .route("/{id}/members", get(community::members))
        .route(
            "/{id}/moderators/add/{user_id}",
            axum_post(community::add_moderator),
        )
        .route(
            "/{id}/moderators/remove/{user_id}",
            axum_post(community::remove_moderator),
        )
        .route("/{id}/ban/{user_id}", axum_post(community::ban_user))
        .route("/{id}/unban/{user_id}", axum_post(community::unban_user))
        .route("/{id}/block", axum_post(community::toggle_block))
        .route("/{id}/report", axum_post(community::report_community))
        // A community's open reports, for its moderators (upstream's moderation
        // page, `reports` tab — `app/community/routes.py:1826`).
        .route("/{id}/reports", get(community::community_reports))
        .route("/{id}/settings", get(community_settings::get_settings))
        .route(
            "/{id}/settings",
            axum_post(community_settings::update_settings),
        )
        // RSS feeds the community aggregates. POST for the update too, which is
        // what every other edit in this router does (`edit_post`).
        .route("/{id}/rss-feeds", get(rss_feeds::list_feeds))
        .route("/{id}/rss-feeds", axum_post(rss_feeds::create_feed))
        .route(
            "/{id}/rss-feeds/{feed_id}",
            axum_post(rss_feeds::update_feed),
        )
        .route(
            "/{id}/rss-feeds/{feed_id}",
            axum::routing::delete(rss_feeds::delete_feed),
        )
        .with_state(pool.clone());

    // ── Vote routes ──────────────────────────────────────────────
    let vote_routes = Router::new()
        .route("/post", axum_post(voting::vote_post))
        .route("/comment", axum_post(voting::vote_comment))
        .route("/post/{id}", get(voting::get_post_votes))
        .route("/comment/{id}", get(voting::get_comment_votes))
        .with_state(pool.clone());

    // ── User/Profile routes ──────────────────────────────────────
    let user_routes = Router::new()
        .route("/banned", get(transparency::banned_users))
        .route("/users/me/oauth", get(oauth::connect_oauth_get))
        .route(
            "/user/connect_oauth",
            get(oauth::connect_oauth_get).post(oauth::connect_oauth_post),
        )
        .route("/languages/interface", get(profile::interface_languages))
        .route("/users/{username}", get(profile::get_profile))
        .route("/users/{username}/follow", axum_post(profile::follow_user))
        .route(
            "/users/{username}/unfollow",
            axum_post(profile::unfollow_user),
        )
        .route("/users/{username}/followers", get(profile::list_followers))
        .route("/users/{username}/following", get(profile::list_following))
        .route("/users/{username}/block", axum_post(profile::block_user))
        .route("/users/{username}/report", axum_post(profile::report_user))
        .route("/users/me/profile", axum_post(profile::update_profile))
        .route("/users/me/settings", get(profile::get_settings))
        .route("/users/me/settings", axum_post(profile::update_settings))
        .route("/users/me/avatar", axum_post(profile::upload_avatar))
        .route("/users/me/cover", axum_post(profile::upload_cover))
        .with_state(pool.clone());

    // ── Notification routes ──────────────────────────────────────
    let notification_routes = notification::router();

    // ── Reaction routes ──────────────────────────────────────────
    let reaction_routes = Router::new()
        .route("/", axum_post(reaction::react))
        .route("/{target_type}/{id}", get(reaction::get_reactions))
        .with_state(pool.clone());

    // ── Poll routes ──────────────────────────────────────────────
    let poll_routes = Router::new()
        .route("/", axum_post(poll::create))
        .route("/vote", axum_post(poll::vote))
        .route("/{post_id}", get(poll::get_poll_results))
        .with_state(pool.clone());

    // ── Favorite routes ──────────────────────────────────────────
    let favorite_routes = Router::new()
        .route("/", axum_post(favorite::toggle_favorite))
        .route("/", get(favorite::list_favorites))
        .with_state(pool.clone());

    // ── Tag routes ───────────────────────────────────────────────
    let tag_routes = Router::new()
        .route("/", get(tag::list))
        .route("/", axum_post(tag::create))
        .route("/cloud", get(tag::cloud_global))
        .route("/cloud/{kind}/{category_id}", get(tag::cloud_scoped))
        .route("/{name}/posts", get(tag::get_posts))
        .with_state(pool.clone());

    // ── Event routes ─────────────────────────────────────────────
    let event_routes = Router::new()
        .route("/", get(event::list))
        .route("/", axum_post(event::create))
        .with_state(pool.clone());

    // ── Search routes ────────────────────────────────────────────
    let search_routes = Router::new()
        .route("/", get(search::search))
        .route("/suggest", get(search::suggest))
        .with_state(pool.clone());

    // ── Chat routes ──────────────────────────────────────────────
    let chat_routes = chat::router();

    // ── Media routes ─────────────────────────────────────────────
    let media_routes = Router::new()
        .route("/", axum_post(media::upload))
        .route("/", get(media::list_media))
        .route("/{id}", axum::routing::delete(media::delete_media))
        .route("/community", axum_post(media::upload_community_media))
        .with_state(pool.clone());

    // ── Video routes ─────────────────────────────────────────────
    let video_routes = Router::new()
        .route("/", axum_post(video::upload))
        .with_state(pool.clone());

    // ── Modlog routes ────────────────────────────────────────────
    let modlog_routes = Router::new()
        .route("/", get(modlog::list))
        .route("/{id}", get(modlog::get_entry))
        .with_state(pool.clone());

    // ── Admin routes ─────────────────────────────────────────────
    let admin_routes = Router::new()
        .route("/settings", get(admin::get_settings))
        .route("/settings", axum_post(admin::update_settings))
        .route("/users", get(admin::list_users))
        .route("/users/{id}/ban", axum_post(admin::ban_user))
        // pyfedi v1.9.0: an admin can mint a reset link for any local account.
        .route(
            "/user/{id}/reset_password",
            axum_post(admin::reset_user_password),
        )
        .route("/users/{id}/role", axum_post(admin::change_role))
        .route("/users/{id}", axum::routing::delete(admin::delete_user))
        .route("/reports", get(admin::list_reports))
        .route("/reports/{id}/resolve", axum_post(admin::resolve_report))
        .route("/communities", get(admin::list_communities))
        .route(
            "/communities/{id}",
            axum::routing::delete(admin::delete_community),
        )
        .route("/instances", get(admin::list_instances))
        .route(
            "/instances/health",
            axum_post(admin::monitor_instances),
        )
        .route("/instances/{id}/trust", axum_post(admin::trust_instance))
        .route(
            "/registration/approve/{id}",
            axum_post(admin::approve_registration),
        )
        .route(
            "/registration/deny/{id}",
            axum_post(admin::deny_registration),
        )
        // Runs the RSS sweep now instead of waiting for the ticker.
        .route("/rss/run", axum_post(rss_feeds::run_now))
        .with_state(pool.clone());

    // ── Instance/Federation routes ───────────────────────────────
    let instance_routes = Router::new()
        .route("/", get(instance::list_instances))
        .route("/{domain}", get(instance::get_instance))
        .route("/{domain}/block", axum_post(instance::block_instance))
        .route("/{domain}/unblock", axum_post(instance::unblock_instance))
        .route("/blocks", get(instance::list_blocked_instances))
        .with_state(pool.clone());

    // ── Hashtag routes ───────────────────────────────────────────
    let hashtag_routes = Router::new()
        .route("/trending", get(hashtag::trending))
        .route("/search", get(hashtag::search))
        .with_state(pool.clone());

    // ── User settings routes ─────────────────────────────────────
    let user_settings_routes = Router::new()
        .route("/", get(user_settings::get_settings))
        .route("/", axum_post(user_settings::update_settings))
        .with_state(pool.clone());

    // ── ActivityPub routes ───────────────────────────────────────
    let ap_routes = activitypub::router();

    // ── RSS routes ───────────────────────────────────────────────
    let rss_routes = Router::new()
        .route("/community/{name}", get(rss::community_feed))
        .route("/user/{username}", get(rss::user_feed))
        .with_state(pool.clone());

    // ── Assemble API routes ──────────────────────────────────────
    let api_routes = Router::new()
        .route("/health", get(health))
        .nest("/auth", auth_routes)
        .nest("/posts", post_routes)
        .nest("/comments", comment_routes)
        .nest("/communities", community_routes)
        .merge(user_routes)
        .nest("/votes", vote_routes)
        .nest("/notifications", notification_routes)
        .nest("/reactions", reaction_routes)
        .nest("/polls", poll_routes)
        .nest("/favorites", favorite_routes)
        .nest("/tags", tag_routes)
        .nest("/events", event_routes)
        .nest("/search", search_routes)
        .nest("/chat", chat_routes)
        .nest("/media", media_routes)
        .nest("/video", video_routes)
        .nest("/modlog", modlog_routes)
        .nest("/admin", admin_routes)
        // `/admin/users/auto_ban` (pyfedi v1.9.0).
        .nest("/admin", auto_ban::router())
        .nest("/instances", instance_routes)
        // `main/routes.py:1315` serves `/statistics` as a page; this is that
        // page's query. A sibling of `/instances`, not a child of it: the
        // reference URL has no `instances` segment.
        .route("/statistics", get(instance::statistics))
        .nest("/hashtags", hashtag_routes)
        .nest("/settings", user_settings_routes)
        .merge(totp::router())
        .nest("/alpha", alpha_site_comm::router())
        .nest("/alpha", alpha_user_reply::router())
        .nest("/alpha", blocklist::router())
        .nest("/feeds", feed::router())
        // pyfedi's `/blocklists` pages, as JSON for the SPA (v1.9.0).
        .merge(blocklist::web_router())
        .nest("/topics", topic::router())
        .nest("/domains", domain::router())
        .nest(
            "/alpha",
            alpha_post_pm::router().nest("/private_message", private_message::router()),
        )
        .with_state(pool.clone());

    // Upstream's web auth blueprint is mounted at `/auth` (Flask). The SPA's
    // API twin lives under `/api/auth`; mount the browser-visible paths too so
    // `/auth/login`, OIDC and OAuth callbacks resolve exactly as upstream.
    let web_auth_routes = Router::new()
        .route("/auth/register", get(oauth::register_page).post(auth::register))
        .route("/auth/login", get(oauth::login_page).post(auth::login))
        .route("/auth/login/totp", axum_post(totp::login_totp))
        .route("/auth/logout", get(oauth::logout_page).post(auth::logout))
        .route("/auth/reset-password-request", axum_post(auth::reset_password_request))
        .route("/auth/reset-password", axum_post(auth::reset_password))
        .route("/auth/verify-email-request", axum_post(auth::verify_email_request))
        .route("/auth/verify-email", axum_post(auth::verify_email))
        .route("/auth/me", get(auth::me))
        .route("/auth/oidc_login", get(oauth::oidc_login))
        .route("/auth/oidc_connect", get(oauth::oidc_connect))
        .route("/auth/oidc_authorize", get(oauth::oidc_authorize))
        .route("/auth/oidc_connect_callback", get(oauth::oidc_connect_callback))
        .route("/auth/discord_login", get(oauth::discord_login))
        .route("/auth/discord_connect", get(oauth::discord_connect))
        .route("/auth/discord_authorize", get(oauth::discord_authorize))
        .route("/auth/discord_connect_callback", get(oauth::discord_connect_callback))
        .with_state(pool.clone());

    // ── Assemble full app ────────────────────────────────────────
    let app = Router::new()
        .nest("/api", api_routes)
        .merge(web_auth_routes)
        .merge(lemmy_compat::router())
        .merge(ap_routes)
        .merge(rss_routes)
        .route("/sitemap.xml", get(sitemap::sitemap_xml))
        .route("/anoobis", get(anoobis::anoobis))
        // The verification email's link (pyfedi app/auth/routes.py:187).
        .route("/verify_email/{token}", get(auth::verify_email_link))
        .fallback_service(get(|uri: axum::http::Uri| async move {
            // An unrouted /api path must never answer with the SPA shell. This estate has shipped
            // that trap four times (gravity, whitebois, stash-box, shortwave) and every time it made
            // a wrong answer look like a working page; the estate gate now asks every hostname for
            // /api/__probe_no_such_route__ and fails on HTML.
            if uri.path() == "/api" || uri.path().starts_with("/api/") {
                return axum::response::IntoResponse::into_response((
                    axum::http::StatusCode::NOT_FOUND,
                    [(axum::http::header::CONTENT_TYPE, "application/json")],
                    r#"{"error":{"code":"not_found","message":"No such API route."}}"#,
                ));
            }
            serve_frontend(uri).await
        }))
        .with_state(pool.clone())
        // Same URL, two audiences: a browser gets the SPA shell for the paths
        // that ActivityPub also owns, the fediverse gets the actor.
        // Federation policy first (inner), then the HTML negotiation (outer):
        // a browser asking for `text/html` on `/post/1` is answered with the SPA
        // shell before the policy ever sees the request, while every other
        // client meets the refusal. Reversing these two lines would turn the
        // site's own pages off along with its documents — `federation::is_ap_path`
        // lists the dual paths for exactly this reason.
        .layer(axum::middleware::from_fn(federation::policy))
        .layer(axum::middleware::from_fn(negotiate_html))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        );


    app
}

async fn negotiate_html(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    let wants_html = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.contains("text/html"))
        .unwrap_or(false);

    // `/c/{name}`, `/u/{name}`, `/post/{id}` and `/comment/{id}` exactly: two slashes,
    // nothing after the name or the id. The last two are the documents this instance
    // *publishes* — `post_to_page` writes `{base}/post/{id}` as the object's own `id`
    // (`activitypub.rs:434`), which is what a peer reads and dereferences — and `/u/{name}`
    // is the profile page as well as the actor. Sub-resources stay ActivityPub for everyone.
    let path = req.uri().path();
    let is_spa_page = ["/c/", "/u/", "/post/", "/comment/"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
        && path.matches('/').count() == 2;

    if wants_html && is_spa_page && req.method() == axum::http::Method::GET {
        // The SPA reads `location.pathname` itself, so the shell is all the
        // server owes it — and it must be the uncompiled-settings path: a
        // cacheable index.html would pin the browser to the previous build.
        // The request's own URI is passed through so `serve_frontend`'s
        // route table decides the status: `/c/meta` is a page, `/comment/7`
        // is not (the SPA has no comment route) and answers 404.
        return serve_frontend(req.uri().clone())
            .await
            .into_response();
    }

    next.run(req).await
}

/// Serve the built frontend (Leptos CSR output) from `frontend/dist`,
/// falling back to `index.html` for client-side routes.
async fn serve_frontend(uri: axum::http::Uri) -> axum::response::Response {
    serve_frontend_dist(std::path::Path::new("frontend/dist"), uri).await
}

/// The paths `frontend/src/app.rs` gives the SPA a route for. A path outside
/// this list renders the client's `NotFound` view, so the shell is answered
/// with 404: answering 200 to every unknown path is a soft 404, and to a
/// crawler every typo and stale link is then a page (polaris-qa's invented
/// `/qa-404-<hex>` probe files exactly that row, measured 2026-12-19).
///
/// This table must match the router's. A route added to `app.rs` and missed
/// here answers 404 to a real page — visible at once in the browser — while a
/// route left behind after removal answers 200 with a not-found view, which is
/// the same soft 404 again. `is_spa_route_agrees_with_the_router` in the tests
/// reads `app.rs` so the two cannot drift silently.
fn is_spa_route(path: &str) -> bool {
    const STATIC: &[&str] = &[
        "/",
        "/communities",
        "/submit",
        "/login",
        "/register",
        "/tags",
        "/about",
        "/statistics",
        "/search",
        "/reset_password",
    ];
    if STATIC.contains(&path) {
        return true;
    }
    // One parameter segment, nothing after it: /c/:name, /u/:name, /post/:id,
    // /tags/:name. `/post/1/extra` is not a page the SPA has.
    let mut segs = path.trim_start_matches('/').split('/');
    let head = segs.next().unwrap_or("");
    let param = segs.next().unwrap_or("");
    let rest = segs.next();
    rest.is_none() && matches!(head, "c" | "u" | "post" | "tags") && !param.is_empty()
}

async fn serve_frontend_dist(
    dist: &std::path::Path,
    uri: axum::http::Uri,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    let path = uri.path().trim_start_matches('/');

    // The shell writes `/pkg/pyfedi.js?v=<build>`; a request carrying that stamp
    // is asking for a specific build and may be cached forever. Anything else is
    // a bare URL whose bytes change under a stable name, so it must revalidate.
    let versioned = uri
        .query()
        .map(|q| q.split('&').any(|pair| pair.starts_with("v=")))
        .unwrap_or(false);

    if path.is_empty() {
        // Root -> index.html. Never cacheable: it is the pointer to the hashed
        // asset URLs, and a cached copy pins a browser to the previous build.
        return serve_file(dist.join("index.html"), false)
            .await
            .into_response();
    }

    let file = dist.join(path);
    if file.is_file() {
        return serve_file(file, versioned).await.into_response();
    }

    // SPA fallback: a route the client knows serves index.html with 200; a
    // path it has no route for serves the same shell so the client renders its
    // NotFound view, but with the 404 status the document actually is.
    let mut shell = serve_file(dist.join("index.html"), false).await;
    if !is_spa_route(uri.path()) {
        *shell.status_mut() = axum::http::StatusCode::NOT_FOUND;
    }
    shell.into_response()
}

/// `versioned` means the request named a build (`?v=...`), so these exact bytes
/// will never change under that URL.
///
/// The assets have **stable names** — `pyfedi.js`, not `pyfedi.<hash>.js` — and
/// with no `Cache-Control` at all, Cloudflare's edge default by extension kept
/// the previous build for **four hours**: after shipping a new stylesheet, the
/// origin had 21 KB and the public URL served 6.7 KB with
/// `cf-cache-status: HIT, age: 2134`. A deploy that nobody can see is a deploy
/// that looks like it failed, so the policy is explicit now.
async fn serve_file(path: std::path::PathBuf, versioned: bool) -> axum::response::Response {
    use axum::http::{header, StatusCode};
    use axum::response::IntoResponse;

    let cache_control = if versioned {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };

    // Read bytes, not a String: the type map below has always known about
    // .wasm, but `read_to_string` fails on any file that is not valid UTF-8 —
    // and a real .wasm is full of bytes that are not. The deployed SPA fetches
    // pyfedi_bg.wasm and could never have loaded: the file existed, the content
    // type was right, and every request for it was answered 404.
    if let Ok(body) = tokio::fs::read(&path).await {
        let content_type = match path.extension().and_then(|e| e.to_str()) {
            Some("html") => "text/html; charset=utf-8",
            Some("js") => "application/javascript",
            Some("css") => "text/css",
            Some("wasm") => "application/wasm",
            _ => "application/octet-stream",
        };
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, content_type),
                (header::CACHE_CONTROL, cache_control),
            ],
            body,
        )
            .into_response();
    }

    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "text/plain")],
        "Not found",
    )
        .into_response()
}

async fn health() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "version": "1.7.0",
        "name": "PieFed-RS"
    }))
}

// ── Bind address ────────────────────────────────────────────────
pub fn bind_addr(default_port: u16) -> SocketAddr {
    match std::env::var("BIND_ADDR") {
        Ok(raw) if !raw.trim().is_empty() => raw.trim().parse().unwrap_or_else(|e| {
            eprintln!("BIND_ADDR must be host:port (e.g. 127.0.0.1:8021), got {raw:?}: {e}");
            std::process::exit(1);
        }),
        _ => SocketAddr::from(([0, 0, 0, 0], default_port)),
    }
}

#[cfg(test)]
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_health_response() {
        let resp = health().await;
        let value = resp.0;
        assert_eq!(value["status"], "ok");
        assert_eq!(value["version"], "1.7.0");
    }

    /// One test, not two: `BIND_ADDR` is process environment, and cargo runs the
    /// tests in a binary on parallel threads, so two env-mutating tests would
    /// race each other and fail for reasons unrelated to the code.
    #[test]
    fn bind_addr_defaults_to_all_interfaces_and_honours_an_explicit_address() {
        std::env::remove_var("BIND_ADDR");
        assert_eq!(
            bind_addr(8021).to_string(),
            "0.0.0.0:8021",
            "unset must keep local runs on every interface, as before"
        );

        std::env::set_var("BIND_ADDR", "127.0.0.1:8021");
        assert_eq!(
            bind_addr(9999).to_string(),
            "127.0.0.1:8021",
            "BIND_ADDR carries the whole address, port included — the deployment \
             sets it so the app is not publicly reachable, and PORT must not \
             override the port half of it"
        );

        std::env::set_var("BIND_ADDR", "  127.0.0.1:8022  ");
        assert_eq!(bind_addr(9999).to_string(), "127.0.0.1:8022");

        std::env::remove_var("BIND_ADDR");
    }

    /// A deploy must be **visible**.
    ///
    /// The assets have stable names, and with no `Cache-Control` at all the edge
    /// cached by extension for four hours — so shipping a new stylesheet left the
    /// public URL serving the previous one (`cf-cache-status: HIT, age: 2134`)
    /// while the origin had the new bytes. The stamp in the URL is what makes
    /// "deployed" and "visible" the same event, so the policy has to follow it:
    /// a stamped URL is immutable, a bare one revalidates.
    #[tokio::test]
    async fn serve_file_cache_policy_follows_the_build_stamp() {
        use axum::http::header;

        let dir = std::env::temp_dir().join(format!("piefed-cache-{}", std::process::id()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let js = dir.join("pyfedi.js");
        tokio::fs::write(&js, b"export default 1;").await.unwrap();

        let stamped = serve_file(js.clone(), true).await;
        assert_eq!(
            stamped.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable",
            "a URL naming one build can never change under that name"
        );

        let bare = serve_file(js, false).await;
        assert_eq!(
            bare.headers()[header::CACHE_CONTROL],
            "no-cache",
            "a bare asset URL changes under a stable name, so it must revalidate"
        );
    }

    /// The deployed SPA cannot start without its wasm. A .wasm file is not valid
    /// UTF-8, which is why reading it as a String answered 404 for a file that
    /// was sitting right there — and why the content-type arm for .wasm below
    /// never ran once.
    #[tokio::test]
    async fn serve_file_serves_binary_assets_not_only_utf8() {
        let dir = std::env::temp_dir().join(format!("piefed-serve-file-{}", std::process::id()));
        tokio::fs::create_dir_all(&dir).await.unwrap();

        // wasm magic, then 0x80/0xff: a lone continuation byte and an invalid
        // lead byte. Real .wasm files are full of both.
        let wasm = dir.join("app_bg.wasm");
        tokio::fs::write(
            &wasm,
            [0x00u8, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0x80, 0xff],
        )
        .await
        .unwrap();
        let resp = serve_file(wasm, false).await;
        assert_eq!(
            resp.status(),
            200,
            "a .wasm is not UTF-8 and must still be served"
        );
        assert_eq!(
            resp.headers()[axum::http::header::CONTENT_TYPE],
            "application/wasm"
        );

        let js = dir.join("app.js");
        tokio::fs::write(&js, b"export default 1;").await.unwrap();
        assert_eq!(
            serve_file(js, false).await.headers()[axum::http::header::CONTENT_TYPE],
            "application/javascript"
        );

        assert_eq!(
            serve_file(dir.join("missing.wasm"), false).await.status(),
            404,
            "and a file that is genuinely absent is still a 404"
        );

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    /// A typo must not be answered as a page.
    ///
    /// polaris-qa invents one path per site (`/qa-404-<hex>`) and files the
    /// site when it answers 200 with a not-found view. This app answered every
    /// unknown path with index.html and 200, so a mistyped or stale link was a
    /// page to a crawler. The shell is still the body — the client's NotFound
    /// view is a route like any other — but the status says 404, and the paths
    /// the SPA does have stay 200.
    #[tokio::test]
    async fn the_shell_answers_404_to_paths_the_spa_has_no_route_for() {
        use axum::http::header;

        let dist = std::env::temp_dir().join(format!("piefed-spa-{}", std::process::id()));
        tokio::fs::create_dir_all(&dist).await.unwrap();
        tokio::fs::write(
            dist.join("index.html"),
            b"<!DOCTYPE html><title>shell</title>",
        )
        .await
        .unwrap();

        for path in [
            "/",
            "/communities",
            "/submit",
            "/login",
            "/register",
            "/tags",
            "/tags/space",
            "/about",
            "/statistics",
            "/search",
            "/reset_password",
            "/c/meta",
            "/u/demo",
            "/post/1",
        ] {
            let resp = serve_frontend_dist(&dist, axum::http::Uri::from_static(path)).await;
            assert_eq!(resp.status(), 200, "{path} is an SPA route and must stay 200");
        }

        for path in [
            "/qa-404-611ac9",
            "/post/1/extra",
            "/c",
            "/c/meta/x",
            "/comment/7",
            "/admin",
            "/u/demo/settings",
        ] {
            let resp = serve_frontend_dist(&dist, axum::http::Uri::from_static(path)).await;
            assert_eq!(
                resp.status(),
                404,
                "{path} is not an SPA route: a typo must not answer 200"
            );
            assert_eq!(
                resp.headers()[header::CONTENT_TYPE],
                "text/html; charset=utf-8",
                "the 404 is still the shell, so the client renders NotFound"
            );
        }
        let _ = tokio::fs::remove_dir_all(&dist).await;
    }

    /// The route table above is a copy of `frontend/src/app.rs`'s router, and a
    /// copy that has drifted is how a real page starts answering 404. Read the
    /// router source and compare it to `is_spa_route` path for path: every
    /// `<Route path=path!("...")>` becomes a sample URL, and every one of them
    /// must be a route here, with no static route in the table missing from
    /// the router.
    #[test]
    fn is_spa_route_agrees_with_the_router() {
        let app = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../frontend/src/app.rs"),
        )
        .expect("frontend/src/app.rs must be readable from the backend package");
        let mut from_router: Vec<String> = Vec::new();
        for line in app.lines() {
            let Some(rest) = line.split("path!(").nth(1) else {
                continue;
            };
            let Some(lit) = rest.split('"').nth(1) else {
                continue;
            };
            let sample = if lit == "/*any" {
                "/qa-404-611ac9".to_string()
            } else if lit.contains(':') {
                // "/c/:name" -> "/c/sample": a parameter is one segment.
                let mut s = lit.to_string();
                for part in lit.split('/') {
                    if part.starts_with(':') {
                        s = s.replacen(part, "sample", 1);
                    }
                }
                s
            } else {
                lit.to_string()
            };
            from_router.push(sample);
        }
        assert!(
            from_router.len() >= 10,
            "the router parse found only {from_router:?} — the markup changed shape"
        );
        for sample in &from_router {
            let expected = sample != "/qa-404-611ac9";
            assert_eq!(
                is_spa_route(sample),
                expected,
                "router path {sample} disagrees with the backend's SPA route table"
            );
        }
        for static_path in [
            "/",
            "/communities",
            "/submit",
            "/login",
            "/register",
            "/tags",
            "/about",
            "/statistics",
            "/search",
            "/reset_password",
        ] {
            assert!(
                from_router.iter().any(|p| p == static_path),
                "{static_path} is in the backend's table but not in the router"
            );
        }
    }
}
