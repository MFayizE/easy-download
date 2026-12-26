//! Signed-manifest desktop updater (ADR-005 addendum, zero `tauri-plugin-updater`, zero `reqwest`,
//! zero `ring`).
//!
//! Security invariants enforced strictly in Rust (structurally preventing `CVE-2026-95624`/`95625`):
//! 1. Detached Ed25519 minisign signature (`minisign-verify 0.3.2`) is verified over the exact raw
//!    manifest bytes **before** JSON parsing.
//! 2. Strict semver ordering (`manifest.version > env!("CARGO_PKG_VERSION")`); no downgrade or
//!    override flag exists on the IPC surface.
//! 3. Artifact URLs must be `https://`, `<= 8 KiB`, free of userinfo/control chars, and match the
//!    pinned release URL prefix.
//! 4. Each platform artifact MUST carry a 64-character hexadecimal `sha256` digest that is passed
//!    to `downdeck-daemon` enqueue + verified before user-confirmed `open_path`.
//! 5. This manifest is fetched only when explicitly clicked. The daily note about a new version reads
//!    the list of releases on GitHub, through the daemon, and neither loads nor installs anything.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::validate::validate_url;

/// Raw compile-time Ed25519 minisign public key injected via `DOWNDECK_MINISIGN_PUBKEY`.
/// Callers MUST use [`release_minisign_pubkey`] so unset, empty, or whitespace-only values
/// consistently fail closed as `None`.
pub const RELEASE_MINISIGN_PUBKEY: Option<&str> = option_env!("DOWNDECK_MINISIGN_PUBKEY");

/// Normalizes an optional compile-time minisign public key, returning `None` when unset, empty,
/// or whitespace-only so the updater fails closed safely.
#[must_use]
pub fn parse_configured_pubkey(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

/// Returns the trimmed production Ed25519 minisign public key when configured at build time,
/// or `None` to fail closed with zero network requests and refuse downloads/launches.
#[must_use]
pub fn release_minisign_pubkey() -> Option<&'static str> {
    parse_configured_pubkey(RELEASE_MINISIGN_PUBKEY)
}

/// Pinned HTTPS release URL prefix required for all update manifests and installers.
pub const PINNED_RELEASE_PREFIX: &str = "https://github.com/MFayizE/downdeck/releases/";

/// Default signed manifest endpoints (fetched strictly through `downdeck-daemon`, never WebView).
pub const LATEST_MANIFEST_URL: &str =
    "https://github.com/MFayizE/downdeck/releases/latest/download/latest.json";
pub const LATEST_SIG_URL: &str =
    "https://github.com/MFayizE/downdeck/releases/latest/download/latest.json.minisig";

/// Per-platform installer descriptor inside `latest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateArtifact {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: Option<u64>,
}

/// Signed release manifest schema (`latest.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateManifest {
    pub version: String,
    pub released_at: String,
    #[serde(default)]
    pub notes: String,
    pub platforms: BTreeMap<String, UpdateArtifact>,
}

/// Result returned to the WebView when checking for updates (never leaks raw keys or paths).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckView {
    pub current_version: String,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub released_at: Option<String>,
    pub notes: Option<String>,
    pub sha256: Option<String>,
    pub size_bytes: Option<u64>,
    pub key_status: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdaterError {
    BadSignature(String),
    InvalidManifest(String),
    InvalidVersion(String),
    DowngradeOrEqual { current: String, offered: String },
    UntrustedUrl(String),
    InvalidSha256,
    MissingPlatform(String),
}

impl std::fmt::Display for UpdaterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadSignature(msg) => write!(f, "manifest signature rejected: {msg}"),
            Self::InvalidManifest(msg) => write!(f, "invalid update manifest: {msg}"),
            Self::InvalidVersion(v) => write!(f, "invalid semver version: {v}"),
            Self::DowngradeOrEqual { current, offered } => {
                write!(f, "refusing non-newer update {offered} (current {current})")
            }
            Self::UntrustedUrl(msg) => write!(f, "untrusted artifact URL: {msg}"),
            Self::InvalidSha256 => f.write_str("artifact sha256 must be 64 hexadecimal characters"),
            Self::MissingPlatform(p) => write!(f, "no update artifact published for {p}"),
        }
    }
}

impl std::error::Error for UpdaterError {}

/// Current target platform key used to index `UpdateManifest::platforms`.
#[must_use]
pub fn current_platform_key() -> &'static str {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-x86_64"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "windows-aarch64"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "macos-aarch64"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "macos-x86_64"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-aarch64"
    } else {
        "linux-x86_64"
    }
}

/// Simple, strict SemVer tuple (`major.minor.patch`, optional `-prerelease`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Option<String>,
}

fn parse_semver(raw: &str) -> Result<SemVer, UpdaterError> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    // SemVer 2.0.0 §10: strip optional `+build` metadata (ignored for precedence; must be non-empty).
    let without_build = match trimmed.split_once('+') {
        Some((rest, build)) => {
            if build.is_empty() {
                return Err(UpdaterError::InvalidVersion(raw.to_owned()));
            }
            rest
        }
        None => trimmed,
    };
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => {
            if p.is_empty() {
                return Err(UpdaterError::InvalidVersion(raw.to_owned()));
            }
            (c, Some(p.to_owned()))
        }
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| UpdaterError::InvalidVersion(raw.to_owned()))?;
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| UpdaterError::InvalidVersion(raw.to_owned()))?;
    let patch = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| UpdaterError::InvalidVersion(raw.to_owned()))?;
    if parts.next().is_some() {
        return Err(UpdaterError::InvalidVersion(raw.to_owned()));
    }
    Ok(SemVer {
        major,
        minor,
        patch,
        prerelease: pre,
    })
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            // Shorter prefix has lower precedence per SemVer 2.0.0 §11.4.4.
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(pa), Some(pb)) => {
                if pa == pb {
                    continue;
                }
                let na = pa.parse::<u128>().ok();
                let nb = pb.parse::<u128>().ok();
                let ord = match (na, nb) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    // Numeric identifiers always have lower precedence than alphanumeric.
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => pa.cmp(pb),
                };
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

pub(crate) fn is_strictly_newer(current: &str, offered: &str) -> Result<bool, UpdaterError> {
    let cur = parse_semver(current)?;
    let off = parse_semver(offered)?;
    match (off.major, off.minor, off.patch).cmp(&(cur.major, cur.minor, cur.patch)) {
        std::cmp::Ordering::Greater => Ok(true),
        std::cmp::Ordering::Less => Ok(false),
        std::cmp::Ordering::Equal => match (&cur.prerelease, &off.prerelease) {
            // Release > pre-release for the same core version.
            (Some(_), None) => Ok(true),
            (None, Some(_) | None) => Ok(false),
            (Some(a), Some(b)) => Ok(compare_prerelease(b, a) == std::cmp::Ordering::Greater),
        },
    }
}

fn validate_sha256_hex(raw: &str) -> Result<String, UpdaterError> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(trimmed.to_ascii_lowercase())
    } else {
        Err(UpdaterError::InvalidSha256)
    }
}

/// Validates that an artifact URL is HTTPS, credential-free, `<= 8 KiB`, and pinned to `prefix`.
pub fn validate_artifact_url(raw: &str, pinned_prefix: &str) -> Result<String, UpdaterError> {
    let normalized = validate_url(raw).map_err(|e| UpdaterError::UntrustedUrl(e.to_string()))?;
    let parsed =
        url::Url::parse(&normalized).map_err(|e| UpdaterError::UntrustedUrl(e.to_string()))?;
    if parsed.scheme() != "https" {
        return Err(UpdaterError::UntrustedUrl(
            "only https:// URLs allowed".to_owned(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(UpdaterError::UntrustedUrl(
            "credentials in URL forbidden".to_owned(),
        ));
    }
    if !normalized.starts_with(pinned_prefix) {
        return Err(UpdaterError::UntrustedUrl(format!(
            "URL must start with {pinned_prefix}"
        )));
    }
    Ok(normalized)
}

/// Verifies detached Ed25519 minisign signature over raw manifest bytes **first**, then parses JSON,
/// enforces strict `offered > current` SemVer, validates the platform artifact URL prefix, and
/// validates the required 64-hex `sha256` digest.
pub fn verify_manifest_and_extract_artifact(
    raw_manifest_bytes: &[u8],
    signature_text: &str,
    pubkey_b64: &str,
    current_version: &str,
    platform_key: &str,
    pinned_prefix: &str,
) -> Result<(UpdateManifest, UpdateArtifact), UpdaterError> {
    // 1. Verify signature over exact raw bytes BEFORE parsing untrusted JSON.
    crate::verify_detached(pubkey_b64, signature_text, raw_manifest_bytes)
        .map_err(UpdaterError::BadSignature)?;

    // 2. Strict JSON parse (`deny_unknown_fields`).
    let manifest: UpdateManifest = serde_json::from_slice(raw_manifest_bytes)
        .map_err(|e| UpdaterError::InvalidManifest(e.to_string()))?;

    // 3. Strict non-downgrade check.
    if !is_strictly_newer(current_version, &manifest.version)? {
        return Err(UpdaterError::DowngradeOrEqual {
            current: current_version.to_owned(),
            offered: manifest.version,
        });
    }

    // 4. Platform entry, pinned HTTPS URL, and mandatory SHA-256 hex digest.
    let raw_artifact = manifest
        .platforms
        .get(platform_key)
        .ok_or_else(|| UpdaterError::MissingPlatform(platform_key.to_owned()))?;
    let url = validate_artifact_url(&raw_artifact.url, pinned_prefix)?;
    let sha256 = validate_sha256_hex(&raw_artifact.sha256)?;
    let size_bytes = raw_artifact.size_bytes;

    Ok((
        manifest,
        UpdateArtifact {
            url,
            sha256,
            size_bytes,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Matching public test vector from `minisign-verify` crate documentation (message: "test").
    const VECTOR_PUBKEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const VECTOR_SIG: &str = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1633700835\tfile:test\tprehashed\nwLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==";

    #[test]
    fn rejects_tampered_or_missing_signature_before_json_parse() {
        let manifest = br#"{"version":"9.9.9","released_at":"2026-12-20","platforms":{}}"#;
        assert!(matches!(
            verify_manifest_and_extract_artifact(
                manifest,
                VECTOR_SIG,
                VECTOR_PUBKEY,
                "0.1.0",
                "windows-x86_64",
                PINNED_RELEASE_PREFIX,
            ),
            Err(UpdaterError::BadSignature(_))
        ));
        assert!(matches!(
            verify_manifest_and_extract_artifact(
                b"test",
                "",
                VECTOR_PUBKEY,
                "0.1.0",
                "windows-x86_64",
                PINNED_RELEASE_PREFIX,
            ),
            Err(UpdaterError::BadSignature(_))
        ));
    }

    #[test]
    fn enforces_strict_semver_no_downgrade_or_equal() {
        assert!(!is_strictly_newer("0.1.0", "0.0.9").expect("semver"));
        assert!(!is_strictly_newer("0.1.0", "0.1.0").expect("semver"));
        assert!(is_strictly_newer("0.1.0", "0.1.1").expect("semver"));
        assert!(is_strictly_newer("0.2.0-beta.1", "0.2.0").expect("semver"));
        assert!(!is_strictly_newer("0.2.0", "0.2.0-beta.2").expect("semver"));
        assert!(is_strictly_newer("0.2.0-alpha.1", "0.2.0-beta.1").expect("semver"));
        // SemVer 2.0.0 §11 numeric, alphanumeric, and prefix precedence rules.
        assert!(!is_strictly_newer("0.2.0-beta.10", "0.2.0-beta.9").expect("semver"));
        assert!(is_strictly_newer("0.2.0-beta.9", "0.2.0-beta.10").expect("semver"));
        assert!(is_strictly_newer("0.2.0-1", "0.2.0-alpha").expect("semver"));
        assert!(!is_strictly_newer("0.2.0-alpha", "0.2.0-1").expect("semver"));
        assert!(is_strictly_newer("0.2.0-alpha", "0.2.0-alpha.1").expect("semver"));
        assert!(!is_strictly_newer("0.2.0-alpha.1", "0.2.0-alpha").expect("semver"));
        // SemVer 2.0.0 §10 `+build` metadata ignored for precedence; empty `+` rejected.
        assert!(!is_strictly_newer("0.2.0+build1", "0.2.0+build2").expect("semver"));
        assert!(is_strictly_newer("0.2.0-beta.1+a", "0.2.0-beta.2+b").expect("semver"));
        assert!(parse_semver("0.2.0+").is_err());
        assert!(parse_semver("not-a-version").is_err());
    }

    #[test]
    fn rejects_non_https_untrusted_host_and_credentials_in_artifact_url() {
        for bad in [
            "http://github.com/MFayizE/downdeck/releases/download/v0.2.0/app.exe",
            "https://evil.example/MFayizE/downdeck/releases/download/v0.2.0/app.exe",
            "https://user:pass@github.com/MFayizE/downdeck/releases/download/v0.2.0/app.exe",
            "file:///tmp/app.exe",
        ] {
            assert!(
                validate_artifact_url(bad, PINNED_RELEASE_PREFIX).is_err(),
                "{bad} must be rejected"
            );
        }
        assert!(
            validate_artifact_url(
                "https://github.com/MFayizE/downdeck/releases/download/v0.2.0/app.exe",
                PINNED_RELEASE_PREFIX
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_missing_or_malformed_sha256() {
        assert!(validate_sha256_hex("").is_err());
        assert!(validate_sha256_hex("deadbeef").is_err());
        assert!(validate_sha256_hex(&"z".repeat(64)).is_err());
        assert_eq!(
            validate_sha256_hex(&"AB".repeat(32)).expect("valid sha256"),
            "ab".repeat(32)
        );
    }

    #[test]
    fn parse_configured_pubkey_treats_unset_empty_and_whitespace_as_none() {
        assert_eq!(parse_configured_pubkey(None), None);
        assert_eq!(parse_configured_pubkey(Some("")), None);
        assert_eq!(parse_configured_pubkey(Some("   \n\t ")), None);
        assert_eq!(
            parse_configured_pubkey(Some("  RWQtestkey  \n")),
            Some("RWQtestkey")
        );
    }
}
