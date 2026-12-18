//! `/anoobis` anti-bot proof-of-work page (`app/main/routes.py:1425-1454`).
//!
//! v1.9.8 (70e1cb7e) caches valid responses for 10 minutes and the script
//! reads `next` from the query string instead of interpolating it server-side.
//! Our page carries a fixed empty nonce because the SPA backend has no Flask
//! nonce/CSP machinery.

use axum::extract::Query;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

const TEMPLATE: &str = include_str!("anoobis.html");

#[derive(Debug, Deserialize)]
pub struct AnoobisQuery {
    pub next: Option<String>,
}

fn difficulty(env: &str, default: i32) -> i32 {
    std::env::var(env)
        .ok()
        .and_then(|v| v.trim().parse::<i32>().ok())
        .unwrap_or(default)
}

pub async fn anoobis(Query(q): Query<AnoobisQuery>) -> Response {
    let Some(next) = q.next else {
        return Response::new(axum::body::Body::from(""));
    };
    // Upstream: only local absolute paths (no protocol-relative, no /\).
    if !next.starts_with('/') || next.starts_with("//") || next.starts_with("/\\") {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Anoobis error: invalid next {next:?}"),
        )
            .into_response();
    }
    let desktop = difficulty("ANOOBIS_DIFFICULTY_DESKTOP", 19);
    let mobile = difficulty("ANOOBIS_DIFFICULTY_MOBILE", 12);
    let html = TEMPLATE
        .replace(
            "{{ url_for('static', filename='js/scripts.js', changed=getmtime('js/scripts.js')) }}",
            "/static/js/scripts.js",
        )
        .replace("{{ nonce }}", "")
        .replace("{{ diff_desktop }}", &desktop.to_string())
        .replace("{{ diff_mobile }}", &mobile.to_string());
    let mut response = Response::new(axum::body::Body::from(html));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        "text/html; charset=utf-8"
            .parse()
            .expect("content type"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        "public, max-age=600".parse().expect("cache control"),
    );
    response
}
