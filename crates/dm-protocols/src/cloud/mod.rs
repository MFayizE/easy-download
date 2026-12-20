//! Zero-SDK Cloud & AI resolvers over `dm-net` (`ADR-025`, `OD-5.3`, `T27`):
//! - AWS Signature Version 4 (`s3://`, R2, GCS S3-interop, custom endpoints)
//! - Hugging Face Hub (`hf://org/repo/path[@rev]`, LFS 302 CDN route)
//! - GitHub Releases (`gh://owner/repo[@tag]/asset`, `digest: "sha256:..."`) + Git LFS Batch API

pub mod github;
pub mod hf;
pub mod s3;

use std::collections::BTreeMap;

use dm_protocol::Redacted;

/// Validated, redirect-safe target handed to `dm-net` for segmented downloading.
#[derive(Debug, Clone)]
pub struct ResolvedCloudTarget {
    pub download_url: String,
    /// Headers scoped strictly to `download_url`'s origin (empty for unauthenticated CDN 302 targets).
    pub headers: BTreeMap<String, Redacted<String>>,
    pub expected_sha256: Option<String>,
    pub xet_hash: Option<String>,
    pub expected_size: Option<u64>,
    pub filename_hint: Option<String>,
}

/// Errors produced by zero-SDK cloud and AI URI resolvers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CloudError {
    #[error("invalid cloud URI: {0}")]
    InvalidUri(String),
    #[error("cloud endpoint blocked by SSRF policy: {0}")]
    SsrfBlocked(String),
    #[error("cloud API error (HTTP {status}): {detail}")]
    ApiError { status: u16, detail: String },
    #[error("missing expected metadata header or field: {0}")]
    MissingMetadata(String),
    #[error("SHA-256 verification failed (expected {expected}, computed {computed})")]
    HashMismatch { expected: String, computed: String },
    #[error("network error: {0}")]
    Network(String),
    #[error("cancelled")]
    Cancelled,
}

/// Validates a 64-character SHA-256 hex digest (stripping optional quotes or `sha256:` prefix).
pub fn normalize_sha256_hex(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    let stripped = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    if stripped.len() == 64 && stripped.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(stripped.to_ascii_lowercase())
    } else {
        None
    }
}
