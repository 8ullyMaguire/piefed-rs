#![recursion_limit = "512"]
use axum::{
    routing::{get, post as axum_post},
    Json, Router,
};
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use tower_http::cors::{Any, CorsLayer};
// Sessions not needed — using JWT auth
// use tower_sessions::{Expiry, MemoryStore, SessionManagerLayer};
use serde_json::{json, Value};
use tracing_subscriber;

mod activitypub;
mod admin;
mod alpha_post_pm;
mod alpha_site_comm;
mod alpha_user_reply;
mod auth;
mod auth_middleware;
mod chat;
mod comment;
mod community;
mod community_settings;
mod config;
pub mod db;
mod domain;
mod error;
mod event;
mod favorite;
mod feed;
mod hashtag;
mod http_signature;
mod instance_health;
mod instance;
mod lemmy_compat;
mod markdown;
mod media;
mod mentions;
mod modlog;
mod notification;
mod poll;
mod post;
mod post_move;
mod private_message;
mod profile;
mod reaction;
mod rss;
mod rss_feeds;
mod rss_ingest;
mod scheduled_post;
mod search;
mod send_queue;
mod tag;
mod topic;
mod user_settings;
mod video;
mod voting;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    dotenvy::dotenv().ok();

    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/piefed".to_string());

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    // pyfedi creates this instance's own row at init. Without it the site-wide
    // posting warning has nowhere to live (`WHERE domain = $1` matches nothing,
    // and an empty result reads as "not configured"), federation cannot resolve
    // the local instance by domain, and the instance lists have to guess which
    // row is local by id. Not fatal: an instance with no row still serves, it
    // just cannot be configured as itself.
    let local_domain = config::stored_domain();
    match instance::ensure_local_instance(&pool, &local_domain).await {
        Ok(id) => tracing::info!("local instance row ready: {local_domain} (id {id})"),
        Err(e) => tracing::error!("could not create the local instance row: {e}"),
    }

    // Stamp the local instance on rows written before the write paths stamped
    // it. A NULL instance_id is not "local" to any of the instance filters
    // upstream writes -- `NULL NOT IN (...)` is NULL -- so until this runs, a
    // reader who blocked any instance sees every pre-existing local post and
    // reply as if it came from a blocked place. Idempotent, so it is safe on
    // every boot.
    match post::backfill_local_instances(&pool).await {
        Ok(()) => tracing::info!("local instance stamped on rows that carried none"),
        Err(e) => tracing::error!("could not backfill local instance ids: {e}"),
    }

    // CORS configured inline on the final router

    // ── Auth routes ──────────────────────────────────────────────
    let auth_routes = Router::new()
        .route("/register", axum_post(auth::register))
        .route("/login", axum_post(auth::login))
        .route("/logout", axum_post(auth::logout))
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
        .nest("/instances", instance_routes)
        .nest("/hashtags", hashtag_routes)
        .nest("/settings", user_settings_routes)
        .nest("/alpha", alpha_site_comm::router())
        .nest("/alpha", alpha_user_reply::router())
        .nest("/feeds", feed::router())
        .nest("/topics", topic::router())
        .nest("/domains", domain::router())
        .nest(
            "/alpha",
            alpha_post_pm::router().nest("/private_message", private_message::router()),
        )
        .with_state(pool.clone());

    // ── Assemble full app ────────────────────────────────────────
    let app = Router::new()
        .nest("/api", api_routes)
        .merge(lemmy_compat::router())
        .merge(ap_routes)
        .merge(rss_routes)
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
        .layer(axum::middleware::from_fn(negotiate_html))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        );

    let port: u16 = std::env::var("PORT")
        .unwrap_or_else(|_| "8006".to_string())
        .parse()
        .expect("PORT must be a valid u16");
    // BIND_ADDR lets a deployment keep the app on loopback and leave nginx as
    // the only public listener (the pattern every other service on the deploy
    // host uses), without which the app is reachable directly on whatever the
    // LAN can route to. Unset means 0.0.0.0 — local dev unchanged.
    let addr = bind_addr(port);
    tracing::info!("PieFed-RS server running on {}", addr);
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(e) => {
            // A bare `.unwrap()` here produces "called Result::unwrap() on an
            // Err value: Os { code: 98, ... }" with no mention of the port or
            // what to do — and the default port (8006) is already held by an
            // unrelated service on the build host, so this fires on a plain
            // `cargo run`. Name the port and the fix instead.
            let hint = if e.kind() == std::io::ErrorKind::AddrInUse {
                format!(
                    " — port {port} is already in use; another process holds it \
                     (set PORT to a free port, e.g. PORT=8099)"
                )
            } else {
                String::new()
            };
            tracing::error!("could not bind {addr}: {e}{hint}");
            std::process::exit(1);
        }
    };
    // ── RSS feed ticker ──────────────────────────────────────────
    // pyfedi runs `rss_feeds()` under celery beat. There is no task queue in
    // this build, so a plain interval task takes its place — same rules, same
    // function the admin endpoint calls. `RSS_TICK_SECONDS=0` disables it (the
    // endpoint still works), which is what the test suite sets so a run cannot
    // have real HTTP fetches happening behind it.
    let tick_seconds: u64 = std::env::var("RSS_TICK_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    if tick_seconds > 0 {
        let tick_pool = pool.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(tick_seconds));
            interval.tick().await; // the first tick is immediate; wait a period
            loop {
                interval.tick().await;
                match rss_ingest::process_due_feeds(&tick_pool, 25, None).await {
                    Ok(summary) if summary.feeds_due > 0 => tracing::info!(
                        "rss: {} due, {} ok, {} failed, {} posts",
                        summary.feeds_due,
                        summary.feeds_ok,
                        summary.feeds_failed,
                        summary.posts_created
                    ),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("rss tick failed: {}", e),
                }
            }
        });
    }

    // ── Instance health ticker ───────────────────────────────────
    // pyfedi refreshes every remote instance from celery beat's maintenance batch
    // (`app/cli.py` → `monitor_healthy_instances`,
    // `app/shared/tasks/maintenance.py:530`): nodeinfo discovery, then nodeinfo,
    // then the site's own registration policy into `liability`. There is no task
    // queue in this build, so an interval task takes its place — the same function
    // the admin endpoint calls, exactly as the RSS and send-queue tickers do.
    //
    // Until this existed, `instance.failures`, `.dormant`, `.gone_forever` and
    // `.liability` had READERS and NO WRITER anywhere in the port: the send queue's
    // dormant/410 handling and two admin listings all consulted fields nothing could
    // set, so a remote instance could never become dormant and `liability` could only
    // ever be whatever a hand-written SQL statement left behind.
    //
    // `INSTANCE_TICK_SECONDS=0` disables it (the endpoint still works), which is what
    // the test suite sets so a run cannot make real HTTP requests to real domains
    // behind it. The scheme override exists for the same reason (see the module docs).
    let instance_tick: u64 = std::env::var("INSTANCE_TICK_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3600);
    if instance_tick > 0 {
        let instance_pool = pool.clone();
        let scheme = std::env::var("INSTANCE_FETCH_SCHEME").unwrap_or_else(|_| "https".to_string());
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(instance_tick));
            interval.tick().await; // the first tick is immediate; wait a period
            loop {
                interval.tick().await;
                match instance_health::monitor_healthy_instances(&instance_pool, &scheme).await {
                    Ok(outcome) if outcome.considered > 0 => tracing::info!(
                        "instance_health: {} considered, {} discovered, {} refreshed, {} failed, {} liability, {} banned",
                        outcome.considered,
                        outcome.discovered,
                        outcome.refreshed,
                        outcome.failed,
                        outcome.liability,
                        outcome.banned
                    ),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("instance_health tick failed: {}", e),
                }
            }
        });
    }

    // ── Outbound delivery ticker ─────────────────────────────────
    // pyfedi drains SendQueue from a cron command every five minutes
    // (`app/cli.py:963`, `CronJobLog(frequency=timedelta(minutes=5))`) and runs
    // its send-queue cleanup in the same maintenance pass. There is no task queue
    // in this build, so an interval task takes its place — the same function the
    // admin endpoint calls, exactly as the RSS ticker does.
    //
    // Until this existed, NOTHING called the drain: outbound federation happened
    // only if an admin happened to request `GET /admin/drain-send-queue`, so a
    // local post reached its community's remote followers never.
    //
    // `SEND_QUEUE_TICK_SECONDS=0` disables it (the endpoint still works), which is
    // what the test suite sets so a run cannot make real HTTP requests behind it.
    let send_tick: u64 = std::env::var("SEND_QUEUE_TICK_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    if send_tick > 0 {
        let send_pool = pool.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(send_tick));
            interval.tick().await; // the first tick is immediate; wait a period
            loop {
                interval.tick().await;
                match send_queue::drain_send_queue(&send_pool).await {
                    Ok(outcome) if outcome.attempted > 0 => tracing::info!(
                        "send_queue: {} attempted, {} sent, {} retried, {} dropped, {} deferred",
                        outcome.attempted,
                        outcome.sent,
                        outcome.retried,
                        outcome.dropped,
                        outcome.deferred
                    ),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("send_queue tick failed: {}", e),
                }
                match send_queue::cleanup_sent_rows(&send_pool).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!("send_queue: removed {n} delivered rows past retention"),
                    Err(e) => tracing::warn!("send_queue cleanup failed: {}", e),
                }
            }
        });
    }

    axum::serve(listener, app.into_make_service())
        .await
        .unwrap();
}

/// A browser and a fediverse client can ask for the same URL and expect
/// different things — real PieFed answers HTML to one and ActivityPub JSON to
/// the other, and this instance has to do the same because `/c/{name}` is both a
/// page and a community actor.
///
/// Without this, `/c/general` in a browser rendered
/// `{"error":"Not found: Community 'general' not found"}` as the entire
/// document: the API's raw error, served where a page should be.
///
/// Only the exact paths the SPA owns are negotiated. Sub-resources
/// (`/c/x/outbox`, `/c/x/followers`, `/u/x/inbox`) stay ActivityPub whoever
/// asks, and only a browser — one that explicitly accepts `text/html` — is
/// redirected: an AP client sends `application/activity+json`, and a `fetch`
/// from the SPA itself sends `*/*`.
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
        return serve_frontend(axum::http::Uri::from_static("/"))
            .await
            .into_response();
    }

    next.run(req).await
}

/// Serve the built frontend (Leptos CSR output) from `frontend/dist`,
/// falling back to `index.html` for client-side routes.
async fn serve_frontend(uri: axum::http::Uri) -> axum::response::Response {
    use axum::response::IntoResponse;

    let dist = std::path::Path::new("frontend/dist");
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

    // SPA fallback: any unknown path serves index.html
    serve_file(dist.join("index.html"), false)
        .await
        .into_response()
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

/// The address to bind, from `BIND_ADDR` when it is set and parseable.
///
/// `BIND_ADDR` takes a full `host:port` (`127.0.0.1:8021`), matching the
/// environment of every other service on the deploy host, and defaults to
/// `0.0.0.0:PORT` so local runs are unchanged. A **malformed** value is a hard
/// error rather than a silent fallback: a deployment that asked for loopback and
/// got 0.0.0.0 because of a typo has no symptom until something reaches it, and
/// "the app is reachable from the LAN" is not a failure anyone notices from the
/// inside.
fn bind_addr(default_port: u16) -> SocketAddr {
    match std::env::var("BIND_ADDR") {
        Ok(raw) if !raw.trim().is_empty() => raw.trim().parse().unwrap_or_else(|e| {
            eprintln!("BIND_ADDR must be host:port (e.g. 127.0.0.1:8021), got {raw:?}: {e}");
            std::process::exit(1);
        }),
        _ => SocketAddr::from(([0, 0, 0, 0], default_port)),
    }
}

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
}
