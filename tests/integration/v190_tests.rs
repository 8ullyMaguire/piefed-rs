//! pyfedi **v1.9.0** — shared blocklists, TOTP two-factor, auto-ban.
//!
//! Three features, three subjects, and each test is written as a state machine rather
//! than a single observation: a test that only ever sees the happy path cannot tell
//! "the rule ran" from "the rule was never consulted".
//!
//! | test | what it proves |
//! |---|---|
//! | `blocklist_blocks_its_members_on_behalf_of_a_subscriber` | an account added to a list the user subscribes to becomes a `user_block` with `blocked_via_blocklist`, and removing it takes exactly that block back |
//! | `a_hand_made_block_survives_unsubscribing` | `blocked_via_blocklist` is the discriminator: unsubscribing unblocks what the list gave, never what the user did by hand |
//! | `two_lists_blocking_the_same_account_need_both_to_be_left` | unsubscribing from one of two lists keeps the block the other still justifies |
//! | `totp_enables_then_challenges_then_accepts_and_trusts_the_device` | setup → login asks for a code instead of issuing a token → a wrong code is refused → the right one issues a session → the trusted device skips the challenge next time |
//! | `auto_ban_adopts_a_followed_instances_ban_and_undo_reverses_it` | the keyword filter gates the adoption, the ban lands locally, the marker records which instance caused it, and that instance's `Undo` takes it back |
//!
//! Run against a live server:
//!
//! ```text
//! PIEFED_TEST_URL=http://localhost:8099 DATABASE_URL=postgres://piefed:...@localhost:5432/piefed \
//!   cargo test --package ferrisfeed-tests --test v190_tests -- --test-threads=1
//! ```

use reqwest;
use serde_json::{json, Value};
use sqlx::PgPool;

fn base_url() -> String {
    std::env::var("PIEFED_TEST_URL").expect(
        "PIEFED_TEST_URL must point at a running piefed-backend, e.g. \
         PIEFED_TEST_URL=http://localhost:8099 PORT=8099. There is no default on purpose.",
    )
}

fn unique(suffix: &str) -> String {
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

fn host_header() -> String {
    base_url().replace("https://", "").replace("http://", "")
}

async fn pool() -> PgPool {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at the test database");
    PgPool::connect(&url)
        .await
        .expect("connect to the test database")
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .expect("build the http client")
}

// ---------------------------------------------------------------------------
// Local fixtures
// ---------------------------------------------------------------------------

struct Local {
    username: String,
    token: String,
    id: i64,
}

async fn register(client: &reqwest::Client, db: &PgPool, suffix: &str) -> Local {
    let username = unique(suffix);
    let password = "piefed-test-pw-1";
    let resp = client
        .post(format!("{}/api/auth/register", base_url()))
        .json(&json!({
            "username": &username,
            "email": format!("{}@example.org", username),
            "password": password
        }))
        .send()
        .await
        .expect("register failed");
    assert!(resp.status().is_success(), "register: {}", resp.status());
    let resp = client
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({"username": username, "password": password}))
        .send()
        .await
        .expect("login failed");
    let body: Value = resp.json().await.expect("login returned no json");
    let token = body["token"].as_str().expect("no token").to_string();
    let id: i64 = sqlx::query_scalar(r#"SELECT id FROM "user" WHERE user_name = $1"#)
        .bind(&username)
        .fetch_one(db)
        .await
        .expect("find the registered user");
    Local {
        username,
        token,
        id,
    }
}

async fn make_admin(db: &PgPool, user_id: i64) {
    let role_id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM role WHERE LOWER(name) = 'admin' LIMIT 1")
            .fetch_optional(db)
            .await
            .expect("look for the Admin role");
    let role_id = match role_id {
        Some(id) => id,
        None => sqlx::query_scalar("INSERT INTO role (name) VALUES ('Admin') RETURNING id")
            .fetch_one(db)
            .await
            .expect("create the Admin role"),
    };
    sqlx::query("INSERT INTO user_role (user_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
        .bind(user_id)
        .bind(role_id)
        .execute(db)
        .await
        .expect("grant the admin role");
}

/// Whether `blocker` has a `user_block` on `blocked`, and where the block came from.
async fn block_row(db: &PgPool, blocker: i64, blocked: i64) -> Option<bool> {
    sqlx::query_scalar(
        "SELECT blocked_via_blocklist FROM user_block WHERE user_id = $1 AND blocked_id = $2",
    )
    .bind(blocker)
    .bind(blocked)
    .fetch_optional(db)
    .await
    .expect("read the block")
}

// ---------------------------------------------------------------------------
// A remote instance, its signer, and the inbox a peer drives
// ---------------------------------------------------------------------------

struct Remote {
    url: String,
    user_id: i64,
    instance_id: i64,
    domain: String,
    private_pem: String,
    key_id: String,
}

async fn register_remote(db: &PgPool, suffix: &str) -> Remote {
    let (private_pem, public_pem) = generate_keypair();
    let name = unique(suffix);
    let domain = format!("{}.remote.example", name);
    let url = format!("https://{}/u/{}", domain, name);
    let instance_id: i64 = sqlx::query_scalar(
        "INSERT INTO instance (domain, posting_warning) VALUES ($1, '') RETURNING id",
    )
    .bind(&domain)
    .fetch_one(db)
    .await
    .expect("create the remote's instance row");
    let user_id: i64 = sqlx::query_scalar(
        r#"INSERT INTO "user" (user_name, ap_profile_id, public_key, ap_id, ap_inbox_url, instance_id)
           VALUES ($1, $2, $3, $2, $4, $5) RETURNING id"#,
    )
    .bind(&name)
    .bind(&url)
    .bind(&public_pem)
    .bind(format!("{}/inbox", url))
    .bind(instance_id)
    .fetch_one(db)
    .await
    .expect("register the remote actor");
    sqlx::query("INSERT INTO ap_key (actor_url, private_key, public_key) VALUES ($1, '', $2)")
        .bind(&url)
        .bind(&public_pem)
        .execute(db)
        .await
        .expect("publish the remote actor's key");
    Remote {
        key_id: format!("{url}#main-key"),
        url,
        user_id,
        instance_id,
        domain,
        private_pem,
    }
}

fn generate_keypair() -> (String, String) {
    let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
    let pkey = openssl::pkey::PKey::from_rsa(rsa).unwrap();
    (
        String::from_utf8(pkey.private_key_to_pem_pkcs8().unwrap()).unwrap(),
        String::from_utf8(pkey.public_key_to_pem().unwrap()).unwrap(),
    )
}

fn date_now() -> String {
    chrono::Utc::now()
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

#[allow(clippy::too_many_arguments)]
fn signed_headers(
    method: &str,
    path: &str,
    host: &str,
    date: &str,
    body: &[u8],
    header_names: &[&str],
    private_pem: &str,
    key_id: &str,
) -> std::collections::HashMap<String, String> {
    use openssl::hash::{hash, MessageDigest};
    use openssl::sign::Signer;

    let digest = format!(
        "SHA-256={}",
        base64::encode(hash(MessageDigest::sha256(), body).unwrap())
    );
    let mut all: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    all.insert("host".into(), host.to_string());
    all.insert("date".into(), date.to_string());
    all.insert("digest".into(), digest);
    all.insert("content-type".into(), "application/activity+json".into());

    let mut lines: Vec<String> = Vec::new();
    for name in header_names {
        let value = match *name {
            "(request-target)" => format!("{} {}", method.to_lowercase(), path),
            other => all.get(other).cloned().unwrap_or_default(),
        };
        lines.push(format!("{}: {}", name.to_lowercase(), value));
    }
    let cleartext = lines.join("\n");

    let key = openssl::pkey::PKey::private_key_from_pem(private_pem.as_bytes()).unwrap();
    let mut signer = Signer::new(MessageDigest::sha256(), &key).unwrap();
    signer.set_rsa_padding(openssl::rsa::Padding::PKCS1).unwrap();
    signer.update(cleartext.as_bytes()).unwrap();
    let signature = base64::encode(signer.sign_to_vec().unwrap());

    let list = header_names
        .iter()
        .map(|s| s.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    all.insert(
        "signature".into(),
        format!(
            "keyId=\"{}\",headers=\"{}\",signature=\"{}\",algorithm=\"rsa-sha256\"",
            key_id, list, signature
        ),
    );
    all
}

async fn deliver(client: &reqwest::Client, actor: &Remote, activity: Value) -> reqwest::StatusCode {
    let body = serde_json::to_vec(&activity).unwrap();
    let headers = signed_headers(
        "POST",
        "/inbox",
        &host_header(),
        &date_now(),
        &body,
        &["(request-target)", "host", "date", "digest", "content-type"],
        &actor.private_pem,
        &actor.key_id,
    );
    client
        .post(format!("{}/inbox", base_url()))
        .header("content-type", "application/activity+json")
        .header("host", host_header())
        .header("date", &headers["date"])
        .header("digest", &headers["digest"])
        .header("signature", &headers["signature"])
        .body(body)
        .send()
        .await
        .expect("POST the signed activity")
        .status()
}

// ---------------------------------------------------------------------------
// A TOTP implementation of this file's own
//
// The server's verifier is proved against the RFC vectors in `backend/src/totp.rs`.
// Here the *client* is the independent implementation: a code produced by this file and
// accepted by the server is evidence that both agree with RFC 6238, which one
// implementation checked against itself can never be.
// ---------------------------------------------------------------------------

fn base32_decode(input: &str) -> Vec<u8> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut buffer: u32 = 0;
    let mut bits = 0;
    let mut out = Vec::new();
    for c in input.chars() {
        if c == '=' || c == '-' || c.is_whitespace() {
            continue;
        }
        let upper = c.to_ascii_uppercase();
        let value = ALPHABET.iter().position(|b| *b as char == upper).unwrap() as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            out.push(((buffer >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    out
}

fn totp_now(secret_b32: &str) -> String {
    use openssl::hash::MessageDigest;
    use openssl::pkey::PKey;
    use openssl::sign::Signer;

    let secret = base32_decode(secret_b32);
    let counter = (chrono::Utc::now().timestamp() as u64) / 30;
    let pkey = PKey::hmac(&secret).unwrap();
    let mut signer = Signer::new(MessageDigest::sha1(), &pkey).unwrap();
    signer.update(&counter.to_be_bytes()).unwrap();
    let digest = signer.sign_to_vec().unwrap();
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    let binary = ((digest[offset] as u32 & 0x7f) << 24)
        | ((digest[offset + 1] as u32) << 16)
        | ((digest[offset + 2] as u32) << 8)
        | (digest[offset + 3] as u32);
    format!("{:06}", binary % 1_000_000)
}

// ---------------------------------------------------------------------------
// Blocklists
// ---------------------------------------------------------------------------

/// The whole blocklist rule in one test, in the order a user drives it: create, add an
/// account, watch the subscriber be blocked, remove it, watch the block go.
#[tokio::test]
async fn blocklist_blocks_its_members_on_behalf_of_a_subscriber() {
    let db = pool().await;
    let http = client();
    let owner = register(&http, &db, "blowner").await;
    let subscriber = register(&http, &db, "blsub").await;
    let listed = register(&http, &db, "bllisted").await;

    // Create the list with one member, named the way the form spells a local account.
    let name = unique("list");
    let resp = http
        .post(format!("{}/api/blocklists/new", base_url()))
        .bearer_auth(&owner.token)
        .json(&json!({
            "name": name,
            "title": "Test list",
            "description": "a list",
            "members": format!("{}@{}", listed.username, host_header())
        }))
        .send()
        .await
        .expect("create the blocklist");
    assert!(
        resp.status().is_success(),
        "create blocklist: {} {:?}",
        resp.status(),
        resp.text().await
    );
    let created: Value = resp.json().await.expect("create returned no json");
    let blocklist_id = created["id"].as_i64().expect("no id");
    assert_eq!(created["blocked_count"], 1, "one account on the list");
    assert_eq!(
        created["unresolved_members"].as_array().map(|a| a.len()),
        Some(0),
        "a local account resolves"
    );

    // Subscribing applies the blocks.
    let resp = http
        .post(format!("{}/api/blocklists/{}/subscribe", base_url(), name))
        .bearer_auth(&subscriber.token)
        .send()
        .await
        .expect("subscribe");
    assert!(
        resp.status().is_success(),
        "subscribe: {} {:?}",
        resp.status(),
        resp.text().await
    );
    assert_eq!(
        block_row(&db, subscriber.id, listed.id).await,
        Some(true),
        "the subscriber is blocked from the listed account, via the list"
    );
    // The owner is a member of their own list (`is_owner = TRUE`), and upstream applies
    // the list to every member — curating a list you use is the normal case, not an edge
    // one. This is the assertion that says the port does the same.
    assert_eq!(
        block_row(&db, owner.id, listed.id).await,
        Some(true),
        "the owner is a member of their own list and blocked by it"
    );

    // Editing the members takes the block away.
    let resp = http
        .post(format!("{}/api/blocklists/{}/edit", base_url(), blocklist_id))
        .bearer_auth(&owner.token)
        .json(&json!({ "blocklist_id": blocklist_id, "members": "" }))
        .send()
        .await
        .expect("edit the blocklist");
    assert!(resp.status().is_success(), "edit: {}", resp.status());
    assert_eq!(
        block_row(&db, subscriber.id, listed.id).await,
        None,
        "removing the account from the list removes the block it gave"
    );

    // Clean up the two rows this test owns, so `settings`/counts do not drift.
    let _ = sqlx::query("DELETE FROM blocklist_member WHERE blocklist_id = $1")
        .bind(blocklist_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM blocklist WHERE id = $1")
        .bind(blocklist_id)
        .execute(&db)
        .await;
}

/// `blocked_via_blocklist` is the discriminator, and this is the test that holds it: a
/// block the user made by hand is never removed by blocklist code.
#[tokio::test]
async fn a_hand_made_block_survives_unsubscribing() {
    let db = pool().await;
    let http = client();
    let owner = register(&http, &db, "hmowner").await;
    let subscriber = register(&http, &db, "hmsub").await;
    let listed = register(&http, &db, "hmlisted").await;

    // A block made by hand, through the route a user uses.
    let resp = http
        .post(format!("{}/api/alpha/user/block", base_url()))
        .bearer_auth(&subscriber.token)
        .json(&json!({ "user_id": listed.id, "block": true }))
        .send()
        .await
        .expect("block by hand");
    assert!(resp.status().is_success(), "block by hand: {}", resp.status());
    assert_eq!(block_row(&db, subscriber.id, listed.id).await, Some(false));

    let name = unique("hmlist");
    let created: Value = http
        .post(format!("{}/api/blocklists/new", base_url()))
        .bearer_auth(&owner.token)
        .json(&json!({
            "name": name,
            "title": "Hand block list",
            "members": format!("{}@{}", listed.username, host_header())
        }))
        .send()
        .await
        .expect("create")
        .json()
        .await
        .expect("json");
    let blocklist_id = created["id"].as_i64().unwrap();

    http.post(format!("{}/api/blocklists/{}/subscribe", base_url(), name))
        .bearer_auth(&subscriber.token)
        .send()
        .await
        .expect("subscribe");
    // The row was already there by hand, so it keeps its provenance: `ON CONFLICT DO
    // NOTHING` in `apply_blocklist_to_user` is what makes that true.
    assert_eq!(
        block_row(&db, subscriber.id, listed.id).await,
        Some(false),
        "a pre-existing hand-made block is not re-labelled as the list's"
    );

    let resp = http
        .post(format!(
            "{}/api/blocklists/{}/unsubscribe",
            base_url(),
            name
        ))
        .bearer_auth(&subscriber.token)
        .send()
        .await
        .expect("unsubscribe");
    assert!(resp.status().is_success(), "unsubscribe: {}", resp.status());
    assert_eq!(
        block_row(&db, subscriber.id, listed.id).await,
        Some(false),
        "unsubscribing leaves the hand-made block alone"
    );

    let _ = sqlx::query("DELETE FROM blocklist_member WHERE blocklist_id = $1")
        .bind(blocklist_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM blocklist WHERE id = $1")
        .bind(blocklist_id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM user_block WHERE user_id = $1 AND blocked_id = $2")
        .bind(subscriber.id)
        .bind(listed.id)
        .execute(&db)
        .await;
}

/// Two lists blocking the same account: leaving one keeps the block the other justifies.
/// Upstream's `NOT EXISTS` over the other lists is the whole of this test.
#[tokio::test]
async fn two_lists_blocking_the_same_account_need_both_to_be_left() {
    let db = pool().await;
    let http = client();
    let owner = register(&http, &db, "tlowner").await;
    let subscriber = register(&http, &db, "tlsub").await;
    let listed = register(&http, &db, "tllisted").await;

    let mut names = Vec::new();
    for suffix in ["tllista", "tllistb"] {
        let name = unique(suffix);
        let resp = http
            .post(format!("{}/api/blocklists/new", base_url()))
            .bearer_auth(&owner.token)
            .json(&json!({
                "name": name,
                "title": format!("List {}", suffix),
                "members": format!("{}@{}", listed.username, host_header())
            }))
            .send()
            .await
            .expect("create");
        assert!(resp.status().is_success(), "create: {}", resp.status());
        http.post(format!("{}/api/blocklists/{}/subscribe", base_url(), name))
            .bearer_auth(&subscriber.token)
            .send()
            .await
            .expect("subscribe");
        names.push(name);
    }
    assert_eq!(block_row(&db, subscriber.id, listed.id).await, Some(true));

    http.post(format!(
        "{}/api/blocklists/{}/unsubscribe",
        base_url(),
        names[0]
    ))
    .bearer_auth(&subscriber.token)
    .send()
    .await
    .expect("unsubscribe from the first list");
    assert_eq!(
        block_row(&db, subscriber.id, listed.id).await,
        Some(true),
        "the second list still blocks this account"
    );

    http.post(format!(
        "{}/api/blocklists/{}/unsubscribe",
        base_url(),
        names[1]
    ))
    .bearer_auth(&subscriber.token)
    .send()
    .await
    .expect("unsubscribe from the second list");
    assert_eq!(
        block_row(&db, subscriber.id, listed.id).await,
        None,
        "with both lists left, the block is gone"
    );

    for name in &names {
        let _ = sqlx::query("DELETE FROM blocklist_member WHERE blocklist_id IN (SELECT id FROM blocklist WHERE machine_name = $1)")
            .bind(name)
            .execute(&db)
            .await;
        let _ = sqlx::query("DELETE FROM blocklist WHERE machine_name = $1")
            .bind(name)
            .execute(&db)
            .await;
    }
}

/// The actor documents a peer dereferences, and the `%` WebFinger discriminator.
#[tokio::test]
async fn the_blocklist_publishes_the_documents_a_peer_reads() {
    let db = pool().await;
    let http = client();
    let owner = register(&http, &db, "apowner").await;
    let listed = register(&http, &db, "aplisted").await;

    let name = unique("aplist");
    let resp = http
        .post(format!("{}/api/blocklists/new", base_url()))
        .bearer_auth(&owner.token)
        .json(&json!({
            "name": name,
            "title": "AP list",
            "members": format!("{}@{}", listed.username, host_header())
        }))
        .send()
        .await
        .expect("create");
    assert!(resp.status().is_success(), "create: {}", resp.status());

    // The actor document.
    let actor: Value = http
        .get(format!("{}/b/{}", base_url(), name))
        .header("accept", "application/activity+json")
        .send()
        .await
        .expect("fetch the actor")
        .json()
        .await
        .expect("actor json");
    assert_eq!(actor["type"], "Blocklist");
    assert_eq!(actor["preferredUsername"], name.as_str());
    assert!(
        actor["publicKey"]["publicKeyPem"].as_str().unwrap_or("").contains("BEGIN PUBLIC KEY"),
        "the actor publishes a key a peer can verify with"
    );

    // The following collection is the list's contents.
    let following: Value = http
        .get(format!("{}/b/{}/following", base_url(), name))
        .header("accept", "application/activity+json")
        .send()
        .await
        .expect("fetch following")
        .json()
        .await
        .expect("following json");
    let items = following["items"].as_array().cloned().unwrap_or_default();
    assert_eq!(items.len(), 1, "one account on the list");

    // WebFinger: the `%` prefix is what makes this a blocklist lookup, and the resource
    // carries the *acct* domain — `DOMAIN`, bare, no port — not the host a client dialled
    // (see `base_url()`: the URL carries the port, the acct name does not).
    let webfinger: Value = http
        .get(format!(
            "{}/.well-known/webfinger?resource=acct:%25{}@{}",
            base_url(),
            name,
            host_header().split(':').next().unwrap_or("")
        ))
        .send()
        .await
        .expect("webfinger")
        .json()
        .await
        .expect("webfinger json");
    let self_link = webfinger["links"]
        .as_array()
        .and_then(|links| {
            links
                .iter()
                .find(|l| l["rel"] == "self")
                .cloned()
        })
        .expect("a self link");
    assert_eq!(
        self_link["properties"]["https://www.w3.org/ns/activitystreams#type"],
        "Blocklist"
    );

    let _ = sqlx::query("DELETE FROM blocklist_member WHERE blocklist_id IN (SELECT id FROM blocklist WHERE machine_name = $1)")
        .bind(&name)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM blocklist WHERE machine_name = $1")
        .bind(&name)
        .execute(&db)
        .await;
}

// ---------------------------------------------------------------------------
// TOTP
// ---------------------------------------------------------------------------

#[tokio::test]
async fn totp_enables_then_challenges_then_accepts_and_trusts_the_device() {
    let db = pool().await;
    let http = client();
    let local = register(&http, &db, "totp").await;

    // Setup: a secret and the URI an authenticator app reads.
    let setup: Value = http
        .post(format!("{}/api/user/totp/setup", base_url()))
        .bearer_auth(&local.token)
        .json(&json!({}))
        .send()
        .await
        .expect("totp setup")
        .json()
        .await
        .expect("setup json");
    let secret = setup["secret"].as_str().expect("no secret").to_string();
    assert_eq!(secret.len(), 32, "20 bytes of base32");
    assert!(setup["otpauth_uri"]
        .as_str()
        .unwrap_or("")
        .starts_with("otpauth://totp/"));
    assert!(
        setup["otpauth_uri"].as_str().unwrap().contains(&secret),
        "the URI carries the secret the user is shown"
    );

    // Nothing is enabled until a code from the app confirms the secret.
    let enabled_before: Value = http
        .get(format!("{}/api/user/security", base_url()))
        .bearer_auth(&local.token)
        .send()
        .await
        .expect("security")
        .json()
        .await
        .expect("security json");
    assert_eq!(
        enabled_before["totp_secrets"].as_array().map(|a| a.len()),
        Some(0)
    );

    // A wrong code is refused and stores nothing.
    let resp = http
        .post(format!("{}/api/user/totp/verify", base_url()))
        .bearer_auth(&local.token)
        .json(&json!({ "secret": secret, "code": "000000" }))
        .send()
        .await
        .expect("verify wrong");
    assert_eq!(resp.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM user_totp_secret WHERE user_id = $1")
            .bind(local.id)
            .fetch_one(&db)
            .await
            .unwrap(),
        0,
        "a refused code does not enable anything"
    );

    // The right code enables it.
    let resp = http
        .post(format!("{}/api/user/totp/verify", base_url()))
        .bearer_auth(&local.token)
        .json(&json!({ "secret": secret, "code": totp_now(&secret) }))
        .send()
        .await
        .expect("verify");
    assert!(
        resp.status().is_success(),
        "verify: {} {:?}",
        resp.status(),
        resp.text().await
    );
    // The column must not hold the plaintext secret.
    let stored: String =
        sqlx::query_scalar("SELECT totp_secret FROM user_totp_secret WHERE user_id = $1")
            .bind(local.id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_ne!(stored, secret, "the secret is stored encrypted");
    assert!(!stored.contains(&secret));

    // Logging in with the password alone now answers with a challenge, not a token.
    let challenge: Value = http
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({ "username": local.username, "password": "piefed-test-pw-1" }))
        .send()
        .await
        .expect("login")
        .json()
        .await
        .expect("login json");
    assert_eq!(challenge["totp_required"], true, "{:?}", challenge);
    assert!(
        challenge.get("token").is_none() || challenge["token"].is_null(),
        "a password alone must not mint a session token"
    );
    let challenge_token = challenge["totp_token"]
        .as_str()
        .expect("no totp_token")
        .to_string();

    // A wrong code at the challenge is refused.
    let resp = http
        .post(format!("{}/api/auth/login/totp", base_url()))
        .json(&json!({
            "totp_token": challenge_token,
            "code": "000000"
        }))
        .send()
        .await
        .expect("challenge wrong");
    assert_eq!(resp.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);

    // The right one issues a session token and a trusted-device token.
    let ok: Value = http
        .post(format!("{}/api/auth/login/totp", base_url()))
        .json(&json!({
            "totp_token": challenge_token,
            "code": totp_now(&secret),
            "trust_device": true,
            "user_agent": "Mozilla/5.0 (X11; Linux x86_64) v190-test"
        }))
        .send()
        .await
        .expect("challenge")
        .json()
        .await
        .expect("challenge json");
    assert!(
        ok["token"].as_str().map(|t| !t.is_empty()).unwrap_or(false),
        "a session token after the code: {:?}",
        ok
    );
    let device = ok["trusted_device"]
        .as_str()
        .expect("no trusted_device token")
        .to_string();

    // Presenting the device skips the challenge on the next login.
    let second: Value = http
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({
            "username": local.username,
            "password": "piefed-test-pw-1",
            "trusted_device": device
        }))
        .send()
        .await
        .expect("login with the device")
        .json()
        .await
        .expect("login json");
    assert!(
        second["token"].as_str().map(|t| !t.is_empty()).unwrap_or(false),
        "a trusted device issues a session token without a code: {:?}",
        second
    );

    // Clean up: this account must not leave a TOTP requirement behind in the shared DB.
    let _ = sqlx::query("DELETE FROM user_trusted_device WHERE user_id = $1")
        .bind(local.id)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM user_totp_secret WHERE user_id = $1")
        .bind(local.id)
        .execute(&db)
        .await;
}

/// A challenge token must not work as a session token, and a session token must not work
/// as a challenge: otherwise the second factor is one header away from being optional.
#[tokio::test]
async fn a_challenge_token_is_not_a_session_token() {
    let db = pool().await;
    let http = client();
    let local = register(&http, &db, "totpscope").await;

    let setup: Value = http
        .post(format!("{}/api/user/totp/setup", base_url()))
        .bearer_auth(&local.token)
        .json(&json!({}))
        .send()
        .await
        .expect("setup")
        .json()
        .await
        .expect("setup json");
    let secret = setup["secret"].as_str().unwrap().to_string();
    http.post(format!("{}/api/user/totp/verify", base_url()))
        .bearer_auth(&local.token)
        .json(&json!({ "secret": secret, "code": totp_now(&secret) }))
        .send()
        .await
        .expect("verify");

    let challenge: Value = http
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({ "username": local.username, "password": "piefed-test-pw-1" }))
        .send()
        .await
        .expect("login")
        .json()
        .await
        .expect("login json");
    let challenge_token = challenge["totp_token"].as_str().unwrap().to_string();

    // The challenge token is not accepted on an authenticated route.
    let resp = http
        .get(format!("{}/api/user/security", base_url()))
        .bearer_auth(&challenge_token)
        .send()
        .await
        .expect("security with the challenge token");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "a 5-minute challenge token must not open any route"
    );

    // And a real session token is not accepted as a challenge token.
    let resp = http
        .post(format!("{}/api/auth/login/totp", base_url()))
        .json(&json!({ "totp_token": local.token, "code": "000000" }))
        .send()
        .await
        .expect("challenge with a session token");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::UNAUTHORIZED,
        "a session token must not skip the second factor"
    );

    let _ = sqlx::query("DELETE FROM user_totp_secret WHERE user_id = $1")
        .bind(local.id)
        .execute(&db)
        .await;
}

// ---------------------------------------------------------------------------
// Auto-ban
// ---------------------------------------------------------------------------

#[tokio::test]
async fn auto_ban_adopts_a_followed_instances_ban_and_undo_reverses_it() {
    let db = pool().await;
    let http = client();
    let admin = register(&http, &db, "abadmin").await;
    make_admin(&db, admin.id).await;
    let blocker = register_remote(&db, "abblocker").await;
    let third = register_remote(&db, "abthird").await;
    let other = register_remote(&db, "abother").await;

    // Configure: follow the blocker's instance, adopt only bans whose reason says "spam".
    let resp = http
        .post(format!("{}/api/admin/users/auto_ban", base_url()))
        .bearer_auth(&admin.token)
        .json(&json!({
            "instances": blocker.domain,
            "keywords": "spam\nbot farm"
        }))
        .send()
        .await
        .expect("configure auto-ban");
    assert!(
        resp.status().is_success(),
        "configure: {} {:?}",
        resp.status(),
        resp.text().await
    );

    let block_activity = |reason: &str| {
        json!({
            "@context": ["https://www.w3.org/ns/activitystreams"],
            "id": format!("{}/activities/block/{}", blocker.url, unique("blk")),
            "type": "Block",
            "actor": blocker.url,
            "object": third.url.clone(),
            "summary": reason,
            "target": format!("https://{}", blocker.domain)
        })
    };

    // A ban whose reason the keyword filter rejects is not adopted. The target is a user
    // this instance holds a row for, so "not banned" is the filter's answer rather than
    // upstream's "Does not exist here".
    let status = deliver(&http, &blocker, block_activity("off-topic posting")).await;
    assert!(status.is_success(), "deliver: {}", status);
    let banned: bool =
        sqlx::query_scalar(r#"SELECT COALESCE(banned, FALSE) FROM "user" WHERE id = $1"#)
            .bind(third.user_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(!banned, "a reason the keyword filter rejects is not adopted");

    // A ban from an instance this admin does not follow is not adopted, even when the
    // reason matches every keyword: the follow list is the first gate, not a decoration.
    let status = deliver(&http, &other, {
        json!({
            "@context": ["https://www.w3.org/ns/activitystreams"],
            "id": format!("{}/activities/block/{}", other.url, unique("blk-other")),
            "type": "Block",
            "actor": other.url,
            "object": third.url.clone(),
            "summary": "they run a spam ring",
            "target": format!("https://{}", other.domain)
        })
    })
    .await;
    assert!(status.is_success(), "deliver: {}", status);
    let banned: bool =
        sqlx::query_scalar(r#"SELECT COALESCE(banned, FALSE) FROM "user" WHERE id = $1"#)
            .bind(third.user_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(
        !banned,
        "an instance the admin does not follow cannot ban on our behalf"
    );

    // A reason that matches is.
    let status = deliver(&http, &blocker, block_activity("they run a spam ring")).await;
    assert!(status.is_success(), "deliver: {}", status);
    let banned: bool =
        sqlx::query_scalar(r#"SELECT COALESCE(banned, FALSE) FROM "user" WHERE id = $1"#)
            .bind(third.user_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(banned, "an accepted ban bans the account locally");
    let marker: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM instance_ban WHERE user_id = $1 AND instance_id = $2",
    )
    .bind(third.user_id)
    .bind(blocker.instance_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        marker, 1,
        "the marker records which instance caused the ban"
    );
    // pyfedi v1.9.8: the marker is an auto_ban marker, not just any instance_ban row.
    let marker_is_auto: bool = sqlx::query_scalar(
        "SELECT auto_ban FROM instance_ban WHERE user_id = $1 AND instance_id = $2",
    )
    .bind(third.user_id)
    .bind(blocker.instance_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(marker_is_auto, "adopted ban must set instance_ban.auto_ban = TRUE");

    // An Undo from an instance that did not cause it changes nothing.
    let undo_from_other = json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{}/activities/undo/{}", other.url, unique("undo")),
        "type": "Undo",
        "actor": other.url,
        "object": {
            "id": format!("{}/activities/block/{}", other.url, unique("blk3")),
            "type": "Block",
            "actor": other.url,
            "object": third.url.clone(),
            "summary": "whatever",
            "target": format!("https://{}", other.domain)
        }
    });
    let status = deliver(&http, &other, undo_from_other).await;
    assert!(status.is_success(), "deliver: {}", status);
    let still_banned: bool =
        sqlx::query_scalar(r#"SELECT COALESCE(banned, FALSE) FROM "user" WHERE id = $1"#)
            .bind(third.user_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert!(
        still_banned,
        "an instance that did not cause the ban cannot lift it"
    );

    // An Undo from the instance whose ban was adopted does.
    let undo = json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{}/activities/undo/{}", blocker.url, unique("undo2")),
        "type": "Undo",
        "actor": blocker.url,
        "object": {
            "id": format!("{}/activities/block/{}", blocker.url, unique("blk4")),
            "type": "Block",
            "actor": blocker.url,
            "object": third.url.clone(),
            "summary": "off-topic posting",
            "target": format!("https://{}", blocker.domain)
        }
    });
    let status = deliver(&http, &blocker, undo).await;
    assert!(status.is_success(), "deliver: {}", status);
    let banned: bool = sqlx::query_scalar(r#"SELECT COALESCE(banned, FALSE) FROM "user" WHERE id = $1"#)
        .bind(third.user_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!banned, "the instance that caused the ban takes it back");
    let marker: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM instance_ban WHERE user_id = $1 AND instance_id = $2",
    )
    .bind(third.user_id)
    .bind(blocker.instance_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(marker, 0, "and the marker goes with it");

    // pyfedi v1.9.8: an Undo only reverses auto_ban markers. A manual remote
    // instance_ban row for the same pair survives the same Undo and the ban stays.
    sqlx::query(
        "INSERT INTO instance_ban (user_id, instance_id, auto_ban) VALUES ($1, $2, FALSE)",
    )
    .bind(third.user_id)
    .bind(blocker.instance_id)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query("UPDATE \"user\" SET banned = TRUE WHERE id = $1")
        .bind(third.user_id)
        .execute(&db)
        .await
        .unwrap();
    let undo_manual = json!({
        "@context": ["https://www.w3.org/ns/activitystreams"],
        "id": format!("{}/activities/undo/{}", blocker.url, unique("undo-manual")),
        "type": "Undo",
        "actor": blocker.url,
        "object": {
            "id": format!("{}/activities/block/{}", blocker.url, unique("blk-manual")),
            "type": "Block",
            "actor": blocker.url,
            "object": third.url.clone(),
            "summary": "manual ban",
            "target": format!("https://{}", blocker.domain)
        }
    });
    let status = deliver(&http, &blocker, undo_manual).await;
    assert!(status.is_success(), "deliver undo manual: {}", status);
    let manual_still_banned: bool =
        sqlx::query_scalar(r#"SELECT COALESCE(banned, FALSE) FROM "user" WHERE id = $1"#)
            .bind(third.user_id)
            .fetch_one(&db)
            .await
            .unwrap();
    let manual_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM instance_ban WHERE user_id = $1 AND instance_id = $2 \
         AND auto_ban IS NOT TRUE",
    )
    .bind(third.user_id)
    .bind(blocker.instance_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(
        manual_still_banned && manual_rows == 1,
        "Undo must not reverse a non-auto instance_ban marker"
    );
    sqlx::query("DELETE FROM instance_ban WHERE user_id = $1 AND instance_id = $2")
        .bind(third.user_id)
        .bind(blocker.instance_id)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("UPDATE \"user\" SET banned = FALSE WHERE id = $1")
        .bind(third.user_id)
        .execute(&db)
        .await
        .unwrap();

    // Leave the singleton settings row as it was.
    let _ = sqlx::query(
        "UPDATE settings SET auto_ban_instances = '[]'::jsonb, auto_ban_instances_keywords = ''",
    )
    .execute(&db)
    .await;
}

/// The admin form round-trips: what the POST stores is what the GET shows, and the
/// domains the form shows are the ids that were saved.
#[tokio::test]
async fn the_auto_ban_form_round_trips_domains_and_keywords() {
    let db = pool().await;
    let http = client();
    let admin = register(&http, &db, "abform").await;
    make_admin(&db, admin.id).await;
    let remote = register_remote(&db, "abformr").await;

    let resp = http
        .post(format!("{}/api/admin/users/auto_ban", base_url()))
        .bearer_auth(&admin.token)
        .json(&json!({ "instances": format!("{}\nnot-a-real-host.example", remote.domain), "keywords": "SpaM\nBots" }))
        .send()
        .await
        .expect("save");
    assert!(resp.status().is_success(), "save: {}", resp.status());
    let saved: Value = resp.json().await.expect("save json");
    assert_eq!(
        saved["instance_ids"].as_array().map(|a| a.len()),
        Some(1),
        "the domain this instance holds becomes an id; the unknown one cannot: {:?}",
        saved
    );
    assert_eq!(
        saved["keywords"], "spam\nbots",
        "keywords are stored lowercased, as upstream does"
    );

    let read: Value = http
        .get(format!("{}/api/admin/users/auto_ban", base_url()))
        .bearer_auth(&admin.token)
        .send()
        .await
        .expect("read")
        .json()
        .await
        .expect("read json");
    assert_eq!(read["instances"], remote.domain);
    assert_eq!(read["keywords"], "spam\nbots");

    let _ = sqlx::query(
        "UPDATE settings SET auto_ban_instances = '[]'::jsonb, auto_ban_instances_keywords = ''",
    )
    .execute(&db)
    .await;
}

// ---------------------------------------------------------------------------
// Voting pattern (v1.9.0's profile graph)
// ---------------------------------------------------------------------------

/// The series on a profile, and the self-vote exclusion that makes it a moderation aid
/// rather than a tally: a user voting on their own posts is exactly the pattern the graph
/// is meant to *not* be about.
#[tokio::test]
async fn the_profile_publishes_a_24_hour_voting_pattern() {
    let db = pool().await;
    let http = client();
    let author = register(&http, &db, "vpauthor").await;
    let voter = register(&http, &db, "vpvoter").await;

    // A community of this test's own: a fresh database has none, and borrowing one from
    // whatever happened to be there makes the test depend on another test's litter.
    let community_name = unique("vpcomm");
    let created: Value = http
        .post(format!("{}/api/alpha/community", base_url()))
        .bearer_auth(&author.token)
        .json(&json!({ "name": community_name, "title": "Voting pattern" }))
        .send()
        .await
        .expect("create a community")
        .json()
        .await
        .expect("community json");
    let community_id = created["community_view"]["community"]["id"]
        .as_i64()
        .or_else(|| created["id"].as_i64())
        .expect("community id");

    // Two posts by the author: one the voter votes on (counts), one the author votes on
    // (does not).
    let mut post_ids = Vec::new();
    for _ in 0..2 {
        let title = unique("vpost");
        let id: i64 = sqlx::query_scalar(
            r#"INSERT INTO post (title, user_id, community_id, ap_id, created_at)
               VALUES ($1, $2, $3, $4, NOW()) RETURNING id"#,
        )
        .bind(&title)
        .bind(author.id)
        .bind(community_id)
        .bind(format!("https://{}/post/{}", host_header(), title))
        .fetch_one(&db)
        .await
        .expect("insert a post");
        post_ids.push(id);
    }

    for (voter_token, post_id) in [
        (&voter.token, post_ids[0]),
        (&author.token, post_ids[1]),
    ] {
        let resp = http
            .post(format!("{}/api/alpha/post/like", base_url()))
            .bearer_auth(voter_token)
            .json(&json!({ "post_id": post_id, "score": 1 }))
            .send()
            .await
            .expect("vote");
        assert!(resp.status().is_success(), "vote: {}", resp.status());
    }

    let profile: Value = http
        .get(format!("{}/api/users/{}", base_url(), voter.username))
        .send()
        .await
        .expect("profile")
        .json()
        .await
        .expect("profile json");
    let pattern = profile["voting_pattern"]
        .as_array()
        .expect("no voting_pattern");
    assert_eq!(pattern.len(), 24, "an entry per hour, empty hours included");
    assert!(
        pattern.iter().any(|h| h["votes"].as_i64() == Some(1)),
        "the vote is in the hour it was cast: {:?}",
        pattern
    );
    assert_eq!(profile["voting_pattern_total"], 1, "self-votes do not count");

    // The author's own vote on their own post is excluded from their pattern.
    let author_profile: Value = http
        .get(format!("{}/api/users/{}", base_url(), author.username))
        .send()
        .await
        .expect("author profile")
        .json()
        .await
        .expect("author profile json");
    assert_eq!(
        author_profile["voting_pattern_total"], 0,
        "a vote on your own post is not a voting pattern"
    );

    let _ = sqlx::query("DELETE FROM post_vote WHERE post_id = ANY($1)")
        .bind(&post_ids)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM post WHERE id = ANY($1)")
        .bind(&post_ids)
        .execute(&db)
        .await;
    let _ = sqlx::query("DELETE FROM community WHERE name = $1")
        .bind(&community_name)
        .execute(&db)
        .await;
}

// ---------------------------------------------------------------------------
// Admin password reset (v1.9.0, `934b634a`)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_admin_can_mint_a_reset_link_and_it_works() {
    let db = pool().await;
    let http = client();
    let admin = register(&http, &db, "resetadmin").await;
    make_admin(&db, admin.id).await;
    let victim = register(&http, &db, "resetvictim").await;

    // A non-admin cannot mint a link for anybody, including themselves.
    let resp = http
        .post(format!(
            "{}/api/admin/user/{}/reset_password",
            base_url(),
            victim.id
        ))
        .bearer_auth(&victim.token)
        .send()
        .await
        .expect("non-admin attempt");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::FORBIDDEN,
        "resetting a password is an admin action"
    );

    let body: Value = http
        .post(format!(
            "{}/api/admin/user/{}/reset_password",
            base_url(),
            victim.id
        ))
        .bearer_auth(&admin.token)
        .send()
        .await
        .expect("mint a reset link")
        .json()
        .await
        .expect("reset json");
    let token = body["token"].as_str().expect("no token").to_string();
    assert_eq!(body["expires_in_minutes"], 20, "upstream asks for 1200s");
    assert!(
        body["reset_link"]
            .as_str()
            .unwrap_or("")
            .contains(&token),
        "the link carries the token: {:?}",
        body["reset_link"]
    );

    // The token actually resets the password — a link that does not work is a message,
    // not a feature.
    let new_password = "an-admin-set-this-pw-9";
    let resp = http
        .post(format!("{}/api/auth/reset-password", base_url()))
        .json(&json!({ "token": token, "new_password": new_password }))
        .send()
        .await
        .expect("reset");
    assert!(
        resp.status().is_success(),
        "reset: {} {:?}",
        resp.status(),
        resp.text().await
    );
    let login: Value = http
        .post(format!("{}/api/auth/login", base_url()))
        .json(&json!({ "username": victim.username, "password": new_password }))
        .send()
        .await
        .expect("login with the new password")
        .json()
        .await
        .expect("login json");
    assert!(
        login["token"].as_str().map(|t| !t.is_empty()).unwrap_or(false),
        "the new password works: {:?}",
        login
    );

    // A remote account's password cannot be reset here: it lives on its own instance.
    let remote = register_remote(&db, "resetremote").await;
    let resp = http
        .post(format!(
            "{}/api/admin/user/{}/reset_password",
            base_url(),
            remote.user_id
        ))
        .bearer_auth(&admin.token)
        .send()
        .await
        .expect("remote attempt");
    assert_eq!(
        resp.status(),
        reqwest::StatusCode::UNPROCESSABLE_ENTITY,
        "only local accounts have a password this instance can set"
    );
}
