//! v1.9.8 LD JSON-LD signature verification (`app/activitypub/signature.py`
//! `LDSignature`): RsaSignature2017 proof checks, expiry and created-in-4-days
//! bounds, @context URL validation, whitespace stripping from id/@id, RDF
//! canonicalisation over the production bundled contexts, and rebuilding the
//! document from the verified graph before callers process it.

use std::collections::{BTreeMap, HashSet};
use std::error::Error;
use std::net::{IpAddr, ToSocketAddrs};
use std::sync::OnceLock;

use base64::Engine;
use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use oxjsonld::{JsonLdLoadDocumentOptions, JsonLdParser, JsonLdRemoteDocument};
use oxrdf::{Dataset, GraphNameRef, Literal, NamedOrBlankNode, Term};
use rdf_canon::canonicalize;
use serde_json::{json, Map, Value};

use crate::error::{AppError, AppResult};

pub const AS_CONTEXT_URL: &str = "https://www.w3.org/ns/activitystreams";
pub const SECURITY_V1_URL: &str = "https://w3id.org/security/v1";
const SECURITY_ALT_URL: &str =
    "https://w3c-ccg.github.io/security-vocab/contexts/security-v1.jsonld";

const AS_CONTEXT: &str = include_str!("ap_contexts/activitystreams.jsonld");
const SECURITY_CONTEXT: &str = include_str!("ap_contexts/security-v1.jsonld");

#[derive(Debug, Clone)]
pub enum LdError {
    Format(String),
    Verification(String),
}

impl std::fmt::Display for LdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LdError::Format(s) => write!(f, "{s}"),
            LdError::Verification(s) => write!(f, "{s}"),
        }
    }
}

impl Error for LdError {}

impl From<LdError> for AppError {
    fn from(e: LdError) -> Self {
        AppError::BadRequest(format!("LD signature: {e}"))
    }
}

type LdResult<T> = Result<T, LdError>;

/// `parse_ld_date`: Python `parser.isoparse(value).replace(microsecond=0)`.
/// Accepts RFC3339 timestamps and the common naked form; a date without a time
/// is midnight. Returned values are UTC (upstream strips tzinfo after
/// converting to UTC; naive values compare as UTC too).
fn parse_ld_date(value: &str) -> Option<DateTime<Utc>> {
    use chrono::Timelike;
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        let utc = dt.with_timezone(&Utc);
        let naive = utc.naive_utc().with_nanosecond(0)?;
        return Some(Utc.from_utc_datetime(&naive));
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(Utc.from_utc_datetime(&dt.with_nanosecond(0)?));
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Utc
            .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
            .single();
    }
    None
}

/// `is_invalid_get_request_uri` (app/utils.py:4969): only http(s) URLs with a
/// host whose every resolved address is global are fetchable. Resolution
/// failures fail open like upstream (transient DNS is not an attack).
pub fn is_invalid_get_request_uri(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return true;
    };
    if scheme != "http" && scheme != "https" {
        return true;
    }
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port
            .split(']')
            .next()
            .map(|h| h.trim_start_matches('['))
            .unwrap_or_default()
    } else {
        host_port.split(':').next().unwrap_or_default()
    };
    if host.is_empty() || host.ends_with(".local") {
        return true;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return !is_global_ip(ip);
    }
    match format!("{host}:80").to_socket_addrs() {
        Ok(addrs) => {
            let mut any = false;
            for addr in addrs {
                any = true;
                if !is_global_ip(addr.ip()) {
                    return true;
                }
            }
            !any
        }
        Err(_) => false,
    }
}

fn is_global_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || (o[0] == 100 && (o[1] & 0xc0) == 64) // CGNAT 100.64/10
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19)))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_global_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments();
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // unique local
                || (seg[0] & 0xffc0) == 0xfe80 // link local
                || (seg[0] & 0xffc0) == 0xfec0 // site local
                || (seg[0] == 0x2001 && seg[1] == 0x0db8)) // documentation
        }
    }
}

// Remote @context documents use upstream `app/jsonld_loader.py`'s rules:
// public-URL validation happens in `validate_contexts`; the loader itself
// retries 429/5xx three times with backoff, refuses redirects (9c61f9e6),
// and caches parsed remote documents for 24 hours. The fetch runs on its own
// thread because reqwest's blocking client cannot be driven from inside the
// Axum Tokio runtime.
fn load_remote_context(url: &str) -> LdResult<Vec<u8>> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
    const MAX_ATTEMPTS: usize = 3;
    type Cache = std::collections::HashMap<String, (Instant, Vec<u8>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some((at, body)) = guard.get(url) {
            if at.elapsed() < CACHE_TTL {
                return Ok(body.clone());
            }
        }
    }

    let own_url = url.to_string();
    let fetched = std::thread::spawn(move || -> Result<Vec<u8>, String> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("context loader client: {e}"))?;
        let mut last_error = String::from("no attempt made");
        for attempt in 0..MAX_ATTEMPTS {
            let response = client
                .get(&own_url)
                .header("Accept", "application/ld+json, application/json")
                .send();
            match response {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if status == 200 {
                        let bytes = resp
                            .bytes()
                            .map_err(|e| format!("context body read failed: {e}"))?;
                        serde_json::from_slice::<Value>(&bytes)
                            .map_err(|e| format!("invalid JSON from {own_url}: {e}"))?;
                        return Ok(bytes.to_vec());
                    }
                    last_error = format!("HTTP {status}");
                    if attempt + 1 < MAX_ATTEMPTS {
                        std::thread::sleep(Duration::from_secs(1u64 << attempt));
                    }
                }
                Err(e) => {
                    last_error = e.to_string();
                    if attempt + 1 < MAX_ATTEMPTS {
                        std::thread::sleep(Duration::from_secs(1u64 << attempt));
                    }
                }
            }
        }
        Err(last_error)
    })
    .join()
    .map_err(|_| LdError::Format("context loader thread panicked".into()))?
    .map_err(|e| LdError::Format(format!("loading remote context {url} failed: {e}")))?;

    if let Ok(mut guard) = cache.lock() {
        guard.insert(url.to_string(), (Instant::now(), fetched.clone()));
    }
    Ok(fetched)
}

/// Directory holding the bundled contexts. Overridable for tests and for an
/// operator who wants a refreshed copy outside the source checkout; default is
/// the source tree the upstream `app/activitypub/contexts` equivalent lives in.
pub fn contexts_dir() -> std::path::PathBuf {
    std::env::var_os("PIEFED_AP_CONTEXTS_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/ap_contexts")
        })
}

fn read_bundled_or_embedded(dir: &std::path::Path, filename: &str, embedded: &str) -> Vec<u8> {
    std::fs::read(dir.join(filename)).unwrap_or_else(|_| embedded.as_bytes().to_vec())
}

fn load_context(
    url: &str,
    _options: &JsonLdLoadDocumentOptions,
) -> Result<JsonLdRemoteDocument, Box<dyn Error + Send + Sync>> {
    let dir = contexts_dir();
    let document = match url {
        AS_CONTEXT_URL => read_bundled_or_embedded(&dir, "activitystreams.jsonld", AS_CONTEXT),
        SECURITY_V1_URL | SECURITY_ALT_URL => {
            read_bundled_or_embedded(&dir, "security-v1.jsonld", SECURITY_CONTEXT)
        }
        _ => {
            // validate_contexts has already rejected non-public schemes,
            // loopback and private addresses; the loader fetches public
            // remote contexts under upstream's cache/retry/no-redirect rules.
            if is_invalid_get_request_uri(url) {
                return Err(format!("loading remote context {url} is not permitted").into());
            }
            load_remote_context(url).map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
        }
    };
    Ok(JsonLdRemoteDocument {
        document,
        document_url: url.to_string(),
    })
}

/// `download_bundled_contexts()` from `app/jsonld_loader.py`: fetch the two
/// canonical context documents (the w3id security URL is an alias sharing the
/// file, skipped like upstream), require `@context`, and write pretty JSON.
/// Returns `(filename, source_url)` in write order.
pub async fn download_bundled_contexts() -> Result<Vec<(String, String)>, String> {
    let dir = contexts_dir();
    download_bundled_contexts_to(&dir).await
}

/// Testable core of [`download_bundled_contexts`] writing into `dir`.
pub async fn download_bundled_contexts_to(
    dir: &std::path::Path,
) -> Result<Vec<(String, String)>, String> {
    let entries = [
        (AS_CONTEXT_URL, "activitystreams.jsonld"),
        (SECURITY_V1_URL, "security-v1.jsonld"),
        (SECURITY_ALT_URL, "security-v1.jsonld"),
    ];
    download_contexts_from(&entries, dir).await
}

async fn download_contexts_from(
    entries: &[(&str, &str)],
    dir: &std::path::Path,
) -> Result<Vec<(String, String)>, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        // upstream download_bundled_contexts follows redirects (unlike the
        // signature verification loader, 9c61f9e6)
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .map_err(|e| format!("HTTP client: {e}"))?;
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| format!("create {}: {e}", dir.display()))?;
    let mut written = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &(url, filename) in entries {
        if !seen.insert(filename) {
            continue;
        }
        download_one_context(&client, url, dir, filename).await?;
        written.push((filename.to_string(), url.to_string()));
    }
    Ok(written)
}

async fn download_one_context(
    client: &reqwest::Client,
    url: &str,
    dir: &std::path::Path,
    filename: &str,
) -> Result<(), String> {
    let response = client
        .get(url)
        .header("Accept", "application/ld+json, application/json")
        .send()
        .await
        .map_err(|e| format!("fetch {url}: {e}"))?;
    let response = response
        .error_for_status()
        .map_err(|e| format!("fetch {url}: {e}"))?;
    let document: Value = response
        .json()
        .await
        .map_err(|e| format!("{url} did not return JSON: {e}"))?;
    if document.get("@context").is_none() {
        return Err(format!("{url} did not return a JSON-LD context"));
    }
    let mut text = serde_json::to_string_pretty(&document)
        .map_err(|e| format!("serialise {url}: {e}"))?;
    text.push('\n');
    std::fs::write(dir.join(filename), text)
        .map_err(|e| format!("write {}: {e}", filename))?;
    Ok(())
}

fn parse_dataset(document: &Value) -> LdResult<Dataset> {
    let bytes = serde_json::to_vec(document)
        .map_err(|e| LdError::Format(format!("Invalid JSON-LD document: {e}")))?;
    let parser = JsonLdParser::new()
        .for_slice(&bytes)
        .with_load_document_callback(load_context);
    let mut dataset = Dataset::new();
    for quad in parser {
        let quad = quad.map_err(|e| LdError::Format(format!("Invalid JSON-LD: {e}")))?;
        dataset.insert(&quad);
    }
    Ok(dataset)
}

/// rdf-canon 0.15 is built on oxrdf 0.2 while oxjsonld 0.2 emits oxrdf 0.3
/// quads; bridge the two through the N-Quads serialization both understand.
fn canonicalize_dataset(dataset: &Dataset) -> LdResult<String> {
    let mut serializer =
        oxrdfio::RdfSerializer::from_format(oxrdfio::RdfFormat::NQuads).for_writer(Vec::new());
    for quad in dataset.iter() {
        serializer
            .serialize_quad(quad)
            .map_err(|e| LdError::Format(format!("N-Quads serialization failed: {e}")))?;
    }
    let bytes = serializer
        .finish()
        .map_err(|e| LdError::Format(format!("N-Quads serialization failed: {e}")))?;
    let mut old = oxrdf02::Dataset::new();
    for quad in oxttl02::NQuadsParser::new().for_slice(&bytes) {
        let quad = quad.map_err(|e| LdError::Format(format!("N-Quads parse failed: {e}")))?;
        old.insert(&quad);
    }
    canonicalize(&old).map_err(|e| LdError::Format(format!("Canonicalization failed: {e}")))
}

fn sha256_hex(data: &[u8]) -> String {
    use openssl::hash::{hash, MessageDigest};
    let bytes = hash(MessageDigest::sha256(), data).expect("sha256");
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

/// `LDSignature.normalized_hash`: SHA-256 of the URDNA2015/RDFC N-Quads
/// canonical form, returned as lowercase hex ASCII (not raw digest bytes).
pub fn normalized_hash(document: &Value) -> LdResult<String> {
    let dataset = parse_dataset(document)?;
    let canonical = canonicalize_dataset(&dataset)?;
    Ok(sha256_hex(canonical.as_bytes()))
}

/// Recursively remove all whitespace from `id` and `@id` values in place,
/// mirroring `LDSignature._strip_id_whitespace`. Content strings are untouched.
pub fn strip_id_whitespace(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if (key == "id" || key == "@id") && item.is_string() {
                    let cleaned: String = item
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .collect();
                    *item = Value::String(cleaned);
                } else {
                    strip_id_whitespace(item);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_id_whitespace(item);
            }
        }
        _ => {}
    }
}

fn validate_contexts(document: &Value) -> LdResult<()> {
    let contexts = match document.get("@context") {
        Some(Value::Array(a)) => a.as_slice(),
        Some(Value::String(_)) => {
            let s = document.get("@context").and_then(|v| v.as_str()).unwrap_or("");
            if is_invalid_get_request_uri(s) {
                return Err(LdError::Format("Invalid @context URL".into()));
            }
            return Ok(());
        }
        Some(Value::Object(_)) => return Ok(()),
        _ => return Ok(()),
    };
    for context in contexts {
        if let Some(s) = context.as_str() {
            if is_invalid_get_request_uri(s) {
                return Err(LdError::Format("Invalid @context URL".into()));
            }
        }
    }
    Ok(())
}

/// Verify the RsaSignature2017 proof on `document` (which loses its
/// `signature` member, matching upstream's `document.pop("signature")`).
/// Raises Format for malformed proof/options and Verification for expired,
/// too-old or mismatched signatures.
pub fn verify_signature(document: &mut Value, public_key: &str) -> LdResult<()> {
    let signature = document
        .as_object_mut()
        .and_then(|m| m.remove("signature"))
        .ok_or_else(|| LdError::Format("Invalid signature section".into()))?;
    let creator = signature
        .get("creator")
        .and_then(|v| v.as_str())
        .ok_or_else(|| LdError::Format("Invalid signature section".into()))?
        .to_string();
    let created_str = signature
        .get("created")
        .and_then(|v| v.as_str())
        .ok_or_else(|| LdError::Format("Invalid signature section".into()))?
        .to_string();
    let mut options = Map::new();
    options.insert("@context".into(), json!(SECURITY_V1_URL));
    options.insert("creator".into(), json!(creator));
    options.insert("created".into(), json!(created_str));
    if let Some(expires) = signature.get("expires") {
        options.insert("expires".into(), expires.clone());
    }
    let sig_type = signature
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    if sig_type != "rsasignature2017" {
        return Err(LdError::Format("Unknown signature type".into()));
    }
    let now = Utc::now();
    let options_value = Value::Object(options);
    if let Some(expires_value) = options_value.get("expires") {
        let expires = expires_value
            .as_str()
            .and_then(parse_ld_date)
            .ok_or_else(|| LdError::Format("Invalid expires in signature".into()))?;
        if expires < now {
            return Err(LdError::Verification("Signature expired".into()));
        }
    }
    let created = parse_ld_date(&created_str)
        .ok_or_else(|| LdError::Format("Invalid created in signature".into()))?;
    if created < now - Duration::days(4) {
        return Err(LdError::Verification("Signature too old".into()));
    }
    validate_contexts(document)?;
    strip_id_whitespace(document);

    let final_hash = format!(
        "{}{}",
        normalized_hash(&options_value)?,
        normalized_hash(document)?
    );
    let signature_value = signature
        .get("signatureValue")
        .and_then(|v| v.as_str())
        .ok_or_else(|| LdError::Format("Invalid signature section".into()))?;
    let sig_bytes = base64::engine::general_purpose::STANDARD
        .decode(signature_value)
        .or_else(|_| {
            base64::engine::general_purpose::STANDARD_NO_PAD.decode(signature_value)
        })
        .map_err(|_| LdError::Verification("Signature mismatch".into()))?;
    let pkey = openssl::pkey::PKey::public_key_from_pem(public_key.as_bytes())
        .map_err(|e| LdError::Verification(format!("Invalid public key: {e}")))?;
    let mut verifier =
        openssl::sign::Verifier::new(openssl::hash::MessageDigest::sha256(), &pkey)
            .map_err(|e| LdError::Verification(format!("Verifier error: {e}")))?;
    verifier
        .update(final_hash.as_bytes())
        .map_err(|e| LdError::Verification(format!("Verifier error: {e}")))?;
    let ok = verifier
        .verify(&sig_bytes)
        .map_err(|e| LdError::Verification(format!("Verifier error: {e}")))?;
    if !ok {
        return Err(LdError::Verification("Signature mismatch".into()));
    }
    Ok(())
}

/// The Inbox flow used by upstream routes.py: on advertised LD signature, try
/// verifying (HTTP signature failure path) and then rebuild the document from
/// the verified graph. `document` is mutated in place to the rebuilt value.
pub fn verify_and_rebuild(document: &mut Value, public_key: &str) -> LdResult<()> {
    verify_signature(document, public_key)?;
    let rebuilt = verified_document(document)?;
    *document = rebuilt;
    Ok(())
}

// ── verified_document: rebuild from the signed RDF graph ────────────────

struct ContextTerms {
    terms: BTreeMap<String, String>,      // full IRI -> compact term
    prefixes: BTreeMap<String, String>,   // prefix -> expansion
}

fn expand_curie(value: &str, prefixes: &BTreeMap<String, String>) -> Option<String> {
    if value.starts_with('@') {
        return None;
    }
    if value.contains("://") || value.starts_with("urn:") || value.starts_with("_:") {
        return Some(value.to_string());
    }
    if let Some((prefix, suffix)) = value.split_once(':') {
        if let Some(base) = prefixes.get(prefix) {
            return Some(format!("{base}{suffix}"));
        }
    }
    None
}

fn add_context_terms(context: &Value, ctx: &mut ContextTerms) {
    let entries = match context {
        Value::Object(map) => map,
        Value::Array(items) => {
            for item in items {
                add_context_terms(item, ctx);
            }
            return;
        }
        Value::String(url) => {
            let embedded = match url.as_str() {
                AS_CONTEXT_URL => Some(AS_CONTEXT),
                SECURITY_V1_URL | SECURITY_ALT_URL => Some(SECURITY_CONTEXT),
                _ => None,
            };
            if let Some(text) = embedded {
                if let Ok(v) = serde_json::from_str::<Value>(text) {
                    if let Some(c) = v.get("@context") {
                        add_context_terms(c, ctx);
                    }
                }
            }
            return;
        }
        _ => return,
    };
    // First collect prefix declarations (values that are plain namespace
    // prefixes and not term mappings), then term mappings that may use them.
    for (key, val) in entries {
        if key.starts_with('@') {
            continue;
        }
        if let Some(s) = val.as_str() {
            if s.starts_with('@') || s.contains("://") {
                if s.ends_with('/') || s.ends_with('#') || s.ends_with(':') {
                    ctx.prefixes.insert(key.clone(), s.to_string());
                    // Also record the namespace IRI's bare prefix form? No:
                    // prefixes are not terms.
                } else if let Some(iri) = expand_curie(s, &ctx.prefixes) {
                    ctx.terms.entry(iri).or_insert_with(|| key.clone());
                }
            } else if let Some((p, _suffix)) = s.split_once(':') {
                if ctx.prefixes.contains_key(p) {
                    if let Some(iri) = expand_curie(s, &ctx.prefixes) {
                        ctx.terms.entry(iri).or_insert_with(|| key.clone());
                    }
                }
            }
        } else if let Some(obj) = val.as_object() {
            if let Some(id) = obj.get("@id").and_then(|v| v.as_str()) {
                if let Some(iri) = expand_curie(id, &ctx.prefixes) {
                    ctx.terms.entry(iri).or_insert_with(|| key.clone());
                }
            }
        }
    }
}

fn terms_for_document(document: &Value) -> ContextTerms {
    static BASE: OnceLock<(BTreeMap<String, String>, BTreeMap<String, String>)> = OnceLock::new();
    let base = BASE.get_or_init(|| {
        let mut ctx = ContextTerms {
            terms: BTreeMap::new(),
            prefixes: BTreeMap::new(),
        };
        add_context_terms(&json!([AS_CONTEXT_URL, SECURITY_V1_URL]), &mut ctx);
        // Prefer shorter common terms over prefix-like mappings.
        (ctx.terms, ctx.prefixes)
    });
    let mut ctx = ContextTerms {
        terms: base.0.clone(),
        prefixes: base.1.clone(),
    };
    if let Some(context) = document.get("@context") {
        add_context_terms(context, &mut ctx);
    }
    ctx
}

fn compact_iri(iri: &str, ctx: &ContextTerms) -> String {
    if iri == "http://www.w3.org/1999/02/22-rdf-syntax-ns#type" {
        return "type".into();
    }
    if let Some(term) = ctx.terms.get(iri) {
        return term.clone();
    }
    for (prefix, base) in &ctx.prefixes {
        if let Some(suffix) = iri.strip_prefix(base) {
            if !suffix.is_empty() {
                return format!("{prefix}:{suffix}");
            }
        }
    }
    iri.to_string()
}

fn type_term(iri: &str, ctx: &ContextTerms) -> String {
    if let Some(term) = ctx.terms.get(iri) {
        return term.clone();
    }
    for (prefix, base) in &ctx.prefixes {
        if let Some(suffix) = iri.strip_prefix(base) {
            return if prefix == "as" {
                suffix.to_string()
            } else {
                format!("{prefix}:{suffix}")
            };
        }
    }
    iri.to_string()
}

fn literal_to_value(lit: &Literal) -> Value {
    let dt = lit.datatype();
    let value = lit.value();
    if dt == "http://www.w3.org/2001/XMLSchema#boolean" {
        return json!(value == "true" || value == "1");
    }
    if dt == "http://www.w3.org/2001/XMLSchema#integer"
        || dt == "http://www.w3.org/2001/XMLSchema#int"
        || dt == "http://www.w3.org/2001/XMLSchema#long"
    {
        if let Ok(n) = value.parse::<i64>() {
            return json!(n);
        }
    }
    if dt == "http://www.w3.org/2001/XMLSchema#double"
        || dt == "http://www.w3.org/2001/XMLSchema#decimal"
    {
        if let Ok(n) = value.parse::<f64>() {
            return json!(n);
        }
    }
    json!(value)
}

fn term_key(term: &Term) -> String {
    match term {
        Term::NamedNode(n) => n.as_str().to_string(),
        Term::BlankNode(b) => format!("_:{}", b.as_str()),
        Term::Literal(l) => l.value().to_string(),
    }
}

fn subject_key(node: &NamedOrBlankNode) -> String {
    match node {
        NamedOrBlankNode::NamedNode(n) => n.as_str().to_string(),
        NamedOrBlankNode::BlankNode(b) => format!("_:{}", b.as_str()),
    }
}

struct GraphIndex {
    // subject -> predicate -> objects (Term)
    nodes: BTreeMap<String, BTreeMap<String, Vec<Term>>>,
    bnodes: BTreeMap<String, String>, // synthetic id -> original blank node id
}

fn build_graph_index(dataset: &Dataset) -> GraphIndex {
    let mut index = GraphIndex {
        nodes: BTreeMap::new(),
        bnodes: BTreeMap::new(),
    };
    for quad in dataset.iter() {
        if quad.graph_name != GraphNameRef::DefaultGraph {
            continue;
        }
        let subject = subject_key(&quad.subject.clone().into());
        index
            .nodes
            .entry(subject)
            .or_default()
            .entry(quad.predicate.as_str().to_string())
            .or_default()
            .push(quad.object.clone().into());
    }
    index
}

fn assemble_node(
    node_id: &str,
    index: &GraphIndex,
    ctx: &ContextTerms,
    seen: &mut HashSet<String>,
) -> Value {
    let Some(props) = index.nodes.get(node_id) else {
        return if node_id.starts_with("_:") {
            json!({})
        } else {
            json!(node_id)
        };
    };
    let mut result = Map::new();
    if !node_id.starts_with("_:") {
        result.insert("id".into(), json!(node_id));
    }
    for (predicate, objects) in props {
        let key = if predicate == "http://www.w3.org/1999/02/22-rdf-syntax-ns#type" {
            "type".to_string()
        } else {
            compact_iri(predicate, ctx)
        };
        let mut values: Vec<Value> = Vec::new();
        for obj in objects {
            let is_type = predicate == "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
            let value = match obj {
                Term::NamedNode(nn) if is_type => {
                    json!(type_term(nn.as_str(), ctx))
                }
                Term::NamedNode(nn) => {
                    let target = nn.as_str().to_string();
                    if index.nodes.contains_key(&target)
                        && !target.starts_with("_:")
                        && !seen.contains(&target)
                    {
                        seen.insert(target.clone());
                        assemble_node(&target, index, ctx, seen)
                    } else if target == node_id {
                        json!(node_id)
                    } else {
                        json!(target)
                    }
                }
                Term::BlankNode(bn) => {
                    let target = format!("_:{}", bn.as_str());
                    if index.nodes.contains_key(&target) && !seen.contains(&target) {
                        seen.insert(target.clone());
                        assemble_node(&target, index, ctx, seen)
                    } else {
                        json!({})
                    }
                }
                Term::Literal(lit) => literal_to_value(lit),
            };
            values.push(value);
        }
        // Audience fields are always lists after upstream's _repair_compacted;
        // single-valued ordinary properties compact to scalars.
        let is_audience = ["to", "cc", "bcc", "audience", "bto"].contains(&key.as_str());
        let final_value = if is_audience {
            json!(values)
        } else if values.len() == 1 {
            values.into_iter().next().unwrap_or(Value::Null)
        } else {
            json!(values)
        };
        result.insert(key, final_value);
    }
    Value::Object(result)
}

fn check_graph_root(index: &GraphIndex, root_id: &str) -> LdResult<()> {
    if !index.nodes.contains_key(root_id) {
        return Err(LdError::Verification(
            "Activity id is not part of the verified graph".into(),
        ));
    }
    let mut has_incoming: HashSet<String> = HashSet::new();
    for props in index.nodes.values() {
        for objects in props.values() {
            for object in objects {
                match object {
                    Term::NamedNode(n) => {
                        let target = n.as_str();
                        if target != root_id && index.nodes.contains_key(target) {
                            has_incoming.insert(target.to_string());
                            continue;
                        }
                        if index.nodes.contains_key(target) {
                            has_incoming.insert(target.to_string());
                        }
                    }
                    Term::BlankNode(b) => {
                        let target = format!("_:{}", b.as_str());
                        if index.nodes.contains_key(&target) {
                            has_incoming.insert(target);
                        }
                    }
                    Term::Literal(_) => {}
                }
            }
        }
    }
    let sources: Vec<&str> = index
        .nodes
        .keys()
        .map(String::as_str)
        .filter(|id| !has_incoming.contains(*id))
        .collect();
    if sources != vec![root_id] {
        return Err(LdError::Verification(
            "Verified graph is not rooted at the activity id".into(),
        ));
    }
    Ok(())
}

/// `LDSignature.verified_document`: rebuild a compacted document from the
/// canonicalised RDF graph so callers process exactly the graph that verified
/// (undefined terms and dropped statements do not survive).
pub fn verified_document(document: &Value) -> LdResult<Value> {
    let mut doc = document.clone();
    if let Some(obj) = doc.as_object_mut() {
        obj.remove("signature");
    }
    let dataset = parse_dataset(&doc)?;
    let index = build_graph_index(&dataset);
    let root_id = doc
        .get("id")
        .or_else(|| doc.get("@id"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| LdError::Verification("Activity has no id".into()))?
        .to_string();
    check_graph_root(&index, &root_id)?;
    let ctx = terms_for_document(&doc);
    let mut seen = HashSet::new();
    seen.insert(root_id.clone());
    let mut rebuilt = assemble_node(&root_id, &index, &ctx, &mut seen);
    if let Some(context) = doc.get("@context") {
        if let Some(map) = rebuilt.as_object_mut() {
            map.entry("@context".to_string())
                .or_insert_with(|| context.clone());
            // Python jsonld.compact returns @context first but JSON object
            // order is not semantically significant; keep the original value.
            map.insert("@context".into(), context.clone());
        }
    }
    // Repair sensitive value object if a literal ever surfaced that way.
    if let Some(obj) = rebuilt.as_object_mut() {
        if let Some(sensitive) = obj.get("sensitive") {
            if let Some(v) = sensitive.get("@value") {
                let boolean = v.as_str() == Some("true") || v.as_bool() == Some(true);
                obj.insert("sensitive".into(), json!(boolean));
            }
        }
    }
    Ok(rebuilt)
}

// ── AppError plumbing for inbox ─────────────────────────────────────────

/// Verify an LD signature in the inbox and return the rebuilt document. The
/// payload must be mutable because upstream strips id whitespace and pops the
/// signature in place before rebuilding.
pub fn verify_inbox_ld(payload: &mut Value, public_key: &str) -> AppResult<()> {
    verify_and_rebuild(payload, public_key).map_err(AppError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_doc() -> Value {
        json!({
            "@context": [AS_CONTEXT_URL, SECURITY_V1_URL],
            "id": "https://example.com/activities/1",
            "type": "Create",
            "actor": "https://example.com/users/alice",
            "published": "2026-01-01T00:00:00Z",
            "to": ["https://www.w3.org/ns/activitystreams#Public"],
            "cc": ["https://example.com/users/alice/followers"],
            "object": {
                "id": "https://example.com/notes/1",
                "type": "Note",
                "content": "<p>hi</p>",
                "attributedTo": "https://example.com/users/alice",
                "sensitive": true,
                "summary": "cw"
            }
        })
    }

    #[test]
    fn normalized_hash_matches_upstream_pyld_production_contexts() {
        // Expected digests from upstream PyLD normalize(URDNA2015) with
        // app/activitypub/contexts/*.jsonld loaded for AS and security/v1.
        assert_eq!(
            normalized_hash(&sample_doc()).unwrap(),
            "d1636e047485cc0ae0da46e4dce3ae5864b27661e464a5c7fee17982d7222384"
        );
        let options = json!({
            "@context": SECURITY_V1_URL,
            "creator": "https://example.com/users/alice#main-key",
            "created": "2026-12-18T00:00:00Z"
        });
        assert_eq!(
            normalized_hash(&options).unwrap(),
            "1868932ba76a690056fcb3c470504430976f19016103ea46372ee0700b0f3fa4"
        );
    }

    fn sign_doc(
        doc: &mut Value,
        key: &openssl::pkey::PKey<openssl::pkey::Private>,
        created: &str,
        expires: Option<&str>,
    ) {
        let mut options = Map::new();
        options.insert("@context".into(), json!(SECURITY_V1_URL));
        options.insert(
            "creator".into(),
            json!("https://example.com/users/alice#main-key"),
        );
        options.insert("created".into(), json!(created));
        if let Some(expires) = expires {
            options.insert("expires".into(), json!(expires));
        }
        strip_id_whitespace(doc);
        let final_hash = format!(
            "{}{}",
            normalized_hash(&Value::Object(options.clone())).unwrap(),
            normalized_hash(doc).unwrap()
        );
        let mut signer = openssl::sign::Signer::new(
            openssl::hash::MessageDigest::sha256(),
            key,
        )
        .unwrap();
        signer.update(final_hash.as_bytes()).unwrap();
        let sig = signer.sign_to_vec().unwrap();
        options.insert(
            "signatureValue".into(),
            json!(base64::engine::general_purpose::STANDARD.encode(sig)),
        );
        options.insert("type".into(), json!("RsaSignature2017"));
        doc.as_object_mut()
            .unwrap()
            .insert("signature".into(), Value::Object(options));
    }

    fn test_key() -> (openssl::pkey::PKey<openssl::pkey::Private>, String) {
        let rsa = openssl::rsa::Rsa::generate(2048).unwrap();
        let key = openssl::pkey::PKey::from_rsa(rsa).unwrap();
        let public = String::from_utf8(key.public_key_to_pem().unwrap()).unwrap();
        (key, public)
    }

    fn now_ld() -> String {
        Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
    }

    fn doc_with_inline_sensitive() -> Value {
        let mut doc = sample_doc();
        doc["@context"] = json!([
            AS_CONTEXT_URL,
            SECURITY_V1_URL,
            {"sensitive": "as:sensitive"}
        ]);
        doc
    }

    #[test]
    fn honest_signature_roundtrip_rebuilds_consumer_shapes() {
        let (key, public) = test_key();
        let mut doc = doc_with_inline_sensitive();
        sign_doc(&mut doc, &key, &now_ld(), None);
        verify_and_rebuild(&mut doc, &public).expect("honest signature verifies");
        assert_eq!(doc["id"], json!("https://example.com/activities/1"));
        assert_eq!(doc["type"], json!("Create"));
        assert_eq!(doc["actor"], json!("https://example.com/users/alice"));
        assert_eq!(
            doc["to"],
            json!(["https://www.w3.org/ns/activitystreams#Public"])
        );
        assert_eq!(
            doc["cc"],
            json!(["https://example.com/users/alice/followers"])
        );
        let object = &doc["object"];
        assert_eq!(object["id"], json!("https://example.com/notes/1"));
        assert_eq!(object["content"], json!("<p>hi</p>"));
        assert_eq!(object["summary"], json!("cw"));
        assert_eq!(object["sensitive"], json!(true));
        assert!(doc.get("signature").is_none());
    }

    #[test]
    fn trailing_space_forgery_is_rejected() {
        let (key, public) = test_key();
        let mut genuine = doc_with_inline_sensitive();
        sign_doc(&mut genuine, &key, &now_ld(), None);
        let sig = genuine["signature"].clone();
        let mut forged = doc_with_inline_sensitive();
        forged["id"] = json!("https://example.com/activities/999/activity ");
        forged["object"]["id"] = json!("https://example.com/notes/999 ");
        forged["object"]["content"] = json!("<p>FORGED: never wrote this</p>");
        forged["generator"] = genuine.clone();
        forged["signature"] = sig;
        let err = verify_signature(&mut forged, &public).unwrap_err();
        assert!(matches!(err, LdError::Verification(_)), "{err}");
    }

    #[test]
    fn undefined_terms_are_dropped_from_rebuilt_document() {
        let (key, public) = test_key();
        let mut doc = doc_with_inline_sensitive();
        sign_doc(&mut doc, &key, &now_ld(), None);
        doc["xForged"] = json!({
            "id": "https://example.com/notes/1",
            "type": "Note",
            "content": "FORGED via undefined term"
        });
        verify_and_rebuild(&mut doc, &public).expect("undefined term is not signed");
        assert!(doc.get("xForged").is_none(), "{doc}");
        assert!(!doc.to_string().contains("FORGED"), "{doc}");
        assert_eq!(doc["object"]["sensitive"], json!(true));
    }

    #[test]
    fn expires_and_created_age_are_enforced() {
        let (key, public) = test_key();
        let mut expired = doc_with_inline_sensitive();
        sign_doc(
            &mut expired,
            &key,
            &now_ld(),
            Some("2020-01-01T00:00:00Z"),
        );
        let err = verify_signature(&mut expired, &public).unwrap_err();
        assert!(matches!(&err, LdError::Verification(s) if s.contains("expired")), "{err}");

        let mut old = doc_with_inline_sensitive();
        let created = (Utc::now() - Duration::days(5))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        sign_doc(&mut old, &key, &created, None);
        let err = verify_signature(&mut old, &public).unwrap_err();
        assert!(matches!(&err, LdError::Verification(s) if s.contains("too old")), "{err}");

        // Adding an expires member to an already-signed signature changes the
        // hashed options and must not verify.
        let mut extended = doc_with_inline_sensitive();
        sign_doc(&mut extended, &key, &now_ld(), None);
        extended["signature"]["expires"] = json!("2030-01-01T00:00:00Z");
        let err = verify_signature(&mut extended, &public).unwrap_err();
        assert!(matches!(err, LdError::Verification(_)), "{err}");

        let mut valid = doc_with_inline_sensitive();
        sign_doc(
            &mut valid,
            &key,
            &now_ld(),
            Some("2030-01-01T00:00:00Z"),
        );
        verify_signature(&mut valid, &public).expect("future expires verifies");
    }

    #[test]
    fn invalid_context_url_and_tampered_content_are_rejected() {
        let (key, public) = test_key();
        let mut doc = doc_with_inline_sensitive();
        sign_doc(&mut doc, &key, &now_ld(), None);
        let mut tampered = doc.clone();
        tampered["object"]["content"] = json!("<p>tampered</p>");
        assert!(matches!(
            verify_signature(&mut tampered, &public),
            Err(LdError::Verification(_))
        ));

        let mut local_ctx = doc.clone();
        local_ctx["@context"] = json!(["http://127.0.0.1:8080/context"]);
        let err = verify_signature(&mut local_ctx, &public).unwrap_err();
        assert!(matches!(&err, LdError::Format(s) if s.contains("Invalid @context")), "{err}");
    }

    #[test]
    fn only_id_whitespace_is_stripped_never_content() {
        let (key, public) = test_key();
        let mut doc = doc_with_inline_sensitive();
        doc["object"]["content"] = json!("  padded content  ");
        sign_doc(&mut doc, &key, &now_ld(), None);
        verify_signature(&mut doc, &public).expect("content padding preserved");
        assert_eq!(doc["object"]["content"], json!("  padded content  "));
    }

    #[test]
    fn remote_context_loader_caches_and_never_follows_redirects() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        // 200 JSON-LD: one connection, then a cache hit must not open another
        // (the listener is gone, so a cache miss would fail after retries).
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&requests);
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf);
            seen.fetch_add(1, Ordering::SeqCst);
            let body = r#"{"@context": {"name": "http://xmlns.com/foaf/0.1/name"}}"#;
            let _ = sock.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/ld+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .as_bytes(),
            );
        });
        let url = format!("http://127.0.0.1:{port}/ctx.jsonld");
        let first = load_remote_context(&url).expect("first fetch");
        server.join().unwrap();
        let second = load_remote_context(&url).expect("second fetch must be cached");
        assert_eq!(first, second);
        assert_eq!(requests.load(Ordering::SeqCst), 1, "cache hit did not refetch");

        // 302: three attempts, all to the redirecting URL; target never hit.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_paths = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let paths = Arc::clone(&seen_paths);
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut sock, _)) = listener.accept() else { break };
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("")
                    .to_string();
                paths.lock().unwrap().push(path);
                let _ = sock.write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: /target\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        let redirect_url = format!("http://127.0.0.1:{port}/redirect");
        let err = load_remote_context(&redirect_url).expect_err("redirect status must fail");
        server.join().unwrap();
        assert!(err.to_string().contains("HTTP 302"), "{err}");
        let seen_paths = seen_paths.lock().unwrap();
        assert_eq!(seen_paths.len(), 3, "three attempts made: {seen_paths:?}");
        assert!(seen_paths.iter().all(|p| p == "/redirect"), "{seen_paths:?}");
    }

    #[tokio::test]
    async fn refresh_contexts_downloads_writes_pretty_and_skips_alias_filename() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = std::sync::Arc::clone(&requests);
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept() else { break };
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("");
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let body = if path == "/as" {
                    r#"{"@context":{"name":"http://xmlns.com/foaf/0.1/name"},"x":1}"#
                } else {
                    r#"{"@context":{"key":"https://w3id.org/security#key"}}"#
                };
                let _ = sock.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/ld+json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(), body
                    )
                    .as_bytes(),
                );
            }
        });
        let dir = std::env::temp_dir().join(format!("piefed-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let as_url = format!("http://127.0.0.1:{port}/as");
        let sec_url = format!("http://127.0.0.1:{port}/sec");
        let alias_url = format!("http://127.0.0.1:{port}/alias");
        let entries = [
            (as_url.as_str(), "activitystreams.jsonld"),
            (sec_url.as_str(), "security-v1.jsonld"),
            (alias_url.as_str(), "security-v1.jsonld"),
        ];
        let written = download_contexts_from(&entries, &dir)
            .await
            .expect("download succeeds");
        server.join().unwrap();
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 2, "alias skipped");
        assert_eq!(written.len(), 2);
        assert_eq!(written[0].0, "activitystreams.jsonld");
        assert_eq!(written[0].1, as_url);
        assert_eq!(written[1].0, "security-v1.jsonld");
        let text = std::fs::read_to_string(dir.join("activitystreams.jsonld")).unwrap();
        assert!(text.ends_with('\n'));
        assert!(text.contains("\n  \"@context\": {"), "pretty printed: {text}");
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert!(parsed["@context"].is_object());
        // Loader prefers the on-disk refreshed file over the compiled fallback.
        let from_disk = read_bundled_or_embedded(&dir, "activitystreams.jsonld", "{}");
        assert_eq!(from_disk, text.as_bytes());
        let _ = std::fs::remove_dir_all(&dir);

        // A JSON document without @context is rejected and writes nothing.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf);
            let body = r#"{"notContext":true}"#;
            let _ = sock.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(), body
                )
                .as_bytes(),
            );
        });
        let bad_dir = std::env::temp_dir().join(format!("piefed-ctx-bad-{}", std::process::id()));
        let bad_url = format!("http://127.0.0.1:{port}/bad");
        let err = download_contexts_from(&[(bad_url.as_str(), "bad.jsonld")], &bad_dir)
            .await
            .expect_err("missing @context rejected");
        server.join().unwrap();
        assert!(err.contains("did not return a JSON-LD context"), "{err}");
        assert!(!bad_dir.join("bad.jsonld").exists());
        let _ = std::fs::remove_dir_all(&bad_dir);
    }
}
