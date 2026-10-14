//! Guards the one failure mode that made this whole suite look broken.
//!
//! `ferrisfeed-backend` defaults to port 8006, and an *unrelated* service holds
//! that port on the build host. Test runs that did not set `PIEFED_TEST_URL`
//! therefore asserted against the wrong application and reported ~120 API
//! failures that were not bugs — every target red, for a repo that was green.
//!
//! Two guards, in order of how cheaply they catch it:
//!   1. `PIEFED_TEST_URL` has no default in any test file. A run that does not
//!      set it panics at the first helper call, naming the variable.
//!   2. This file. It asks the server who it is and fails first with the answer,
//!      so "pointed at the wrong thing" is reported as exactly that instead of
//!      as a hundred unrelated assertions failing.
//!
//! Run it on its own to check a URL before a full run:
//!
//!   PIEFED_TEST_URL=http://localhost:8099 cargo test -p ferrisfeed-tests \
//!     --test t0_server_identity_tests

use reqwest;
use serde_json::Value;

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on \
         purpose: the binary defaults to port 8006, which an unrelated service \
         holds on the build host, so a defaulted run silently tests the wrong \
         server and reports API failures that are not bugs.",
    )
}

fn start_hint() -> String {
    format!(
        "Start one first:\n\n    \
         DATABASE_URL=\"postgres://piefed@127.0.0.1:5455/piefed\" \\\n    \
         JWT_SECRET=dev-secret-change-me PORT=8099 \\\n    \
         ~/.cache/cargo-target/debug/ferrisfeed-backend &\n\n    \
         then run the suite with PIEFED_TEST_URL=http://localhost:8099\n    \
         (migrations run on startup; remember `touch backend/src/main.rs` after \
         adding one)"
    )
}

#[tokio::test]
async fn the_server_under_test_identifies_as_piefed_rs() {
    let url = base_url();
    let resp = reqwest::Client::new()
        .get(format!("{}/api/health", url))
        .send()
        .await
        .unwrap_or_else(|e| {
            panic!(
                "PIEFED_TEST_URL={} is not reachable: {}\n\n{}",
                url,
                e,
                start_hint()
            )
        });

    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or_else(|e| {
        panic!(
            "{} answered {} with a non-JSON body ({}). That is not \
             ferrisfeed-backend.\n\n{}",
            url,
            status,
            e,
            start_hint()
        )
    });

    assert_eq!(
        status,
        200,
        "{} answered {}: {}. That is not ferrisfeed-backend.\n\n{}",
        url,
        status,
        body,
        start_hint()
    );
    assert_eq!(
        body["name"].as_str(),
        Some("PieFed-RS"),
        "the server at {} says it is {:?}, not PieFed-RS. Every test in this \
         suite asserts against piefed-rs routes, so a run against another \
         service reports it as ~120 broken endpoints instead of one wrong \
         URL.\n\n{}",
        url,
        body["name"],
        start_hint()
    );
}

/// The alpha API is piefed-rs's parity surface; if `/api/health` ever loses its
/// `name`, this still catches a foreign server. Concord — the service that
/// holds port 8006 — answers 404 here.
#[tokio::test]
async fn the_alpha_api_is_present() {
    let url = base_url();
    let resp = reqwest::Client::new()
        .get(format!("{}/api/alpha/post/list?max=1", url))
        .send()
        .await
        .unwrap_or_else(|e| panic!("GET {}/api/alpha/post/list failed: {}", url, e));

    assert_eq!(
        resp.status(),
        200,
        "GET {}/api/alpha/post/list answered {}. A 404 here means the server is \
         not ferrisfeed-backend.\n\n{}",
        url,
        resp.status(),
        start_hint()
    );
}
