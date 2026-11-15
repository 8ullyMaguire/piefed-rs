//! Whether this host federates, and what a refused ActivityPub request answers.
//!
//! The estate declares federation per site in `~/code/estate/estate.toml`
//! (`[site.capabilities] federation = []` for every member today) and nginx
//! follows the declaration: `estate-federation-off.conf` answers the six
//! ActivityPub paths with the estate's JSON envelope. The declaration is the
//! single source of truth; the edge is one reader of it.
//!
//! This module is the *other* reader, because the edge alone was not enough.
//! Measured 2026-11-11 on the live host:
//!
//! ```text
//! GET /.well-known/nodeinfo             404 application/json   (edge refuses)
//! GET /inbox                            404 application/json   (edge refuses)
//! GET /u/alvaro          Accept: */*    200 application/activity+json  ← the app
//! GET /post/1            Accept: */*    200 application/activity+json  ← the app
//! GET /comment/1         Accept: */*    200 application/activity+json  ← the app
//! ```
//!
//! The vhost proxies `location ^~ /post/` to the app so permalinks work, and
//! `negotiate_html` serves the SPA shell only when the client asks for
//! `text/html`; every other client — curl, a crawler, a peer that reads a post's
//! `id` and dereferences it — got a real ActivityPub document from a host whose
//! declaration says it publishes none. That is the same shape as the
//! `/actors/{handle}` leak the edge's own header describes: the refusal list
//! knows the spec's paths, and the app serves its own.
//!
//! So the app refuses too, with the same envelope, from one place. The switch is
//! `FEDERATION`:
//!
//! * `off` (or empty)  → refuse, with the edge's envelope;
//! * anything else, including unset → serve exactly as before.
//!
//! Unset means **on** deliberately: a bare `cargo run` and the test suite must
//! exercise the ActivityPub machinery, and upstream federates unless told not
//! to. The deployment is where "off" belongs, and the deploy script writes it
//! from `estate.toml`'s `federation = []` — a declaration change, not a
//! hand-edited unit file. Defaulting the other way would have made this switch
//! the reason two ActivityPub tests stopped testing anything.

use axum::{
    body::Body,
    http::{Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

/// The envelope the edge answers with
/// (`/etc/nginx/snippets/estate-federation-off.conf`), byte for byte.
///
/// Identical on purpose: a peer, or a script that checks the estate's
/// federation gate, must not be able to tell which of the two layers refused —
/// the answer is the policy's, not the implementation's.
pub const REFUSAL_BODY: &str =
    r#"{"error":{"code":"not_found","message":"This site does not federate."}}"#;

/// Does this host serve ActivityPub? Read from `FEDERATION`.
///
/// Read per call rather than cached: it is one `getenv` against a table of a
/// few dozen entries, and a cached copy would make the unit/env combination the
/// only way to see a change.
pub fn declared() -> bool {
    parse_setting(std::env::var("FEDERATION").ok().as_deref())
}

/// The parsing half, pure so it can be tested without touching the process
/// environment (which every test in the binary shares).
fn parse_setting(raw: Option<&str>) -> bool {
    match raw {
        // Unset is "on": upstream federates unless told otherwise, and the
        // deployment states its policy explicitly (see the module docs).
        None => true,
        Some(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "off" | "none" | "false" | ""
        ),
    }
}

/// The refusal every ActivityPub door answers when the host does not federate.
pub fn refusal() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        REFUSAL_BODY,
    )
        .into_response()
}

/// Is this path part of the ActivityPub surface?
///
/// Two kinds live here, and the middleware's position explains why they can be
/// listed together:
///
/// * **document paths** — `/.well-known/webfinger`, `/.well-known/host-meta`,
///   `/.well-known/nodeinfo`, `/nodeinfo/*`, `/inbox`, and the collections under
///   `/u/{name}/`, `/c/{name}/`, `/post/{id}/`;
/// * **dual paths** — `/u/{name}`, `/c/{name}`, `/post/{id}`, `/comment/{id}`,
///   which serve the SPA shell to a browser and a document to everyone else.
///
/// The middleware runs *inside* `negotiate_html`, so a dual path only reaches it
/// when the client did not ask for HTML. A browser that did ask has already been
/// answered with the shell and never gets here — which is what keeps every page
/// of this site working while its documents are refused.
pub fn is_ap_path(path: &str) -> bool {
    const EXACT: [&str; 5] = [
        "/.well-known/webfinger",
        "/.well-known/host-meta",
        "/.well-known/nodeinfo",
        "/inbox",
        "/quote_boost_auth",
    ];
    if EXACT.contains(&path) {
        return true;
    }
    if path.starts_with("/nodeinfo/") {
        return true;
    }

    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    if segments.iter().any(|s| s.is_empty()) {
        return false;
    }
    match segments[0] {
        // `/u/{name}` and `/u/{name}/{collection}`; the collections the actor
        // advertises are `inbox`, `outbox`, `followers`, `following`.
        "u" => {
            (segments.len() == 2 && !segments[1].is_empty())
                || (segments.len() == 3
                    && matches!(segments[2], "inbox" | "outbox" | "followers" | "following"))
        }
        // `/c/{name}` and the four collections a community advertises.
        "c" => {
            (segments.len() == 2 && !segments[1].is_empty())
                || (segments.len() == 3
                    && matches!(
                        segments[2],
                        "inbox" | "outbox" | "followers" | "featured" | "moderators"
                    ))
        }
        // `/b/{name}` is a shared blocklist actor (pyfedi v1.9.0) and the five
        // collections it advertises: inbox, outbox, followers, following, moderators.
        "b" => {
            (segments.len() == 2 && !segments[1].is_empty())
                || (segments.len() == 3
                    && matches!(
                        segments[2],
                        "inbox" | "outbox" | "followers" | "following" | "moderators"
                    ))
        }
        // `/post/{id}` is the id every published post carries, plus the two
        // collections `post_to_page` advertises on it.
        "post" => {
            (segments.len() == 2 && segments[1].parse::<i64>().is_ok())
                || (segments.len() == 3
                    && segments[1].parse::<i64>().is_ok()
                    && matches!(segments[2], "replies" | "context"))
        }
        // `/comment/{id}` — the id `reply_to_note` publishes for a reply.
        "comment" => segments.len() == 2 && segments[1].parse::<i64>().is_ok(),
        _ => false,
    }
}

/// Refuse the ActivityPub surface when the site does not federate.
///
/// Placed inside `negotiate_html` in `lib.rs` — see `is_ap_path` for why the
/// order is load-bearing.
pub async fn policy(req: Request<Body>, next: Next) -> Response {
    if !declared() && is_ap_path(req.uri().path()) {
        return refusal();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_paths_are_covered() {
        for path in [
            "/.well-known/webfinger",
            "/.well-known/host-meta",
            "/.well-known/nodeinfo",
            "/nodeinfo/2.0",
            "/nodeinfo/2.1.json",
            "/inbox",
            "/quote_boost_auth",
            "/u/alvaro",
            "/u/alvaro/inbox",
            "/u/alvaro/outbox",
            "/u/alvaro/followers",
            "/u/alvaro/following",
            "/c/meta",
            "/c/meta/inbox",
            "/c/meta/featured",
            "/c/meta/moderators",
            "/post/1",
            "/post/1/replies",
            "/post/1/context",
            "/comment/7",
        ] {
            assert!(is_ap_path(path), "{path} must be refused when federation is off");
        }
    }

    #[test]
    fn the_site_itself_is_not_the_surface() {
        for path in [
            "/",
            "/api/posts",
            "/api/votes/post/1",
            "/communities",
            "/c/meta/posts",       // not a collection the actor advertises
            "/u/alvaro/settings",  // not one either
            "/post/abc",           // not an id
            "/post/1/edit",        // not one of the two advertised collections
            "/comment/new",
            "/statistics",
            "/tags/meta",
            "/about",
        ] {
            assert!(!is_ap_path(path), "{path} must keep working with federation off");
        }
    }

    #[test]
    fn the_switch_reads_what_the_deploy_writes() {
        assert!(!parse_setting(Some("off")));
        assert!(!parse_setting(Some(" off ")));
        assert!(!parse_setting(Some("OFF")));
        assert!(!parse_setting(Some("")));
        assert!(parse_setting(Some("activitypub")));
        // Unset — a bare `cargo run`, and every unit test of the AP machinery.
        assert!(parse_setting(None));
    }

    #[test]
    fn the_refusal_is_the_edges_answer() {
        assert!(REFUSAL_BODY.contains("This site does not federate."));
        assert!(REFUSAL_BODY.starts_with(r#"{"error":{"code":"not_found""#));
    }
}
