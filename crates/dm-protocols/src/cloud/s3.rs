//! Zero-SDK AWS Signature Version 4 (`AWS4-HMAC-SHA256`) signer & S3/R2/GCS
//! endpoint resolver built strictly on workspace `hmac 0.13.0` + `sha2 0.11.3`
//! over `dm-net` (`ADR-025`, `T27`).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use dm_core::error::NetError;
use dm_core::traits::RangeRequest;
use dm_net::SecureHttpTransport;
use dm_net::redirect::validate_request_url;
use dm_protocol::Redacted;
use dm_protocol::v1::{Http3Mode, ProxySpec};
use dm_storage::encode_hex_lower;
use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::{Digest as _, Sha256};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::cloud::CloudError;

type HmacSha256 = Hmac<Sha256>;

/// Empty payload SHA-256 digest constant (`e3b0c442...`).
pub const EMPTY_PAYLOAD_SHA256: &str =
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Credentials for AWS SigV4 signing (supplied from `SecretVault`).
#[derive(Debug, Clone)]
pub struct SigV4Credentials {
    pub access_key_id: Redacted<String>,
    pub secret_access_key: Redacted<String>,
    pub session_token: Option<Redacted<String>>,
    pub region: String,
    pub service: String,
}

/// Parameters for computing an AWS SigV4 signature.
#[derive(Debug, Clone)]
pub struct SigV4Request<'a> {
    pub method: &'a str,
    pub canonical_uri: &'a str,
    pub canonical_query: &'a str,
    /// Must include `host` and `x-amz-date` (plus `x-amz-security-token` if present).
    pub headers: &'a BTreeMap<String, String>,
    pub payload_sha256: &'a str,
    /// UTC ISO-8601 basic timestamp (`YYYYMMDDTHHMMSSZ`).
    pub amz_date: &'a str,
}

/// Output headers produced by [`sign_aws_sigv4`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigV4Signature {
    pub canonical_request: String,
    pub string_to_sign: String,
    pub signature_hex: String,
    pub authorization_header: String,
    pub signed_headers: String,
    pub credential_scope: String,
}

/// Parsed `s3://bucket/key` target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedS3Uri {
    pub bucket: String,
    pub key: String,
}

/// Parses `s3://bucket/key`.
pub fn parse_s3_uri(raw: &str) -> Result<ParsedS3Uri, CloudError> {
    let trimmed = raw.trim();
    if trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(CloudError::InvalidUri(
            "control character in s3:// URI".to_owned(),
        ));
    }
    let rest = trimmed
        .strip_prefix("s3://")
        .ok_or_else(|| CloudError::InvalidUri("expected s3:// scheme".to_owned()))?;
    let (bucket, key) = rest.split_once('/').ok_or_else(|| {
        CloudError::InvalidUri("s3:// URI must include bucket and key".to_owned())
    })?;
    if bucket.is_empty() || key.is_empty() {
        return Err(CloudError::InvalidUri(
            "s3:// bucket and key must be non-empty".to_owned(),
        ));
    }
    // The bucket becomes part of a signed URL, so it must not be able to change the host or path.
    if !bucket
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(CloudError::InvalidUri(
            "s3:// bucket name has a character outside [A-Za-z0-9._-]".to_owned(),
        ));
    }
    if key.split('/').any(|seg| seg == "..") {
        return Err(CloudError::InvalidUri(
            "parent traversal '..' rejected in s3:// key".to_owned(),
        ));
    }
    Ok(ParsedS3Uri {
        bucket: bucket.to_owned(),
        key: key.to_owned(),
    })
}

/// Builds a path-style or virtual-hosted HTTPS URL for S3 / R2 / GCS / custom endpoints.
pub fn build_s3_endpoint_url(
    parsed: &ParsedS3Uri,
    custom_endpoint: Option<&str>,
    region: &str,
    allow_private_network: bool,
) -> Result<Url, CloudError> {
    let encoded_key = parsed
        .key
        .split('/')
        .map(aws_uri_encode)
        .collect::<Vec<_>>()
        .join("/");
    let url_str = if let Some(ep) = custom_endpoint {
        let base = ep.trim().trim_end_matches('/');
        format!("{base}/{}/{encoded_key}", aws_uri_encode(&parsed.bucket))
    } else {
        let clean_region = if region.trim().is_empty() {
            "us-east-1"
        } else {
            region.trim()
        };
        format!(
            "https://{}.s3.{clean_region}.amazonaws.com/{encoded_key}",
            parsed.bucket
        )
    };
    validate_request_url(&url_str, allow_private_network).map_err(|e| match e {
        NetError::SsrfBlocked(msg) => CloudError::SsrfBlocked(msg),
        other => CloudError::InvalidUri(other.to_string()),
    })
}

/// Computes canonical AWS Signature Version 4 (`AWS4-HMAC-SHA256`).
pub fn sign_aws_sigv4(req: &SigV4Request<'_>, creds: &SigV4Credentials) -> SigV4Signature {
    let date_stamp = &req.amz_date[..8.min(req.amz_date.len())];
    let credential_scope = format!(
        "{date_stamp}/{}/{}/aws4_request",
        creds.region, creds.service
    );

    // Lowercase keys, trim & collapse internal whitespace on header values, sort lexically.
    let mut normalized: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in req.headers {
        let lk = k.trim().to_ascii_lowercase();
        let norm_v = v.split_whitespace().collect::<Vec<_>>().join(" ");
        normalized.insert(lk, norm_v);
    }

    let mut canonical_headers = String::new();
    let mut signed_keys = Vec::with_capacity(normalized.len());
    for (k, v) in &normalized {
        let _ = writeln!(&mut canonical_headers, "{k}:{v}");
        signed_keys.push(k.as_str());
    }
    let signed_headers = signed_keys.join(";");

    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        req.method.to_ascii_uppercase(),
        req.canonical_uri,
        req.canonical_query,
        canonical_headers,
        signed_headers,
        req.payload_sha256
    );

    let hashed_canonical = encode_hex_lower(&Sha256::digest(canonical_request.as_bytes()));
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{}\n{}",
        req.amz_date, credential_scope, hashed_canonical
    );

    let k_secret = format!("AWS4{}", creds.secret_access_key.expose_secret());
    let k_date = hmac_sha256(k_secret.as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, creds.region.as_bytes());
    let k_service = hmac_sha256(&k_region, creds.service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let sig_bytes = hmac_sha256(&k_signing, string_to_sign.as_bytes());
    let signature_hex = encode_hex_lower(&sig_bytes);

    let authorization_header = format!(
        "AWS4-HMAC-SHA256 Credential={}/{}, SignedHeaders={}, Signature={}",
        creds.access_key_id.expose_secret(),
        credential_scope,
        signed_headers,
        signature_hex
    );

    SigV4Signature {
        canonical_request,
        string_to_sign,
        signature_hex,
        authorization_header,
        signed_headers,
        credential_scope,
    }
}

/// Builds signed `dm-net` request headers for an S3 `GET` request.
pub fn build_signed_s3_headers(
    url: &Url,
    creds: &SigV4Credentials,
    amz_date: &str,
) -> BTreeMap<String, Redacted<String>> {
    let host_header = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap_or("")),
        None => url.host_str().unwrap_or("").to_owned(),
    };
    let mut to_sign = BTreeMap::new();
    to_sign.insert("host".to_owned(), host_header);
    to_sign.insert(
        "x-amz-content-sha256".to_owned(),
        EMPTY_PAYLOAD_SHA256.to_owned(),
    );
    to_sign.insert("x-amz-date".to_owned(), amz_date.to_owned());
    if let Some(ref tok) = creds.session_token {
        to_sign.insert(
            "x-amz-security-token".to_owned(),
            tok.expose_secret().to_owned(),
        );
    }

    let canonical_query = canonicalize_query(url);
    let sig = sign_aws_sigv4(
        &SigV4Request {
            method: "GET",
            canonical_uri: url.path(),
            canonical_query: &canonical_query,
            headers: &to_sign,
            payload_sha256: EMPTY_PAYLOAD_SHA256,
            amz_date,
        },
        creds,
    );

    let mut out = BTreeMap::new();
    out.insert(
        "Authorization".to_owned(),
        Redacted::new(sig.authorization_header),
    );
    out.insert("x-amz-date".to_owned(), Redacted::new(amz_date.to_owned()));
    out.insert(
        "x-amz-content-sha256".to_owned(),
        Redacted::new(EMPTY_PAYLOAD_SHA256.to_owned()),
    );
    if let Some(ref tok) = creds.session_token {
        out.insert("x-amz-security-token".to_owned(), tok.clone());
    }
    out
}

/// Fetches an S3 object (bounded `<= max_bytes`) through `dm-net`, enforcing
/// `allow_private_network` (`false` default) and stripping `Authorization` +
/// `x-amz-security-token` automatically on any cross-origin redirect.
#[allow(clippy::too_many_arguments)]
pub async fn fetch_s3_object_bounded(
    transport: &SecureHttpTransport,
    s3_uri: &str,
    custom_endpoint: Option<&str>,
    creds: &SigV4Credentials,
    amz_date: &str,
    allow_private_network: bool,
    proxy: Option<&ProxySpec>,
    max_bytes: usize,
    cancel: CancellationToken,
) -> Result<Vec<u8>, CloudError> {
    let parsed = parse_s3_uri(s3_uri)?;
    let url = build_s3_endpoint_url(
        &parsed,
        custom_endpoint,
        &creds.region,
        allow_private_network,
    )?;
    let headers = build_signed_s3_headers(&url, creds, amz_date);

    let resp = transport
        .get_bounded(
            url.as_str(),
            headers,
            None,
            proxy,
            allow_private_network,
            None,
            max_bytes,
            cancel,
        )
        .await
        .map_err(|e| match e {
            NetError::SsrfBlocked(msg) => CloudError::SsrfBlocked(msg),
            NetError::Cancelled => CloudError::Cancelled,
            other => CloudError::Network(other.to_string()),
        })?;
    if !(200..300).contains(&resp.status) {
        return Err(CloudError::ApiError {
            status: resp.status,
            detail: String::from_utf8_lossy(&resp.body).into_owned(),
        });
    }
    Ok(resp.body)
}

/// Opens a streaming ranged S3 request through `dm-net` (for large objects).
#[allow(clippy::too_many_arguments)]
pub async fn open_s3_stream(
    transport: &SecureHttpTransport,
    s3_uri: &str,
    custom_endpoint: Option<&str>,
    creds: &SigV4Credentials,
    amz_date: &str,
    range: Option<(u64, u64)>,
    allow_private_network: bool,
    proxy: Option<ProxySpec>,
    cancel: CancellationToken,
) -> Result<Box<dyn dm_core::traits::ByteChunkStream>, CloudError> {
    let parsed = parse_s3_uri(s3_uri)?;
    let url = build_s3_endpoint_url(
        &parsed,
        custom_endpoint,
        &creds.region,
        allow_private_network,
    )?;
    let headers = build_signed_s3_headers(&url, creds, amz_date);
    transport
        .open_range_stream_with_cancel(
            RangeRequest {
                url: url.as_str().to_owned(),
                referrer_url: None,
                headers,
                proxy,
                allow_private_network,
                http3_mode: Http3Mode::Auto,
                range,
                if_range: None,
            },
            cancel,
        )
        .await
        .map_err(|e| match e {
            NetError::SsrfBlocked(msg) => CloudError::SsrfBlocked(msg),
            NetError::Cancelled => CloudError::Cancelled,
            other => CloudError::Network(other.to_string()),
        })
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC-SHA256 accepts any key length");
    mac.update(msg);
    let out = mac.finalize().into_bytes();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

/// Canonicalizes a URL's query string per AWS SigV4 rules: splits raw
/// `url.query()` on `&` and `split_once('=')`, percent-decodes `%XX` **only**
/// (never treating literal `+` as space!), RFC 3986 encodes each component via
/// [`aws_uri_encode`], sorts lexicographically by `(encoded_k, encoded_v)`, and
/// joins with `&`.
pub fn canonicalize_query(url: &Url) -> String {
    let Some(raw) = url.query() else {
        return String::new();
    };
    if raw.is_empty() {
        return String::new();
    }
    let mut pairs: Vec<(String, String)> = raw
        .split('&')
        .filter(|seg| !seg.is_empty())
        .map(|seg| {
            let (k, v) = seg.split_once('=').unwrap_or((seg, ""));
            (
                aws_uri_encode_bytes(&percent_decode_strict(k)),
                aws_uri_encode_bytes(&percent_decode_strict(v)),
            )
        })
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Decodes `%XX` hex escapes **only**, preserving literal `+` verbatim.
fn percent_decode_strict(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// RFC 3986 encoding matching AWS SigV4 rules (`A-Z a-z 0-9 - _ . ~` unencoded).
pub fn aws_uri_encode(input: &str) -> String {
    aws_uri_encode_bytes(input.as_bytes())
}

fn aws_uri_encode_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::parse_s3_uri;

    #[test]
    fn a_bucket_name_cannot_change_the_request_host() {
        for uri in [
            "s3://attacker.example?/k",
            "s3://a#b/k",
            "s3://u@host/k",
            "s3://a:1/k",
        ] {
            assert!(parse_s3_uri(uri).is_err(), "{uri}");
        }
        assert!(parse_s3_uri("s3://my-bucket.v2/k").is_ok());
    }
}
