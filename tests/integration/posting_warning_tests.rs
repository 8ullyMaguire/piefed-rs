//! The posting warning: the text a moderator writes must reach the poster.
//!
//! pyfedi `app/community/routes.py` flashes, on the create-post page:
//!     community.posting_warning_override or community.posting_warning
//! and then, separately, `community.instance.posting_warning`. Both can appear;
//! the override *replaces* the community's own text rather than adding to it.
//!
//! The port had the opposite of this: `community.posting_warning` was BOOLEAN
//! (pyfedi's is `db.Column(db.String(512))`), so a moderator could set it to
//! `true` and no message existed to show anybody. This file tests the behaviour
//! that replaces that: a moderator writes text, a poster reads it, in order.
//!
//! WHY THIS IS ONE LONG TEST AND NOT EIGHT SMALL ONES
//! Every case below reads or writes *the local instance row*, and there is
//! exactly one of those in a database. Cargo runs tests in parallel threads by
//! default, so eight tests would each set and restore that row and fail each
//! other for reasons that have nothing to do with the code under test. The
//! shared global is the reason for the shape; the sequence is the test.
//!
//! Requires a running server at PIEFED_TEST_URL (no default) and DATABASE_URL:
//! it writes the instance warning directly in SQL, because there is no admin API
//! for instance settings in the port yet (pyfedi sets it in `app/admin/routes.py`).
//!
//! Run with:
//!   PIEFED_TEST_URL=http://localhost:8099 PORT=8099 DATABASE_URL=postgres://... \
//!     cargo test -p ferrisfeed-tests --test posting_warning_tests -- --test-threads=1

use reqwest;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::{SystemTime, UNIX_EPOCH};

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running ferrisfeed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on \
         purpose: the binary defaults to port 8006, which an unrelated service \
         holds on the build host, so a defaulted run silently tests the wrong \
         server and reports API failures that are not bugs.",
    )
}

/// The test database. Required, like `PIEFED_TEST_URL` and for the same reason.
///
/// The fallback here used to be `postgres://piefed@localhost:5432/piefed` — the
/// **deployed** instance's own URL. The integration targets register users,
/// create communities and post, so on any host whose Postgres trusts local
/// connections a run without this variable set would have written test data into
/// the live database. It failed loudly on the deployment only because that role
/// needs a password (`28P01 password authentication failed`) — the failure was
/// the accident that protected production, not a guarantee.
fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        panic!(
            "DATABASE_URL must point at a throwaway database, not the deployed one: \
             the integration tests write. There is no default on purpose — the previous \
             fallback was the deployed instance's URL, so a run on the deployment host \
             without this set would have written test users and communities into the live \
             database. Use e.g. postgres://piefed@127.0.0.1:5455/piefed_test"
        )
    })
}

async fn pool() -> PgPool {
    let url = database_url();
    PgPool::connect(&url).await.expect("db connect")
}

fn unique(suffix: &str) -> String {
    // The clock alone is not enough: two threads can read the same tick under a coarse clock,
    // and a duplicate name is a 500 from the unique index rather than a readable test failure
    // (observed as `community_name_key`, "Database error"). The counter makes uniqueness within
    // this process a property of the code rather than of the clock's resolution.
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{}_{}_{:x}_{}",
        suffix,
        std::process::id(),
        ts as u64,
        N.fetch_add(1, Ordering::Relaxed)
    )
}

async fn register_and_get_token(client: &reqwest::Client, suffix: &str) -> (String, String) {
    let username = unique(suffix);
    let resp = client
        .post(&format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@test.com", username),
            "password": "pass123456"
        }))
        .send()
        .await
        .expect("register failed");
    assert!(
        resp.status().is_success(),
        "register failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("register non-JSON");
    let token = body["token"]
        .as_str()
        .expect("no token in register response")
        .to_string();
    (username, token)
}

async fn create_community(client: &reqwest::Client, token: &str, suffix: &str) -> (i64, String) {
    let name = unique(suffix);
    let resp = client
        .post(&format!("{}/api/communities", base_url()))
        .header("Authorization", format!("Bearer {}", token))
        .json(&json!({
            "name": &name,
            "title": format!("Warning test community {}", suffix),
            "description": "posting warning test"
        }))
        .send()
        .await
        .expect("create community failed");
    assert!(
        resp.status().is_success(),
        "create community failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );
    let body: Value = resp.json().await.expect("create community non-JSON");
    let id = body["id"].as_i64().expect("no community id");
    (id, name)
}

/// `GET /api/communities/by-name/{name}` — the community detail response.
///
/// Note the path: `/api/communities/{id}` is POST (edit) and DELETE only, so a
/// GET there answers 405. The detail endpoint is by name.
async fn get_community(client: &reqwest::Client, name: &str) -> Value {
    let resp = client
        .get(&format!("{}/api/communities/by-name/{}", base_url(), name))
        .send()
        .await
        .expect("GET community failed");
    assert_eq!(
        resp.status(),
        200,
        "GET community by name not 200: {}",
        resp.text().await.unwrap_or_default()
    );
    resp.json().await.expect("GET community non-JSON")
}

/// The same warnings as the *alpha* view serves, which is what the frontend
/// reads for a community page (`GET /api/alpha/community?id=`).
async fn get_alpha_community(client: &reqwest::Client, id: i64) -> Value {
    let resp = client
        .get(&format!("{}/api/alpha/community?id={}", base_url(), id))
        .send()
        .await
        .expect("GET alpha community failed");
    assert_eq!(resp.status(), 200, "GET alpha community not 200");
    resp.json().await.expect("GET alpha community non-JSON")
}

fn alpha_warnings_of(community: &Value) -> Vec<String> {
    community["community_view"]["community"]["posting_warnings"]
        .as_array()
        .expect("community_view.community.posting_warnings must be an array")
        .iter()
        .map(|v| v.as_str().expect("warning must be a string").to_string())
        .collect()
}

/// The warnings a poster would be shown, as strings (the field is a list).
fn warnings_of(community: &Value) -> Vec<String> {
    community["posting_warnings"]
        .as_array()
        .expect("posting_warnings must be an array")
        .iter()
        .map(|v| v.as_str().expect("warning must be a string").to_string())
        .collect()
}

async fn update_settings(
    client: &reqwest::Client,
    token: &str,
    community_id: i64,
    body: Value,
) -> reqwest::Response {
    client
        .post(&format!(
            "{}/api/communities/{}/settings",
            base_url(),
            community_id
        ))
        .header("Authorization", format!("Bearer {}", token))
        .json(&body)
        .send()
        .await
        .expect("POST settings failed")
}

/// The local site's instance row, found the way the ActivityPub code finds it.
async fn local_instance_warning(pool: &PgPool) -> String {
    let domain = std::env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string());
    sqlx::query_scalar::<_, String>("SELECT posting_warning FROM instance WHERE domain = $1")
        .bind(&domain)
        .fetch_one(pool)
        .await
        .expect("local instance row must exist")
}

async fn set_instance_warning(pool: &PgPool, domain: &str, warning: &str) {
    sqlx::query("UPDATE instance SET posting_warning = $1 WHERE domain = $2")
        .bind(warning)
        .bind(domain)
        .execute(pool)
        .await
        .expect("setting an instance warning must work");
}

const COMMUNITY_TEXT: &str = "Read the pinned rules before posting";
const OVERRIDE_TEXT: &str = "This community is for photographs only";
const INSTANCE_TEXT: &str = "Site policy: no AI-generated content";

/// A moderator can now *set* what the app already resolves, shows and filters on.
///
/// `EditCommunityRequest` had no field for these and the UPDATE did not touch the
/// columns, so the whole resolved-warning path was fed only by SQL: a green
/// `posting_warning_tests` proved the rendering of a value the application could
/// not produce. This walks the round trip that was missing — set through the API,
/// resolved by both surfaces, override wins, override clearable — because the
/// write path is where a "the feature exists" claim is actually testable.
#[tokio::test]
async fn a_moderator_can_set_the_warning_the_app_resolves() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "pwsetter").await;
    let (cid, name) = create_community(&client, &token, "pwsetting").await;

    assert!(
        warnings_of(&get_community(&client, &name).await).is_empty(),
        "a brand new community has nothing configured"
    );

    let edit = |body: Value| {
        let client = client.clone();
        let token = token.clone();
        async move {
            let resp = client
                .post(&format!("{}/api/communities/{}", base_url(), cid))
                .header("Authorization", format!("Bearer {}", token))
                .json(&body)
                .send()
                .await
                .expect("edit community failed");
            let status = resp.status();
            let out: Value = resp.json().await.unwrap_or(Value::Null);
            assert!(
                status.is_success(),
                "edit with {body} failed ({status}): {out}"
            );
            out
        }
    };

    let edited = edit(json!({
        "posting_warning": "This community is for photographs only",
        "default_hashtag": "photography"
    }))
    .await;
    assert_eq!(
        edited["posting_warnings"],
        json!(["This community is for photographs only"]),
        "the response to the edit must already show the warning it just stored: {edited}"
    );
    assert_eq!(
        edited["default_hashtag"], "photography",
        "and the hashtag a post here is composed with must round-trip: {edited}"
    );

    // The override replaces the warning; both surfaces agree, as they must.
    //
    // Asserted by membership rather than by an exact list: pyfedi's order appends
    // the hosting instance's own site-wide warning after the community's, and this
    // file's fixture sets one on the very row a community's warnings resolve
    // through. An exact-list assertion here passes or fails on whether a sibling
    // test happened to be running — the first run passed on timing, which is worse
    // than failing. What this test is about is which of *its own* two warnings
    // survives.
    const OVERRIDE: &str = "Rule of the day: photographs only";
    const WARNING: &str = "This community is for photographs only";

    edit(json!({ "posting_warning_override": OVERRIDE })).await;
    let core = warnings_of(&get_community(&client, &name).await);
    let alpha = alpha_warnings_of(&get_alpha_community(&client, cid).await);
    assert!(
        core.contains(&OVERRIDE.to_string()),
        "the override must be the warning shown: {core:?}"
    );
    assert!(
        !core.contains(&WARNING.to_string()),
        "the override replaces the community's own warning rather than joining it: {core:?}"
    );
    assert_eq!(
        alpha, core,
        "the two surfaces must resolve this the same way"
    );

    // Clearing it is what the override's `""`-not-NULL shape is for: it falls
    // back to the warning rather than disabling warnings for this community.
    edit(json!({ "posting_warning_override": "" })).await;
    let core = warnings_of(&get_community(&client, &name).await);
    assert!(
        core.contains(&WARNING.to_string()),
        "an empty override is not a clear of the warning underneath it: {core:?}"
    );
    assert!(
        !core.contains(&OVERRIDE.to_string()),
        "and the override is gone once it is cleared: {core:?}"
    );
}

#[tokio::test]
async fn posting_warnings_reach_the_poster_in_pyfedi_order() {
    let client = reqwest::Client::new();
    let pool = pool().await;
    let local_domain = std::env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string());

    // ── Setup, and a note on why the instance warning is saved and restored ──
    // It is a site-wide row shared with every other test and with the running
    // server, so this test puts it back the way it found it before it finishes.
    let original_instance_warning = local_instance_warning(&pool).await;
    set_instance_warning(&pool, &local_domain, "").await;

    let (_user, token) = register_and_get_token(&client, "pwarn").await;
    let (community_id, community_name) = create_community(&client, &token, "pwarn").await;

    // ── 1. A new community warns about nothing ───────────────────────────────
    let community = get_community(&client, &community_name).await;
    assert_eq!(
        community["posting_warning"].as_str(),
        Some(""),
        "a new community's warning must be empty text, not a boolean"
    );
    assert!(
        community["posting_warning"].is_string(),
        "posting_warning must be a string: the column is VARCHAR(512) because it \
         holds the moderator's message, and a boolean cannot"
    );
    assert_eq!(community["posting_warning_override"].as_str(), Some(""));
    assert!(
        warnings_of(&community).is_empty(),
        "nothing set means nothing to show, got {:?}",
        warnings_of(&community)
    );

    // ── 2. The moderator's text round-trips and is shown ─────────────────────
    let resp = update_settings(
        &client,
        &token,
        community_id,
        json!({ "posting_warning": COMMUNITY_TEXT }),
    )
    .await;
    assert!(
        resp.status().is_success(),
        "setting a warning failed ({}): {}",
        resp.status(),
        resp.text().await.unwrap_or_default()
    );

    let community = get_community(&client, &community_name).await;
    assert_eq!(
        community["posting_warning"].as_str(),
        Some(COMMUNITY_TEXT),
        "the moderator's exact text must come back"
    );
    assert_eq!(
        warnings_of(&community),
        vec![COMMUNITY_TEXT.to_string()],
        "the community's own warning is what a poster sees"
    );

    // The frontend reads the alpha view, not this endpoint, so the same warnings
    // must come back from both. Two surfaces that can disagree eventually do.
    let alpha = get_alpha_community(&client, community_id).await;
    assert_eq!(
        alpha_warnings_of(&alpha),
        warnings_of(&community),
        "the community detail endpoint and the alpha community view must agree"
    );
    assert_eq!(
        alpha["community_view"]["community"]["posting_warning"].as_str(),
        Some(COMMUNITY_TEXT),
        "the alpha view must carry the moderator's text for the edit screen"
    );

    // ── 3. The override REPLACES it, it does not join it ─────────────────────
    let resp = update_settings(
        &client,
        &token,
        community_id,
        json!({ "posting_warning_override": OVERRIDE_TEXT }),
    )
    .await;
    assert!(resp.status().is_success(), "setting an override failed");

    let community = get_community(&client, &community_name).await;
    assert_eq!(community["posting_warning"].as_str(), Some(COMMUNITY_TEXT));
    assert_eq!(
        community["posting_warning_override"].as_str(),
        Some(OVERRIDE_TEXT)
    );
    assert_eq!(
        warnings_of(&community),
        vec![OVERRIDE_TEXT.to_string()],
        "pyfedi flashes `override or warning`: one of the two, never both, and \
         the override is the one that wins"
    );

    // ── 4. The instance's warning is appended, whatever the community says ───
    set_instance_warning(&pool, &local_domain, INSTANCE_TEXT).await;

    let community = get_community(&client, &community_name).await;
    assert_eq!(
        warnings_of(&community),
        vec![OVERRIDE_TEXT.to_string(), INSTANCE_TEXT.to_string()],
        "the host instance's warning is shown after the community's, and an \
         override does not suppress it (pyfedi flashes it on its own line)"
    );

    let alpha = get_alpha_community(&client, community_id).await;
    assert_eq!(
        alpha_warnings_of(&alpha),
        vec![OVERRIDE_TEXT.to_string(), INSTANCE_TEXT.to_string()],
        "the alpha view resolves the override and the instance warning the same way"
    );

    // ── 5. Clearing the override falls back to the community's own text ──────
    let resp = update_settings(
        &client,
        &token,
        community_id,
        json!({ "posting_warning_override": "" }),
    )
    .await;
    assert!(
        resp.status().is_success(),
        "clearing an override must be allowed — pyfedi's form validator is \
         `Optional(), Length(min=0, max=512)`, so empty passes"
    );

    let community = get_community(&client, &community_name).await;
    assert_eq!(community["posting_warning_override"].as_str(), Some(""));
    assert_eq!(
        warnings_of(&community),
        vec![COMMUNITY_TEXT.to_string(), INSTANCE_TEXT.to_string()],
        "with the override cleared, the community's own warning returns"
    );

    // ── 6. The site payload carries the instance warning too ─────────────────
    // A client that shows a warning outside a community page has nowhere else to
    // read it from.
    let resp = client
        .get(&format!("{}/api/alpha/site", base_url()))
        .send()
        .await
        .expect("GET site failed");
    assert_eq!(resp.status(), 200, "GET site not 200");
    let site: Value = resp.json().await.expect("site non-JSON");
    assert_eq!(
        site["site"]["posting_warning"].as_str(),
        Some(INSTANCE_TEXT),
        "the site payload must expose the instance's posting warning"
    );

    // ── 7. A community on ANOTHER instance does not inherit this site's ──────
    // The subtle one. `community.instance.posting_warning` is the warning of the
    // instance that HOSTS the community. For a remote community that is the
    // remote instance's row, and its silence must not be filled in with the
    // local site's warning — otherwise every remote community would appear to
    // carry a local policy that has nothing to do with it.
    let remote_domain = "example.org";
    // Create the remote instance if it is not there. This used to be read with
    // `fetch_one(..).expect("must exist")`, which passed on a database that an
    // earlier run had left the row in and failed on a fresh one — a fixture
    // depending on accumulated state, not on the code under test.
    sqlx::query("INSERT INTO instance (domain) VALUES ($1) ON CONFLICT (domain) DO NOTHING")
        .bind(remote_domain)
        .execute(&pool)
        .await
        .expect("creating the remote instance row must work");
    let remote_original: String =
        sqlx::query_scalar("SELECT posting_warning FROM instance WHERE domain = $1")
            .bind(remote_domain)
            .fetch_one(&pool)
            .await
            .expect("the example.org instance row must exist after creating it");
    set_instance_warning(&pool, remote_domain, "").await;

    sqlx::query("UPDATE community SET instance_id = (SELECT id FROM instance WHERE domain = $1) WHERE id = $2")
        .bind(remote_domain)
        .bind(community_id)
        .execute(&pool)
        .await
        .expect("linking a community to a remote instance must work");

    let community = get_community(&client, &community_name).await;
    assert_eq!(
        warnings_of(&community),
        vec![COMMUNITY_TEXT.to_string()],
        "a remote instance with no warning must contribute nothing — the local \
         site's warning is not the remote instance's warning"
    );

    // And when that remote instance DOES have one, that is what is shown.
    set_instance_warning(&pool, remote_domain, "Federated from example.org").await;
    let community = get_community(&client, &community_name).await;
    assert_eq!(
        warnings_of(&community),
        vec![
            COMMUNITY_TEXT.to_string(),
            "Federated from example.org".to_string()
        ],
        "the linked instance's own warning is the one that is shown"
    );

    // The alpha view must tell the same story, and THIS is the case that tells
    // the two lookups apart. A local community's row has instance_id NULL, so a
    // broken join still falls back to the local warning and looks correct; only
    // a community linked to a remote instance can show that the join is doing
    // anything. Found by mutation: `LEFT JOIN instance i ON FALSE` survived every
    // assertion in this file until this one existed.
    let alpha = get_alpha_community(&client, community_id).await;
    assert_eq!(
        alpha_warnings_of(&alpha),
        vec![
            COMMUNITY_TEXT.to_string(),
            "Federated from example.org".to_string()
        ],
        "the alpha view reads the LINKED instance's warning — not the local \
         site's, which is set to something different right now ({INSTANCE_TEXT:?})"
    );

    // …and with that remote instance silent again, the alpha view shows the
    // community's own warning and nothing else, even though the local site has a
    // warning of its own.
    set_instance_warning(&pool, remote_domain, "").await;
    let alpha = get_alpha_community(&client, community_id).await;
    assert_eq!(
        alpha_warnings_of(&alpha),
        vec![COMMUNITY_TEXT.to_string()],
        "a remote instance's silence must not be filled in with the local site's \
         warning on the frontend's surface either"
    );

    // ── 8. Over-long text is refused, not truncated or 500'd ─────────────────
    // The column is VARCHAR(512); without a check this is a database error page.
    let too_long = "x".repeat(513);
    let resp = update_settings(
        &client,
        &token,
        community_id,
        json!({ "posting_warning": &too_long }),
    )
    .await;
    assert_eq!(
        resp.status(),
        422,
        "a 513-character warning must be refused as validation, not accepted into \
         a VARCHAR(512) column"
    );

    // And a body that is too short to be a message (pyfedi: Length(min=3)).
    let resp = update_settings(
        &client,
        &token,
        community_id,
        json!({ "posting_warning": "hi" }),
    )
    .await;
    assert_eq!(
        resp.status(),
        422,
        "a 2-character warning is refused by pyfedi's form validator; empty is \
         how you clear it, not a short string"
    );

    // ── Cleanup: put the shared instance rows back ───────────────────────────
    set_instance_warning(&pool, remote_domain, &remote_original).await;
    set_instance_warning(&pool, &local_domain, &original_instance_warning).await;
    assert_eq!(
        local_instance_warning(&pool).await,
        original_instance_warning,
        "this test must leave the site's own warning as it found it"
    );

    pool.close().await;
}

/// The three text columns this route writes that have a width, at their boundary.
///
/// This began as a reproduction: a 76-character `default_hashtag` sent to
/// `/api/communities/{id}` came back `HTTP 500 {"error":"Database error"}` — Postgres
/// refusing `value too long for type character varying(75)` — for a paste that upstream's
/// form for this same surface (`app/community/forms.py:119`, `Optional(), Length(max=75)`)
/// rejects with a message. The route validated nothing at all, while its sibling
/// `/api/communities/{id}/settings` validates both of its warnings.
///
/// Both halves are asserted because they prove different things: the at-limit case shows the
/// check is a boundary rather than a blanket refusal, and the rejected case also asserts the
/// stored value is UNCHANGED — a rejection that half-wrote would be worse than the 500 it
/// replaced. The widths are the columns' own, read from `information_schema`, not guessed.
#[tokio::test]
async fn the_text_columns_this_route_writes_are_enforced_at_their_boundary() {
    let client = reqwest::Client::new();
    let (_username, token) = register_and_get_token(&client, "widths").await;
    let (cid, name) = create_community(&client, &token, "widths").await;

    let edit = |body: Value| {
        let client = client.clone();
        let token = token.clone();
        async move {
            client
                .post(&format!("{}/api/communities/{}", base_url(), cid))
                .header("Authorization", format!("Bearer {}", token))
                .json(&body)
                .send()
                .await
                .expect("edit community failed")
        }
    };

    // (field, its column width, and the value the column must hold afterwards)
    for (field, width) in [
        ("default_hashtag", 75usize),
        ("posting_warning", 512),
        ("posting_warning_override", 512),
    ] {
        let at_limit = "w".repeat(width);
        let over_limit = "w".repeat(width + 1);

        let resp = edit(json!({ field: at_limit.clone() })).await;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        assert!(
            status.is_success(),
            "{field} of exactly {width} characters is within the column and must be accepted \
             (got {status}): {body}"
        );
        assert_eq!(
            body[field], at_limit,
            "{field} at the limit must round-trip through the response: {body}"
        );

        let resp = edit(json!({ field: over_limit })).await;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        assert_eq!(
            status,
            reqwest::StatusCode::UNPROCESSABLE_ENTITY,
            "{field} one character over the column must be refused as a validation error, not \
             left to Postgres (got {status}): {body}"
        );
        assert!(
            body["error"]
                .as_str()
                .is_some_and(|e| e.contains(field) && e.contains(&width.to_string())),
            "the refusal must name the field and its limit, not a bare database error: {body}"
        );

        // The rejected request must not have written anything.
        let after = get_community(&client, &name).await;
        assert_eq!(
            after[field], at_limit,
            "a refused {field} must leave the previous value in place"
        );
    }
}
