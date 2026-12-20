//! Hash-only VirusTotal v3 lookup (`ADR-021`, `T21`, Non-Goal #4).
//!
//! Security & privacy guarantees:
//! - Default strictly **OFF**.
//! - Accepts **ONLY** a validated 64-character lowercase/uppercase SHA-256 hex digest.
//! - Issues strictly `GET https://www.virustotal.com/api/v3/files/{sha256}` with
//!   **ZERO** file reads, **ZERO** `POST`/multipart uploads, and **ZERO** filename transmission.
//! - Pulls `x-apikey` strictly as `Redacted<String>` from [`SecretVault`].
//! - Enforces a `4 req/min` token bucket and honors `429 Retry-After`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use dm_net::SecureHttpTransport;
use dm_protocol::Redacted;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::vault::{SecretKind, SecretVault};

/// Official VirusTotal v3 API base URL.
pub const VT_API_BASE_URL: &str = "https://www.virustotal.com/api/v3";
/// Hard cap on VirusTotal response body (`64 KiB`).
pub const MAX_VT_RESPONSE_BYTES: usize = 64 * 1024;
/// Free-tier safe rate limit (`4` requests per `60 s`).
pub const VT_RATE_LIMIT_MAX_REQS: usize = 4;
pub const VT_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);

/// Summary counts parsed from `data.attributes.last_analysis_stats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VtSummary {
    pub malicious: u32,
    pub suspicious: u32,
    pub undetected: u32,
    pub harmless: u32,
}

/// Outcome of a hash-only VirusTotal v3 lookup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum VtLookupResult {
    Found { sha256: String, summary: VtSummary },
    NotFound { sha256: String },
    RateLimited { retry_after_secs: u64 },
    MissingApiKey,
    Error { detail: String },
}

/// Sliding-window `4 req/min` rate limiter shared across VT lookups.
#[derive(Debug, Default)]
pub struct VtRateLimiter {
    timestamps: Mutex<VecDeque<Instant>>,
}

impl VtRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `Ok(())` and consumes a slot if below `4 req/min`, otherwise returns
    /// `Err(retry_after_secs)` rounded up to at least `1 s`.
    pub fn try_acquire(&self) -> Result<(), u64> {
        let now = Instant::now();
        let mut guard = self
            .timestamps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while let Some(&front) = guard.front() {
            if now.duration_since(front) >= VT_RATE_LIMIT_WINDOW {
                guard.pop_front();
            } else {
                break;
            }
        }
        if guard.len() >= VT_RATE_LIMIT_MAX_REQS {
            let oldest = guard.front().copied().unwrap_or(now);
            let elapsed = now.duration_since(oldest);
            let wait = VT_RATE_LIMIT_WINDOW.saturating_sub(elapsed);
            return Err(wait.as_secs().max(1));
        }
        guard.push_back(now);
        Ok(())
    }
}

/// Validates that `sha256_hex` is strictly 64 ASCII hexadecimal characters.
pub fn validate_sha256_hex(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(
            "VirusTotal lookup requires a valid 64-character SHA-256 hex digest".to_owned(),
        );
    }
    Ok(trimmed.to_ascii_lowercase())
}

#[derive(Deserialize)]
struct VtEnvelope {
    data: Option<VtData>,
}
#[derive(Deserialize)]
struct VtData {
    attributes: Option<VtAttributes>,
}
#[derive(Deserialize)]
struct VtAttributes {
    last_analysis_stats: Option<VtRawStats>,
}
#[derive(Deserialize)]
struct VtRawStats {
    #[serde(default)]
    malicious: u32,
    #[serde(default)]
    suspicious: u32,
    #[serde(default)]
    undetected: u32,
    #[serde(default)]
    harmless: u32,
}

/// Performs a strictly **hash-only** VirusTotal v3 `GET /files/{sha256}` lookup.
/// Never accepts a file path and never transmits file bytes or filenames.
pub async fn lookup_sha256(
    transport: &SecureHttpTransport,
    vault: &dyn SecretVault,
    limiter: &VtRateLimiter,
    sha256_hex: &str,
    base_url_override_for_test: Option<&str>,
    cancel: CancellationToken,
) -> VtLookupResult {
    let sha256 = match validate_sha256_hex(sha256_hex) {
        Ok(s) => s,
        Err(detail) => return VtLookupResult::Error { detail },
    };

    let api_key: Redacted<String> = match vault.get(&SecretKind::VirusTotalApiKey) {
        Ok(Some(k)) if !k.expose_secret().trim().is_empty() => k,
        Ok(_) => return VtLookupResult::MissingApiKey,
        Err(e) => {
            return VtLookupResult::Error {
                detail: format!("vault error: {e}"),
            };
        }
    };

    if let Err(retry_after_secs) = limiter.try_acquire() {
        return VtLookupResult::RateLimited { retry_after_secs };
    }

    let allow_private = base_url_override_for_test.is_some();
    let base = base_url_override_for_test
        .unwrap_or(VT_API_BASE_URL)
        .trim_end_matches('/');
    let url = format!("{base}/files/{sha256}");

    let mut headers = BTreeMap::new();
    headers.insert("x-apikey".to_owned(), api_key);
    headers.insert(
        "accept".to_owned(),
        Redacted::new("application/json".to_owned()),
    );

    let resp = match transport
        .get_bounded(
            &url,
            headers,
            None,
            None,
            allow_private,
            Some(base), // Never follow cross-origin redirects with `x-apikey`!
            MAX_VT_RESPONSE_BYTES,
            cancel,
        )
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return VtLookupResult::Error {
                detail: e.to_string(),
            };
        }
    };

    match resp.status {
        200 => match serde_json::from_slice::<VtEnvelope>(&resp.body) {
            Ok(env) => {
                if let Some(stats) = env
                    .data
                    .and_then(|d| d.attributes)
                    .and_then(|a| a.last_analysis_stats)
                {
                    VtLookupResult::Found {
                        sha256,
                        summary: VtSummary {
                            malicious: stats.malicious,
                            suspicious: stats.suspicious,
                            undetected: stats.undetected,
                            harmless: stats.harmless,
                        },
                    }
                } else {
                    VtLookupResult::Error {
                        detail: "VirusTotal response missing last_analysis_stats".to_owned(),
                    }
                }
            }
            Err(e) => VtLookupResult::Error {
                detail: format!("invalid VirusTotal JSON: {e}"),
            },
        },
        404 => VtLookupResult::NotFound { sha256 },
        429 => VtLookupResult::RateLimited {
            retry_after_secs: resp.retry_after_secs.unwrap_or(60),
        },
        status => VtLookupResult::Error {
            detail: format!("VirusTotal returned HTTP {status}"),
        },
    }
}
