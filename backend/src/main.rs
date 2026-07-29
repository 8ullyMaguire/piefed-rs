use axum::{routing::{get, post as axum_post}, Router, Json};
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use tower_http::cors::{Any, CorsLayer};
use tower_sessions::{Expiry, MemoryStore, SessionManagerLayer};
use tracing_subscriber;
use serde_json::{json, Value};

mod activitypub;
mod auth;
mod chat;
mod comment;
mod community;
mod community_settings;
mod config;
pub mod db;
mod event;
mod favorite;
mod hashtag;
mod instance;
mod media;
mod modlog;
mod notification;
mod poll;
mod post;
mod post_move;
mod profile;
mod reaction;
mod rss;
mod scheduled_post;
mod search;
mod tag;
mod user_settings;
mod video;
mod voting;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    dotenvy::dotenv().ok();

    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://localhost/pyfedi".to_string());

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("Failed to connect to Postgres");

    sqlx::migrate!("../migrations")
        .run(&pool)
        .await
        .expect("Failed to run migrations");

    let session_store = MemoryStore::default();
    let session_layer = SessionManagerLayer::new(session_store)
        .with_secure(false)
        .with_expiry(Expiry::OnInactivity(time::Duration::hours(24)));

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let chat_state = chat::new_chat_state();

    let api_routes = Router::new()
        .route("/health", get(health))
        // Auth
        .route("/auth/register", axum_post(auth::register))
        .route("/auth/login", axum_post(auth::login))
        // Communities
        .route("/communities", get(community::list))
        .route("/communities", axum_post(community::create))
        .route("/communities/:id/settings", get(community_settings::get_settings))
        .route("/communities/:id/settings", axum_post(community_settings::update_settings))
        // Posts
        .route("/posts", get(post::list))
        .route("/posts", axum_post(post::create))
        .route("/posts/move", axum_post(post_move::move_post))
        // Voting
        .route("/vote", axum_post(voting::vote))
        // Comments
        .route("/comments", get(comment::list))
        .route("/comments", axum_post(comment::create))
        // Reactions
        .route("/reactions", axum_post(reaction::react))
        .route("/reactions", get(reaction::list))
        // Polls
        .route("/polls", axum_post(poll::create))
        .route("/polls/vote", axum_post(poll::vote))
        // Hashtags
        .route("/hashtags/trending", get(hashtag::trending))
        .route("/hashtags/search", get(hashtag::search))
        // Search
        .route("/search", get(search::search))
        // Tags
        .route("/tags", get(tag::list))
        .route("/tags", axum_post(tag::create))
        // Events
        .route("/events", get(event::list))
        .route("/events", axum_post(event::create))
        // Media
        .route("/media", axum_post(media::upload))
        .route("/media", get(media::list))
        // Video
        .route("/video", axum_post(video::upload))
        // Notifications
        .route("/notifications", get(notification::list))
        .route("/notifications/:id/read", axum_post(notification::mark_read))
        .route("/notifications/read-all", axum_post(notification::mark_all_read))
        // User settings
        .route("/settings", get(user_settings::get_settings))
        .route("/settings", axum_post(user_settings::update_settings))
        // Modlog
        .route("/modlog", get(modlog::list))
        // Instance blocking
        .route("/admin/instance/block", axum_post(instance::block))
        .route("/admin/instance/unblock/:domain", get(instance::unblock))
        .route("/admin/instance/blocks", get(instance::list_blocks))
        // Profiles
        .route("/user/:username", get(profile::get_profile))
        .route("/user/:username/follow", axum_post(profile::follow))
        .route("/user/:username/unfollow", axum_post(profile::unfollow))
        .route("/user/settings/profile", axum_post(profile::update_profile))
        // Favorites
        .route("/favorites", axum_post(favorite::toggle_favorite))
        .route("/favorites", get(favorite::list_favorites))
        // Scheduled posts
        .route("/posts/schedule", axum_post(scheduled_post::schedule))
        .route("/posts/scheduled", get(scheduled_post::list_scheduled))
        .route("/posts/scheduled/:id/cancel", axum_post(scheduled_post::cancel_scheduled))
        .with_state(pool.clone());

    let ap_routes = Router::new()
        .route("/user/:username", get(activitypub::actor))
        .route("/community/:name", get(activitypub::community_actor))
        .route("/.well-known/webfinger", get(activitypub::webfinger))
        .with_state(pool.clone());

    let rss_routes = Router::new()
        .route("/community/:name/rss", get(rss::community_feed))
        .with_state(pool.clone());

    let chat_routes = Router::new()
        .route("/ws", get(chat::ws_handler))
        .route("/conversations", axum_post(chat::create_conversation))
        .route("/messages", axum_post(chat::send_message))
        .route("/messages/:conversation_id", get(chat::list_messages))
        .with_state(chat_state);

    let app = Router::new()
        .route("/", get(hello))
        .nest("/api", api_routes)
        .nest("/api/chat", chat_routes)
        .nest("/", ap_routes)
        .nest("/", rss_routes)
        .layer(cors)
        .layer(session_layer);

    let addr = SocketAddr::from(([0, 0, 0, 0], 8080));
    tracing::info!("Server running on {}", addr);
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn hello() -> &'static str {
    "Hello from pyfedi-rs!"
}

async fn health() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "version": "1.7.0",
        "name": "pyfedi-rs"
    }))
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
}
