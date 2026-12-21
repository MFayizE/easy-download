//! Zero-SDK Hugging Face Hub resolver (`hf://org/repo/path[@rev]`, `OD-5.3`, `T27`).
//!
//! Uses a **non-redirecting** single-hop request so `Authorization: Bearer <hf_token>`
//! is transmitted STRICTLY to `huggingface.co` (never forwarded on 302 to CDN hosts!),
//! extracting `X-Linked-Etag` (SHA-256), `X-Xet-Hash`, and `X-Linked-Size`.

use std::collections::BTreeMap;

use dm_core::error::NetError;
use dm_net::SecureHttpTransport;
use dm_net::redirect::validate_request_url;
use dm_protocol::Redacted;
use dm_protocol::v1::ProxySpec;
use tokio_util::sync::CancellationToken;

use crate::cloud::{CloudError, ResolvedCloudTarget, normalize_sha256_hex};

/// Default Hugging Face Hub origin.
pub const DEFAULT_HF_BASE_URL: &str = "https://huggingface.co";
const MAX_HF_META_BYTES: usize = 64 * 1024;

/// Parsed `hf://org/repo/path[@rev]` descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedHfUri {
    pub org: String,
    pub repo: String,
    pub revision: String,
    pub file_path: String,
    pub filename: String,
}

/// Parses `hf://org/repo/path/to/file[@rev]` (default `rev = "main"`).
pub fn parse_hf_uri(raw: &str) -> Result<ParsedHfUri, CloudError> {
    let trimmed = raw.trim();
    if trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(CloudError::InvalidUri(
            "control character in hf:// URI".to_owned(),
        ));
    }
    let rest = trimmed
        .strip_prefix("hf://")
        .ok_or_else(|| CloudError::InvalidUri("expected hf:// scheme".to_owned()))?;
    let (body, revision) = match rest.rsplit_once('@') {
        Some((b, rev)) if !rev.is_empty() && !rev.contains('/') => (b, rev.to_owned()),
        Some(_) => {
            return Err(CloudError::InvalidUri(
                "invalid @revision suffix in hf:// URI".to_owned(),
            ));
        }
        None => (rest, "main".to_owned()),
    };

    let mut parts = body.splitn(3, '/');
    let org = parts
        .next()
        .filter(|s| !s.is_empty() && *s != ".." && *s != ".")
        .ok_or_else(|| CloudError::InvalidUri("missing HF org".to_owned()))?;
    let repo = parts
        .next()
        .filter(|s| !s.is_empty() && *s != ".." && *s != ".")
        .ok_or_else(|| CloudError::InvalidUri("missing HF repo".to_owned()))?;
    let file_path = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CloudError::InvalidUri("missing HF file path".to_owned()))?;

    if file_path
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(CloudError::InvalidUri(
            "unsafe path segment in hf:// URI".to_owned(),
        ));
    }
    let raw_name = file_path.rsplit('/').next().unwrap_or(file_path);
    let filename = crate::metalink::validate_metalink_filename(raw_name)
        .map_err(|e| CloudError::InvalidUri(format!("unsafe HF filename: {e}")))?;

    Ok(ParsedHfUri {
        org: org.to_owned(),
        repo: repo.to_owned(),
        revision,
        file_path: file_path.to_owned(),
        filename,
    })
}

/// Resolves an `hf://` URI via a single non-redirecting hop.
///
/// When Hugging Face replies `301/302/303/307/308`, returns an **unauthenticated**
/// [`ResolvedCloudTarget`] (`headers` is empty!) pointing to the signed CDN `Location`
/// along with `X-Linked-Etag` (SHA-256), `X-Xet-Hash`, and `X-Linked-Size`.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_hf_uri(
    transport: &SecureHttpTransport,
    hf_uri: &str,
    base_url: Option<&str>,
    hf_token: Option<&Redacted<String>>,
    allow_private_network: bool,
    proxy: Option<&ProxySpec>,
    cancel: CancellationToken,
) -> Result<ResolvedCloudTarget, CloudError> {
    let parsed = parse_hf_uri(hf_uri)?;
    let origin = base_url
        .unwrap_or(DEFAULT_HF_BASE_URL)
        .trim_end_matches('/');
    let resolve_url = format!(
        "{origin}/{}/{}/resolve/{}/{}",
        parsed.org, parsed.repo, parsed.revision, parsed.file_path
    );
    let base_url =
        validate_request_url(&resolve_url, allow_private_network).map_err(|e| match e {
            NetError::SsrfBlocked(msg) => CloudError::SsrfBlocked(msg),
            other => CloudError::InvalidUri(other.to_string()),
        })?;

    let mut headers = BTreeMap::new();
    if let Some(tok) = hf_token {
        headers.insert(
            "Authorization".to_owned(),
            Redacted::new(format!("Bearer {}", tok.expose_secret())),
        );
    }

    let resp = transport
        .get_single_hop_bounded(
            &resolve_url,
            headers,
            proxy,
            allow_private_network,
            MAX_HF_META_BYTES,
            cancel,
        )
        .await
        .map_err(|e| match e {
            NetError::SsrfBlocked(msg) => CloudError::SsrfBlocked(msg),
            NetError::Cancelled => CloudError::Cancelled,
            other => CloudError::Network(other.to_string()),
        })?;

    let expected_sha256 = resp
        .headers
        .get("x-linked-etag")
        .or_else(|| resp.headers.get("etag"))
        .and_then(|v| normalize_sha256_hex(v));
    let xet_hash = resp
        .headers
        .get("x-xet-hash")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let expected_size = resp
        .headers
        .get("x-linked-size")
        .or_else(|| resp.headers.get("content-length"))
        .and_then(|v| v.trim().parse::<u64>().ok());

    if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
        let loc = resp
            .headers
            .get("location")
            .ok_or_else(|| CloudError::MissingMetadata("Location header on HF 302".to_owned()))?;
        let resolved_loc = base_url
            .join(loc.trim())
            .map_err(|e| CloudError::InvalidUri(format!("invalid redirect Location: {e}")))?;
        let cdn_url = validate_request_url(resolved_loc.as_str(), allow_private_network).map_err(
            |e| match e {
                NetError::SsrfBlocked(msg) => CloudError::SsrfBlocked(msg),
                other => CloudError::InvalidUri(other.to_string()),
            },
        )?;
        // CRITICAL (T27): NEVER forward hf_token to redirected CDN hosts!
        return Ok(ResolvedCloudTarget {
            download_url: cdn_url.as_str().to_owned(),
            headers: BTreeMap::new(),
            expected_sha256,
            xet_hash,
            expected_size,
            filename_hint: Some(parsed.filename),
        });
    }

    if (200..300).contains(&resp.status) {
        // Direct same-origin 200 OK (e.g. small non-LFS file in private repo):
        // safe to retain Bearer token because `dm-net` strips Authorization on any cross-origin redirect.
        let mut direct_headers = BTreeMap::new();
        if let Some(tok) = hf_token {
            direct_headers.insert(
                "Authorization".to_owned(),
                Redacted::new(format!("Bearer {}", tok.expose_secret())),
            );
        }
        return Ok(ResolvedCloudTarget {
            download_url: resolve_url,
            headers: direct_headers,
            expected_sha256,
            xet_hash,
            expected_size,
            filename_hint: Some(parsed.filename),
        });
    }

    Err(CloudError::ApiError {
        status: resp.status,
        detail: String::from_utf8_lossy(&resp.body).into_owned(),
    })
}
