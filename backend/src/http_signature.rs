//! HTTP Signatures (draft-cavage-http-signatures-12) — RSA-SHA256,
//! ported from pyfedi's `app/activitypub/signature.py` (Takahe-derived).

use openssl::hash::MessageDigest;
use openssl::pkey::{PKey, Private, Public};
use openssl::rsa::{Padding, Rsa};
use openssl::sign::{Signer, Verifier};
use std::collections::HashMap;

use crate::error::AppError;

fn b64_encode(data: &[u8]) -> String {
    base64::encode(data)
}

fn b64_decode(data: &str) -> Result<Vec<u8>, AppError> {
    base64::decode(data).map_err(|_| AppError::BadRequest("Invalid base64".into()))
}

/// Parse a URL manually (avoids pulling the `url` crate into the backend).
fn parse_url(url: &str) -> Result<(String, String), AppError> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("URL has no scheme: {}", url)))?;
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    Ok((host.to_string(), path.to_string()))
}

/// Generate an RSA-2048 keypair. Returns (private_key_pem, public_key_pem).
pub fn generate_keypair() -> Result<(String, String), AppError> {
    let rsa = Rsa::generate(2048).map_err(|e| {
        AppError::Internal(anyhow::anyhow!("Failed to generate RSA keypair: {}", e))
    })?;
    let pkey = PKey::from_rsa(rsa)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to build PKey: {}", e)))?;
    let private_key = pkey.private_key_to_pem_pkcs8().map_err(|e| {
        AppError::Internal(anyhow::anyhow!("Failed to serialize private key: {}", e))
    })?;
    let public_key = pkey.public_key_to_pem().map_err(|e| {
        AppError::Internal(anyhow::anyhow!("Failed to serialize public key: {}", e))
    })?;
    Ok((
        String::from_utf8_lossy(&private_key).to_string(),
        String::from_utf8_lossy(&public_key).to_string(),
    ))
}

/// Parse a PEM private key.
pub fn load_private_key(pem: &str) -> Result<PKey<Private>, AppError> {
    PKey::private_key_from_pem(pem.as_bytes())
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to parse private key: {}", e)))
}

/// Parse a PEM public key.
pub fn load_public_key(pem: &str) -> Result<PKey<Public>, AppError> {
    PKey::public_key_from_pem(pem.as_bytes())
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to parse public key: {}", e)))
}

/// SHA-256 digest header value: `SHA-256=<base64>`.
pub fn calculate_digest(data: &[u8]) -> String {
    let mut hasher = openssl::hash::Hasher::new(MessageDigest::sha256()).unwrap();
    hasher.update(data).unwrap();
    let digest = hasher.finish().unwrap();
    format!("SHA-256={}", b64_encode(&digest))
}

/// Parse a `Signature` header into its key/value parts (lowercased keys).
fn parse_signature_header(signature: &str) -> HashMap<String, String> {
    let mut bits = HashMap::new();
    for item in signature.split(',') {
        if let Some((name, value)) = item.split_once('=') {
            bits.insert(
                name.trim().to_lowercase(),
                value.trim().trim_matches('"').to_string(),
            );
        }
    }
    bits
}

#[derive(Debug)]
struct SignatureDetails {
    headers: Vec<String>,
    signature: Vec<u8>,
    algorithm: String,
    keyid: String,
}

fn parse_signature(signature: &str) -> Result<SignatureDetails, AppError> {
    let bits = parse_signature_header(signature);
    let headers = bits
        .get("headers")
        .ok_or_else(|| AppError::BadRequest("Signature header missing 'headers'".into()))?
        .split_whitespace()
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
    let signature = bits
        .get("signature")
        .ok_or_else(|| AppError::BadRequest("Signature header missing 'signature'".into()))?;
    let signature = b64_decode(signature)?;
    let algorithm = bits
        .get("algorithm")
        .ok_or_else(|| AppError::BadRequest("Signature header missing 'algorithm'".into()))?
        .to_string();
    let keyid = bits
        .get("keyid")
        .ok_or_else(|| AppError::BadRequest("Signature header missing 'keyid'".into()))?
        .to_string();
    Ok(SignatureDetails {
        headers,
        signature,
        algorithm,
        keyid,
    })
}

/// Extract a single field from the Signature header (used for (created)/(expires)).
fn signature_part(signature: &str, key: &str) -> String {
    parse_signature_header(signature)
        .get(key)
        .cloned()
        .unwrap_or_default()
}

/// Public helper: return the keyId from a `Signature` header, if present.
pub fn signature_key_id(signature: &str) -> Option<String> {
    let keyid = signature_part(signature, "keyid");
    if keyid.is_empty() {
        None
    } else {
        Some(keyid)
    }
}

/// Public helper: return the `algorithm` field from a `Signature` header.
pub fn signature_algorithm(signature: &str) -> Option<String> {
    let alg = signature_part(signature, "algorithm");
    if alg.is_empty() {
        None
    } else {
        Some(alg)
    }
}

fn http_date() -> String {
    // RFC 7231 IMF-fixdate: "Fri, 14 Aug 2026 12:00:00 GMT"
    let now = chrono::Utc::now();
    now.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// Build the signing string for a request per draft-cavage-12.
/// `headers` is a map of header-name -> value. Pseudo-headers
/// `(request-target)`, `(created)` and `(expires)` must be included
/// by the caller if they are part of the signed set.
fn signing_string(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(name, value)| format!("{}: {}", name.to_lowercase(), value))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Verify an HTTP request signature.
///
/// Args:
///   method/path: the request-target of the incoming request
///   headers: all headers of the incoming request (lowercased names)
///   signature_header: the raw `Signature` header value
///   public_key_pem: the actor's public key
///   body: raw request body (used for digest precheck)
pub fn verify_request(
    method: &str,
    path: &str,
    headers: &HashMap<String, String>,
    signature_header: &str,
    public_key_pem: &str,
    body: &[u8],
) -> Result<(), AppError> {
    // 1. The digest binds the body, so it is required exactly when there is a
    //    body. It used to be required unconditionally, which refused every
    //    signed GET — and a signed GET is how authorized-fetch works, so the
    //    port could not authenticate the requests it most needs to.
    if !body.is_empty() {
        let expected_digest = calculate_digest(body);
        let header_digest = headers
            .get("digest")
            .ok_or_else(|| AppError::BadRequest("No digest header present".into()))?;
        if header_digest != &expected_digest {
            return Err(AppError::BadRequest("Digest is incorrect".into()));
        }
    }

    // 2. Parse the signature
    let details = parse_signature(signature_header)?;

    // 3. Reject unknown algorithms (hs2019 is accepted per draft-cavage-12, and
    //    means "the algorithm the key implies"). `ed25519` is the other one in
    //    real use: suki, Mastodon's newer keys and GoToSocial all send it, and a
    //    list of one algorithm is how a peer's correct request gets answered
    //    "unknown algorithm".
    if details.algorithm != "rsa-sha256"
        && details.algorithm != "hs2019"
        && details.algorithm != "ed25519"
    {
        return Err(AppError::BadRequest("Unknown signature algorithm".into()));
    }

    // 4. The signed set must be enough to mean something. The `headers`
    //    parameter is chosen by the sender, so without a floor a signature that
    //    covers nothing but `date` verifies happily — and then an on-path
    //    attacker can replace the body (recomputing the digest the sender did
    //    not sign) or replay the signature at another endpoint.
    //
    //    This is a deliberate divergence from pyfedi, which reads the sender's
    //    list the same way and enforces nothing: every real implementation
    //    (Mastodon, Takahe, Misskey, Lemmy) signs `(request-target)`, and with a
    //    body every one of them signs `digest`, so the floor costs no interop.
    let signed_names: Vec<String> = details.headers.iter().map(|h| h.to_lowercase()).collect();
    if !signed_names.iter().any(|h| h == "(request-target)") {
        return Err(AppError::BadRequest(
            "The signature does not cover (request-target)".into(),
        ));
    }
    if !body.is_empty() && !signed_names.iter().any(|h| h == "digest") {
        return Err(AppError::BadRequest(
            "The signature does not cover the digest, so it does not cover the body".into(),
        ));
    }

    // 5. A correctly-signed old request is still a valid request, forever, to a
    //    verifier that never looks at the clock — because the signature is over
    //    the old Date too. Upstream refuses a Date more than an hour away
    //    ("Date is too far away", app/activitypub/signature.py:392) and so must
    //    this; `(expires)`, when the sender gives one, is the sender's own
    //    deadline and is honoured.
    let date = headers
        .get("date")
        .ok_or_else(|| AppError::BadRequest("No date header present".into()))?;
    let skew = parse_http_date_utc(date)
        .map(|d| (chrono::Utc::now() - d).num_seconds())
        .ok_or_else(|| AppError::BadRequest("Date header is not a valid HTTP date".into()))?;
    if skew.abs() > SIGNATURE_MAX_DATE_SKEW_SECS {
        return Err(AppError::BadRequest(format!(
            "Date is too far from now ({}s, limit {}s)",
            skew, SIGNATURE_MAX_DATE_SKEW_SECS
        )));
    }
    if signed_names.iter().any(|h| h == "(expires)") {
        // draft-cavage-12 §2.1.3: `(created)` and `(expires)` are **integer unix
        // seconds**, carried as parameters of the Signature header — not an HTTP
        // date, and not a header line of their own. (A header literally named
        // `(expires)` could not exist on the wire: `(` is not a token character.)
        let expires = signature_part(signature_header, "expires");
        let expires_at: i64 = expires
            .trim()
            .parse()
            .map_err(|_| AppError::BadRequest("(expires) is not a unix timestamp".into()))?;
        if chrono::Utc::now().timestamp() > expires_at {
            return Err(AppError::BadRequest("The request has expired".into()));
        }
    }

    // 6. Build the signed string from the listed headers
    let mut signed: Vec<(String, String)> = Vec::new();
    for name in &details.headers {
        let value = match name.as_str() {
            "(request-target)" => format!("{} {}", method.to_lowercase(), path),
            "(created)" => signature_part(signature_header, "created"),
            "(expires)" => signature_part(signature_header, "expires"),
            "host" => headers.get("host").cloned().unwrap_or_default(),
            "content-type" => headers.get("content-type").cloned().unwrap_or_default(),
            "content-length" => headers.get("content-length").cloned().unwrap_or_default(),
            other => headers.get(other).cloned().unwrap_or_default(),
        };
        signed.push((name.clone(), value));
    }
    let cleartext = signing_string(&signed);

    // Debug aid (only in tests): print what we're verifying against
    #[cfg(test)]
    eprintln!(
        "verify: cleartext={:?} algorithm={} headers={:?}",
        cleartext, details.algorithm, details.headers
    );

    // 7. Verify. draft-cavage names the algorithm in the header, and implementations do not agree on it: this port signs
    //    RSA-SHA256, while suki (and the Mastodon-class servers suki was written to federate with) sign ed25519. The
    //    signature therefore has to be checked with the algorithm the sender declared — a verifier that only knows RSA
    //    answers "Signature mismatch" to a perfectly good ed25519 request, which reads as a forgery and sends an operator
    //    looking for the bug in the other instance.
    let public_key = load_public_key(public_key_pem)?;
    if details.algorithm.eq_ignore_ascii_case("ed25519") {
        let mut verifier = Verifier::new_without_digest(&public_key)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Verifier init failed: {}", e)))?;
        let ok = verifier
            .verify_oneshot(&details.signature, cleartext.as_bytes())
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Verify failed: {}", e)))?;
        return if ok {
            Ok(())
        } else {
            Err(AppError::BadRequest("Signature mismatch".into()))
        };
    }

    // 8. Verify RSA-SHA256 PKCS1v15
    let mut verifier = Verifier::new(MessageDigest::sha256(), &public_key)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Verifier init failed: {}", e)))?;
    verifier
        .set_rsa_padding(Padding::PKCS1)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to set RSA padding: {}", e)))?;
    verifier
        .update(cleartext.as_bytes())
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Verifier update failed: {}", e)))?;
    let ok = verifier
        .verify(&details.signature)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Verify failed: {}", e)))?;
    if ok {
        Ok(())
    } else {
        Err(AppError::BadRequest("Signature mismatch".into()))
    }
}

/// How far a request's `Date` may be from now. Upstream's `precheck` uses one
/// hour (`app/activitypub/signature.py:392`); a request outside the window is
/// refused whether it is old (replay) or from the future (a sender whose clock
/// is wrong, or a forged Date).
pub const SIGNATURE_MAX_DATE_SKEW_SECS: i64 = 3600;

/// Parse an IMF-fixdate (`Fri, 14 Aug 2026 12:00:00 GMT`) as UTC.
fn parse_http_date_utc(value: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let v = value.trim();
    // The form every fediverse implementation sends (`formatdate(usegmt=True)`).
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(v, "%a, %d %b %Y %H:%M:%S GMT") {
        return Some(chrono::DateTime::from_naive_utc_and_offset(
            naive,
            chrono::Utc,
        ));
    }
    // A numeric zone ("Fri, 14 Aug 2026 12:00:00 +0000") — RFC 2822 is what
    // Python's `parsedate_to_datetime` (upstream's parser) accepts beyond IMF-fixdate.
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(v) {
        return Some(dt.with_timezone(&chrono::Utc));
    }
    None
}

/// Sign a request (outbound) and return the headers to attach.
///
/// Mirrors pyfedi's `HttpSignature.signed_request` exactly:
/// signs `(request-target)`, `Host`, `Date` and (if body present)
/// `Digest` and `Content-Type` with RSA-SHA256 / PKCS1v15.
pub fn sign_request(
    method: &str,
    url: &str,
    body: Option<&[u8]>,
    private_key_pem: &str,
    key_id: &str,
) -> Result<HashMap<String, String>, AppError> {
    let (host, path) = parse_url(url)?;
    let date = http_date();

    let mut signed_headers: Vec<(String, String)> = vec![
        (
            "(request-target)".into(),
            format!("{} {}", method.to_lowercase(), path),
        ),
        ("host".into(), host.clone()),
        ("date".into(), date.clone()),
    ];

    let mut request_headers: Vec<(String, String)> =
        vec![("Host".into(), host), ("Date".into(), date)];
    if let Some(body_bytes) = body {
        let digest = calculate_digest(body_bytes);
        signed_headers.push(("digest".into(), digest.clone()));
        signed_headers.push(("content-type".into(), "application/activity+json".into()));
        request_headers.push(("Digest".into(), digest));
        request_headers.push(("Content-Type".into(), "application/activity+json".into()));
    }

    let cleartext = signing_string(&signed_headers);
    let private_key = load_private_key(private_key_pem)?;
    let mut signer = Signer::new(MessageDigest::sha256(), &private_key)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Signer init failed: {}", e)))?;
    signer
        .set_rsa_padding(Padding::PKCS1)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to set RSA padding: {}", e)))?;
    signer
        .update(cleartext.as_bytes())
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Signer update failed: {}", e)))?;
    let signature = signer
        .sign_to_vec()
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Sign failed: {}", e)))?;

    let header_names = signed_headers
        .iter()
        .map(|(n, _)| n.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    let sig_b64 = b64_encode(&signature);
    let signature_value = format!(
        "keyId=\"{}\",headers=\"{}\",signature=\"{}\",algorithm=\"rsa-sha256\"",
        key_id, header_names, sig_b64
    );
    request_headers.push(("Signature".into(), signature_value));
    request_headers.push((
        "User-Agent".into(),
        format!(
            "PieFed-RS/{}; +https://{}",
            env!("CARGO_PKG_VERSION"),
            domain_name()
        ),
    ));
    request_headers.push((
        "Accept".into(),
        "application/activity+json, application/ld+json".into(),
    ));

    let map: HashMap<String, String> = request_headers.into_iter().map(|(k, v)| (k, v)).collect();
    Ok(map)
}

/// The configured domain (DOMAIN env var, defaulting to localhost).
fn domain_name() -> String {
    std::env::var("DOMAIN").unwrap_or_else(|_| "localhost".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_keypair() {
        let (private_key, public_key) = generate_keypair().unwrap();
        assert!(private_key.contains("BEGIN PRIVATE KEY"));
        assert!(public_key.contains("BEGIN PUBLIC KEY"));
        // Round-trip parsing
        assert!(load_private_key(&private_key).is_ok());
        assert!(load_public_key(&public_key).is_ok());
    }

    #[test]
    fn test_digest() {
        let d = calculate_digest(b"hello world");
        assert!(d.starts_with("SHA-256="));
        let decoded = base64::decode(d.trim_start_matches("SHA-256=")).unwrap();
        assert_eq!(decoded.len(), 32);
    }

    #[test]
    fn test_sign_and_verify_roundtrip() {
        let (private_key, public_key) = generate_keypair().unwrap();
        let body = b"{\"type\":\"Follow\"}";
        let headers = sign_request(
            "POST",
            "https://example.com/inbox",
            Some(body),
            &private_key,
            "https://example.com/u/alice#main-key",
        )
        .unwrap();
        let signature = headers.get("Signature").unwrap().clone();

        let mut incoming: HashMap<String, String> = HashMap::new();
        incoming.insert("host".into(), "example.com".into());
        incoming.insert("date".into(), headers.get("Date").unwrap().clone());
        incoming.insert("digest".into(), headers.get("Digest").unwrap().clone());
        incoming.insert("content-type".into(), "application/activity+json".into());
        incoming.insert("signature".into(), signature.clone());

        verify_request(
            "POST",
            "/inbox",
            &incoming,
            &incoming["signature"],
            &public_key,
            body,
        )
        .unwrap();

        // Tampered body fails digest check
        let bad = verify_request(
            "POST",
            "/inbox",
            &incoming,
            &incoming["signature"],
            &public_key,
            b"{\"type\":\"Evil\"}",
        );
        assert!(bad.is_err());

        // Tampered signature fails
        incoming.insert(
            "signature".into(),
            signature.replace("signature=\"", "signature=\"A"),
        );
        let bad2 = verify_request(
            "POST",
            "/inbox",
            &incoming,
            &incoming["signature"],
            &public_key,
            body,
        );
        assert!(bad2.is_err());
    }

    #[test]
    fn test_signature_part_extraction() {
        let sig = "keyId=\"https://example.com/u/alice#main-key\",headers=\"(request-target) host date\",signature=\"YWJj\",algorithm=\"rsa-sha256\"";
        assert_eq!(
            signature_part(sig, "keyid"),
            "https://example.com/u/alice#main-key"
        );
        assert_eq!(signature_part(sig, "algorithm"), "rsa-sha256");
    }
    // ---------------------------------------------------------------------
    // A verifier cannot assume the sender used OUR signer. These helpers sign
    // like a hostile-but-well-formed sender: an explicit `Date`, an explicit
    // header list, and whatever the test wants covered.
    // ---------------------------------------------------------------------

    fn date_offset(secs: i64) -> String {
        (chrono::Utc::now() + chrono::Duration::seconds(secs))
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string()
    }

    struct SignedRequest {
        signature_header: String,
        headers: HashMap<String, String>,
    }

    #[allow(clippy::too_many_arguments)]
    fn sign_with(
        method: &str,
        path: &str,
        host: &str,
        date: &str,
        body: Option<&[u8]>,
        header_names: &[&str],
        private_key_pem: &str,
        key_id: &str,
        expires: Option<&str>,
    ) -> SignedRequest {
        let mut headers: HashMap<String, String> = HashMap::new();
        headers.insert("host".into(), host.to_string());
        headers.insert("date".into(), date.to_string());
        if let Some(b) = body {
            headers.insert("digest".into(), calculate_digest(b));
            headers.insert("content-type".into(), "application/activity+json".into());
        }
        if let Some(e) = expires {
            // A draft-cavage sender puts these on the wire as ordinary headers and
            // lists their names in `headers=` — the parser only learns they are
            // pseudo-headers from the list.
            headers.insert("(expires)".into(), e.to_string());
        }
        let mut signed: Vec<(String, String)> = Vec::new();
        for name in header_names {
            let value = match *name {
                "(request-target)" => format!("{} {}", method.to_lowercase(), path),
                "(created)" => date.to_string(),
                "(expires)" => expires.unwrap_or_default().to_string(),
                other => headers.get(other).cloned().unwrap_or_default(),
            };
            signed.push(((*name).to_string(), value));
        }
        let cleartext = signing_string(&signed);
        let key = load_private_key(private_key_pem).unwrap();
        let mut signer = Signer::new(MessageDigest::sha256(), &key).unwrap();
        signer.set_rsa_padding(Padding::PKCS1).unwrap();
        signer.update(cleartext.as_bytes()).unwrap();
        let signature = signer.sign_to_vec().unwrap();
        let list = header_names
            .iter()
            .map(|s| s.to_lowercase())
            .collect::<Vec<_>>()
            .join(" ");
        let mut signature_header = format!(
            "keyId=\"{}\",headers=\"{}\",signature=\"{}\",algorithm=\"rsa-sha256\"",
            key_id,
            list,
            b64_encode(&signature)
        );
        if let Some(e) = expires {
            signature_header.push_str(&format!(",expires=\"{}\"", e));
        }
        SignedRequest {
            signature_header,
            headers,
        }
    }

    const TEST_KEY_ID: &str = "https://example.com/u/alice#main-key";

    // --------------------------- the positive control ---------------------------
    // Without this, every rejection below could be "it rejects everything".

    #[test]
    fn test_a_fresh_fully_signed_request_is_accepted() {
        let (private_key, public_key) = generate_keypair().unwrap();
        let body = br#"{"type":"Follow"}"#;
        let req = sign_with(
            "POST",
            "/inbox",
            "example.com",
            &date_offset(0),
            Some(body),
            &["(request-target)", "host", "date", "digest", "content-type"],
            &private_key,
            TEST_KEY_ID,
            None,
        );
        let result = verify_request(
            "POST",
            "/inbox",
            &req.headers,
            &req.signature_header,
            &public_key,
            body,
        );
        assert!(result.is_ok(), "a fresh, fully signed request must verify: {:?}", result);
    }

    #[test]
    fn test_a_signed_get_with_no_body_needs_no_digest() {
        let (private_key, public_key) = generate_keypair().unwrap();
        let req = sign_with(
            "GET",
            "/u/alice",
            "example.com",
            &date_offset(0),
            None,
            &["(request-target)", "host", "date"],
            &private_key,
            TEST_KEY_ID,
            None,
        );
        let result = verify_request(
            "GET",
            "/u/alice",
            &req.headers,
            &req.signature_header,
            &public_key,
            b"",
        );
        assert!(result.is_ok(), "a bodyless GET must verify without a digest: {:?}", result);
    }

    // --------------------------- the holes ---------------------------

    /// Upstream's `precheck` rejects a `Date` more than an hour from now
    /// ("Date is too far away", `app/activitypub/signature.py:392`). Without it a
    /// captured request is valid forever: the signature is over the old date, so
    /// nothing about it is stale to a verifier that never looks.
    #[test]
    fn test_a_replayed_old_request_is_rejected() {
        let (private_key, public_key) = generate_keypair().unwrap();
        let body = br#"{"type":"Follow"}"#;
        let req = sign_with(
            "POST",
            "/inbox",
            "example.com",
            &date_offset(-7200), // two hours old, correctly signed
            Some(body),
            &["(request-target)", "host", "date", "digest", "content-type"],
            &private_key,
            TEST_KEY_ID,
            None,
        );
        let result = verify_request(
            "POST",
            "/inbox",
            &req.headers,
            &req.signature_header,
            &public_key,
            body,
        );
        assert!(
            result.is_err(),
            "a two-hour-old request must be refused; the signature over an old Date \
             is not evidence that the request is current"
        );
    }

    /// The signature must cover the request target. Otherwise it is a signature
    /// over a payload, usable at any endpoint.
    #[test]
    fn test_a_signature_that_omits_the_request_target_is_rejected() {
        let (private_key, public_key) = generate_keypair().unwrap();
        let body = br#"{"type":"Follow"}"#;
        let req = sign_with(
            "POST",
            "/inbox",
            "example.com",
            &date_offset(0),
            Some(body),
            &["host", "date", "digest", "content-type"],
            &private_key,
            TEST_KEY_ID,
            None,
        );
        let result = verify_request(
            "POST",
            "/inbox",
            &req.headers,
            &req.signature_header,
            &public_key,
            body,
        );
        assert!(result.is_err(), "the signed set must include (request-target)");
    }

    /// The digest is what binds the body; a signature that does not cover the
    /// digest lets an on-path attacker swap the body and recompute the digest.
    #[test]
    fn test_a_body_swap_behind_a_minimal_signature_is_rejected() {
        let (private_key, public_key) = generate_keypair().unwrap();
        let original = br#"{"type":"Follow"}"#;
        // Signed over just the target, host and date — everything a sender needs
        // to make the request *look* signed.
        let req = sign_with(
            "POST",
            "/inbox",
            "example.com",
            &date_offset(0),
            Some(original),
            &["(request-target)", "host", "date"],
            &private_key,
            TEST_KEY_ID,
            None,
        );
        // The attacker keeps the signature and sends a different body, with the
        // digest header recomputed to match — which the plain digest precheck
        // accepts.
        let swapped = br#"{"type":"Delete","object":"https://example.com/u/bob"}"#;
        let mut headers = req.headers.clone();
        headers.insert("digest".into(), calculate_digest(swapped));
        let result = verify_request(
            "POST",
            "/inbox",
            &headers,
            &req.signature_header,
            &public_key,
            swapped,
        );
        assert!(
            result.is_err(),
            "with a body present the signature must cover `digest`, or the body is \
             bound to nothing"
        );
    }

    /// `(expires)` is in the draft and upstream reads it; honouring it is the
    /// sender's way to say "this is dead after now".
    #[test]
    fn test_a_request_past_its_own_expiry_is_rejected() {
        let (private_key, public_key) = generate_keypair().unwrap();
        let body = br#"{"type":"Follow"}"#;
        let req = sign_with(
            "POST",
            "/inbox",
            "example.com",
            &date_offset(0),
            Some(body),
            &["(request-target)", "host", "date", "(expires)", "digest", "content-type"],
            &private_key,
            TEST_KEY_ID,
            // unix seconds, expired a minute ago (draft-cavage-12 §2.1.3)
            Some(&(chrono::Utc::now().timestamp() - 60).to_string()),
        );
        let result = verify_request(
            "POST",
            "/inbox",
            &req.headers,
            &req.signature_header,
            &public_key,
            body,
        );
        assert!(result.is_err(), "a request that has expired must be refused");
    }
}

