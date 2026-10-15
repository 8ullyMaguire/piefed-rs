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
    // 1. Precheck: digest must be present and match the body
    let expected_digest = calculate_digest(body);
    let header_digest = headers
        .get("digest")
        .ok_or_else(|| AppError::BadRequest("No digest header present".into()))?;
    if header_digest != &expected_digest {
        return Err(AppError::BadRequest("Digest is incorrect".into()));
    }

    // 2. Parse the signature
    let details = parse_signature(signature_header)?;

    // 3. Reject unknown algorithms (hs2019 is accepted per draft-cavage-12)
    if details.algorithm != "rsa-sha256" && details.algorithm != "hs2019" {
        return Err(AppError::BadRequest("Unknown signature algorithm".into()));
    }

    // 4. Build the signed string from the listed headers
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

    // 5. Verify RSA-SHA256 PKCS1v15
    let public_key = load_public_key(public_key_pem)?;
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
}
