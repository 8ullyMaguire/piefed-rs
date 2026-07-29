use axum::{routing::{get, post as axum_post}, Router, Json};
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use tower_http::cors::{Any, CorsLayer};
use tower_sessions::{Expiry, MemoryStore, SessionManagerLayer};
use tracing_subscriber;
use serde_json::{json, Value};

mod auth;
mod comment;
mod community;
mod config;
pub mod db;
mod event;
mod hashtag;
mod instance;
mod media;
mod modlog;
mod notification;
mod poll;
mod post;
mod reaction;
mod search;
mod tag;
mod user_settings;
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

    let app = Router::new()
        .route("/", get(hello))
        .route("/api/health", get(health))
        // Auth
        .route("/api/auth/register", axum_post(auth::register))
        .route("/api/auth/login", axum_post(auth::login))
        // Communities
        .route("/api/communities", get(community::list))
        .route("/api/communities", axum_post(community::create))
        // Posts
        .route("/api/posts", get(post::list))
        .route("/api/posts", axum_post(post::create))
        // Voting
        .route("/api/vote", axum_post(voting::vote))
        // Comments
        .route("/api/comments", get(comment::list))
        .route("/api/comments", axum_post(comment::create))
        // Reactions
        .route("/api/reactions", axum_post(reaction::react))
        .route("/api/reactions", get(reaction::list))
        // Polls
        .route("/api/polls", axum_post(poll::create))
        .route("/api/polls/vote", axum_post(poll::vote))
        // Hashtags
        .route("/api/hashtags/trending", get(hashtag::trending))
        .route("/api/hashtags/search", get(hashtag::search))
        // Search
        .route("/api/search", get(search::search))
        // Tags
        .route("/api/tags", get(tag::list))
        .route("/api/tags", axum_post(tag::create))
        // Events
        .route("/api/events", get(event::list))
        .route("/api/events", axum_post(event::create))
        // Media
        .route("/api/media", axum_post(media::upload))
        .route("/api/media", get(media::list))
        // Notifications
        .route("/api/notifications", get(notification::list))
        .route("/api/notifications/:id/read", axum_post(notification::mark_read))
        .route("/api/notifications/read-all", axum_post(notification::mark_all_read))
        // User settings
        .route("/api/settings", get(user_settings::get_settings))
        .route("/api/settings", axum_post(user_settings::update_settings))
        // Modlog
        .route("/api/modlog", get(modlog::list))
        // Instance blocking
        .route("/api/admin/instance/block", axum_post(instance::block))
        .route("/api/admin/instance/unblock/:domain", get(instance::unblock))
        .route("/api/admin/instance/blocks", get(instance::list_blocks))
        .with_state(pool)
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
        "version": "1.4.0",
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
        assert_eq!(value["version"], "1.4.0");
    }
}
