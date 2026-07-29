use axum::{routing::{get, post as axum_post}, Router, Json};
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use tower_http::cors::{Any, CorsLayer};
use tower_sessions::{Expiry, MemoryStore, SessionManagerLayer};
use tracing_subscriber;
use serde_json::{json, Value};

mod auth;
mod community;
mod config;
pub mod db;
mod post;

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

    // Run migrations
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
        .route("/api/auth/register", axum_post(auth::register))
        .route("/api/auth/login", axum_post(auth::login))
        .route("/api/communities", get(community::list))
        .route("/api/communities", axum_post(community::create))
        .route("/api/posts", get(post::list))
        .route("/api/posts", axum_post(post::create))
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
        "version": "1.0.0",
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
        assert_eq!(value["version"], "1.0.0");
    }
}
