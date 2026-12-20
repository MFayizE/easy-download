//! Zero-SDK GitHub Releases (`gh://owner/repo[@tag]/asset`, extracting immutable
//! `digest: "sha256:..."`) and Git LFS Batch API resolver over `dm-net` (`ADR-025`, `T27`).

use std::collections::BTreeMap;

use dm_core::error::NetError;
use dm_net::redirect::validate_request_url;
use dm_net::{JsonPostRequest, SecureHttpTransport};
use dm_protocol::Redacted;
use dm_protocol::v1::ProxySpec;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::cloud::{CloudError, ResolvedCloudTarget, normalize_sha256_hex};

/// Default GitHub REST API base URL.
pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";
const MAX_API_JSON_BYTES: usize = 1024 * 1024;

/// Parsed `gh://owner/repo[@tag]/asset` URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedGhUri {
    pub owner: String,
    pub repo: String,
    /// `None` means `releases/latest`.
    pub tag: Option<String>,
    pub asset_name: String,
}

/// Parses `gh://owner/repo[@tag]/asset`.
pub fn parse_gh_uri(raw: &str) -> Result<ParsedGhUri, CloudError> {
    let trimmed = raw.trim();
    if trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(CloudError::InvalidUri(
            "control character in gh:// URI".to_owned(),
        ));
    }
    let rest = trimmed
        .strip_prefix("gh://")
        .ok_or_else(|| CloudError::InvalidUri("expected gh:// scheme".to_owned()))?;
    let mut parts = rest.splitn(3, '/');
    let owner = parts
        .next()
        .filter(|s| !s.is_empty() && *s != ".." && *s != ".")
        .ok_or_else(|| CloudError::InvalidUri("missing GitHub owner".to_owned()))?;
    let repo_and_tag = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CloudError::InvalidUri("missing GitHub repo".to_owned()))?;
    let asset_name = parts
        .next()
        .filter(|s| !s.is_empty() && !s.contains('/'))
        .ok_or_else(|| CloudError::InvalidUri("missing GitHub asset name".to_owned()))?;

    let (repo, tag) = match repo_and_tag.split_once('@') {
        Some((r, t)) if !r.is_empty() && !t.is_empty() => (r, Some(t.to_owned())),
        Some(_) => {
            return Err(CloudError::InvalidUri(
                "invalid repo@tag in gh:// URI".to_owned(),
            ));
        }
        None => (repo_and_tag, None),
    };
    let safe_asset = crate::metalink::validate_metalink_filename(asset_name)
        .map_err(|e| CloudError::InvalidUri(format!("unsafe asset name: {e}")))?;

    Ok(ParsedGhUri {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        tag,
        asset_name: safe_asset,
    })
}

#[derive(Debug, Deserialize)]
struct ReleasePayload {
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct ReleaseAsset {
    name: String,
    size: Option<u64>,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

/// Resolves `gh://owner/repo[@tag]/asset` via GitHub Releases API, capturing
/// the immutable `digest: "sha256:..."` field automatically.
/// `github_token` is sent strictly to the API host and never attached to the asset URL.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_github_release_asset(
    transport: &SecureHttpTransport,
    gh_uri: &str,
    api_base_url: Option<&str>,
    github_token: Option<&Redacted<String>>,
    allow_private_network: bool,
    proxy: Option<&ProxySpec>,
    cancel: CancellationToken,
) -> Result<ResolvedCloudTarget, CloudError> {
    let parsed = parse_gh_uri(gh_uri)?;
    let api_base = api_base_url
        .unwrap_or(DEFAULT_GITHUB_API_BASE)
        .trim_end_matches('/');
    let api_url = match parsed.tag {
        Some(ref tag) => format!(
            "{api_base}/repos/{}/{}/releases/tags/{tag}",
            parsed.owner, parsed.repo
        ),
        None => format!(
            "{api_base}/repos/{}/{}/releases/latest",
            parsed.owner, parsed.repo
        ),
    };

    let mut headers = BTreeMap::new();
    headers.insert(
        "Accept".to_owned(),
        Redacted::new("application/vnd.github+json".to_owned()),
    );
    if let Some(tok) = github_token {
        headers.insert(
            "Authorization".to_owned(),
            Redacted::new(format!("Bearer {}", tok.expose_secret())),
        );
    }

    let resp = transport
        .get_single_hop_bounded(
            &api_url,
            headers,
            proxy,
            allow_private_network,
            MAX_API_JSON_BYTES,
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

    let release: ReleasePayload = serde_json::from_slice(&resp.body)
        .map_err(|e| CloudError::MissingMetadata(format!("invalid release JSON: {e}")))?;
    let asset = release
        .assets
        .into_iter()
        .find(|a| a.name == parsed.asset_name)
        .ok_or_else(|| {
            CloudError::MissingMetadata(format!(
                "asset `{}` not found in release",
                parsed.asset_name
            ))
        })?;
    let dl_url =
        validate_request_url(&asset.browser_download_url, allow_private_network).map_err(|e| {
            match e {
                NetError::SsrfBlocked(msg) => CloudError::SsrfBlocked(msg),
                other => CloudError::InvalidUri(other.to_string()),
            }
        })?;
    let expected_sha256 = asset.digest.as_deref().and_then(normalize_sha256_hex);

    Ok(ResolvedCloudTarget {
        download_url: dl_url.as_str().to_owned(),
        headers: BTreeMap::new(),
        expected_sha256,
        xet_hash: None,
        expected_size: asset.size,
        filename_hint: Some(parsed.asset_name),
    })
}

#[derive(Debug, Serialize)]
struct LfsBatchRequest<'a> {
    operation: &'a str,
    transfers: [&'a str; 1],
    objects: [LfsObjectRef<'a>; 1],
}

#[derive(Debug, Serialize)]
struct LfsObjectRef<'a> {
    oid: &'a str,
    size: u64,
}

#[derive(Debug, Deserialize)]
struct LfsBatchResponse {
    objects: Vec<LfsBatchObject>,
}

#[derive(Debug, Deserialize)]
struct LfsBatchObject {
    oid: String,
    size: u64,
    actions: Option<LfsActions>,
    error: Option<LfsObjectError>,
}

#[derive(Debug, Deserialize)]
struct LfsActions {
    download: Option<LfsDownloadAction>,
}

#[derive(Debug, Deserialize)]
struct LfsDownloadAction {
    href: String,
    #[serde(default)]
    header: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct LfsObjectError {
    code: u16,
    message: String,
}

/// Resolves a Git LFS object via the Batch API (`POST {repo}.git/info/lfs/objects/batch`),
/// returning the signed `href`, scoped headers, and verified SHA-256 `oid`.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_git_lfs_object(
    transport: &SecureHttpTransport,
    repo_base_url: &str,
    oid_sha256: &str,
    size: u64,
    token: Option<&Redacted<String>>,
    allow_private_network: bool,
    proxy: Option<ProxySpec>,
    cancel: CancellationToken,
) -> Result<ResolvedCloudTarget, CloudError> {
    let clean_oid = normalize_sha256_hex(oid_sha256)
        .ok_or_else(|| CloudError::InvalidUri("Git LFS oid must be 64 hex chars".to_owned()))?;
    let trimmed = repo_base_url.trim().trim_end_matches('/');
    let batch_url = if std::path::Path::new(trimmed)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("git"))
    {
        format!("{trimmed}/info/lfs/objects/batch")
    } else {
        format!("{trimmed}.git/info/lfs/objects/batch")
    };
    let _ = validate_request_url(&batch_url, allow_private_network).map_err(|e| match e {
        NetError::SsrfBlocked(msg) => CloudError::SsrfBlocked(msg),
        other => CloudError::InvalidUri(other.to_string()),
    })?;

    let body_json = serde_json::to_string(&LfsBatchRequest {
        operation: "download",
        transfers: ["basic"],
        objects: [LfsObjectRef {
            oid: &clean_oid,
            size,
        }],
    })
    .map_err(|e| CloudError::MissingMetadata(e.to_string()))?;

    let mut headers = BTreeMap::new();
    headers.insert(
        "Accept".to_owned(),
        Redacted::new("application/vnd.git-lfs+json".to_owned()),
    );
    if let Some(tok) = token {
        headers.insert(
            "Authorization".to_owned(),
            Redacted::new(format!("Bearer {}", tok.expose_secret())),
        );
    }

    let resp = transport
        .post_json(
            JsonPostRequest {
                url: batch_url,
                body_json,
                headers,
                proxy,
                allow_private_network,
                max_response_bytes: MAX_API_JSON_BYTES,
            },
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

    let parsed: LfsBatchResponse = serde_json::from_slice(&resp.body)
        .map_err(|e| CloudError::MissingMetadata(format!("invalid LFS batch JSON: {e}")))?;
    let obj = parsed
        .objects
        .into_iter()
        .find(|o| o.oid.eq_ignore_ascii_case(&clean_oid))
        .ok_or_else(|| {
            CloudError::MissingMetadata("LFS response omitted requested oid".to_owned())
        })?;
    if let Some(err) = obj.error {
        return Err(CloudError::ApiError {
            status: err.code,
            detail: err.message,
        });
    }
    let dl = obj.actions.and_then(|a| a.download).ok_or_else(|| {
        CloudError::MissingMetadata("LFS response missing download action".to_owned())
    })?;
    let href = validate_request_url(&dl.href, allow_private_network).map_err(|e| match e {
        NetError::SsrfBlocked(msg) => CloudError::SsrfBlocked(msg),
        other => CloudError::InvalidUri(other.to_string()),
    })?;
    let scoped_headers = dl
        .header
        .into_iter()
        .map(|(k, v)| (k, Redacted::new(v)))
        .collect();

    Ok(ResolvedCloudTarget {
        download_url: href.as_str().to_owned(),
        headers: scoped_headers,
        expected_sha256: Some(clean_oid),
        xet_hash: None,
        expected_size: Some(obj.size),
        filename_hint: None,
    })
}
