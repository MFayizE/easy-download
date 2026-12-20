//! Managed external sidecar registry with SHA-256 pinning and anti-`PATH`-hijack
//! enforcement (`ADR-006`, `ADR-019`, `OD-4.4`, `T18`, `T19`).
//!
//! Invariants:
//! - Managed sidecars reside strictly under `<app_data>/sidecars/` (Standard) or
//!   `<portable_root>/data/sidecars/` (Portable), never bundled in core installers.
//! - Every execution calls [`SidecarManager::verify_before_exec`], validating:
//!   non-symlink regular file, Unix owner == `current_euid()` & non-group/world-writable,
//!   and exact `SHA-256 == pinned sha256_hex` inside `sidecars.json`.
//! - System `PATH` detection is **suggestion-only** (never auto-executes, skips `.`,
//!   download dirs, and temp dirs) until explicitly approved by canonical path.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use dm_core::traits::RangeRequest;
use dm_net::SecureHttpTransport;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

/// Supported external sidecar tools (strictly outside core `MIT OR Apache-2.0` installers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidecarKind {
    YtDlp,
    Ffmpeg,
    SevenZip,
    Unrar,
}

impl SidecarKind {
    pub const ALL: [Self; 4] = [Self::YtDlp, Self::Ffmpeg, Self::SevenZip, Self::Unrar];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "ffmpeg",
            Self::SevenZip => "7z",
            Self::Unrar => "unrar",
        }
    }

    pub const fn candidate_exe_names(self) -> &'static [&'static str] {
        #[cfg(windows)]
        {
            match self {
                Self::YtDlp => &["yt-dlp.exe"],
                Self::Ffmpeg => &["ffmpeg.exe"],
                Self::SevenZip => &["7z.exe", "7za.exe"],
                Self::Unrar => &["UnRAR.exe", "unrar.exe"],
            }
        }
        #[cfg(not(windows))]
        {
            match self {
                Self::YtDlp => &["yt-dlp"],
                Self::Ffmpeg => &["ffmpeg"],
                Self::SevenZip => &["7z", "7zz", "7za"],
                Self::Unrar => &["unrar"],
            }
        }
    }
}

/// License variant tracked for managed sidecars (`OD-4.4`: LGPL default for FFmpeg).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidecarVariant {
    Lgpl,
    Gpl,
    Upstream,
}

impl SidecarVariant {
    /// Human-readable license disclosure shown before explicit user consent.
    pub const fn license_disclosure(kind: SidecarKind, variant: Self) -> &'static str {
        match (kind, variant) {
            (SidecarKind::Ffmpeg, Self::Lgpl | Self::Upstream) => {
                "FFmpeg LGPLv2.1+ optional external sidecar (lossless remux, faststart, subtitles, chapters, thumbnails)."
            }
            (SidecarKind::Ffmpeg, Self::Gpl) => {
                "FFmpeg GPLv3 optional external sidecar (includes libx264/libx265). Downloaded separately; never bundled in EASY DOWNLOAD."
            }
            (SidecarKind::YtDlp, _) => {
                "yt-dlp (Unlicense) optional external sidecar. Downloaded separately from official release checksums."
            }
            (SidecarKind::SevenZip, _) => {
                "7-Zip optional external sidecar (LGPL-2.1+ / BSD / unRAR restriction). Explicitly approved by user."
            }
            (SidecarKind::Unrar, _) => {
                "UnRAR optional external sidecar (non-free source-available). Never linked or bundled in EASY DOWNLOAD."
            }
        }
    }
}

/// How a sidecar entry became trusted in `sidecars.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidecarOrigin {
    Managed,
    UserApprovedPath,
}

/// Persisted pin entry inside `sidecars.json` (`schema = 1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarRecord {
    pub kind: SidecarKind,
    pub path: PathBuf,
    pub sha256_hex: String,
    pub variant: SidecarVariant,
    pub origin: SidecarOrigin,
    pub version: Option<String>,
    pub approved_at_ms: u64,
}

/// On-disk manifest schema for pinned sidecars (`sidecars.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarManifest {
    pub schema: u32,
    pub entries: BTreeMap<SidecarKind, SidecarRecord>,
}

impl Default for SidecarManifest {
    fn default() -> Self {
        Self {
            schema: 1,
            entries: BTreeMap::new(),
        }
    }
}

/// Proof token emitted ONLY by [`SidecarManager::verify_before_exec`] or
/// [`SidecarManager::approve_system_path`]. Cannot be forged from an arbitrary string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSidecar {
    pub kind: SidecarKind,
    pub exe_path: PathBuf,
    pub sha256_hex: String,
    pub variant: SidecarVariant,
    pub origin: SidecarOrigin,
}

/// Read-only suggestion returned by [`SidecarManager::detect_path_suggestions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathSuggestion {
    pub kind: SidecarKind,
    pub path: PathBuf,
}

/// Errors produced by sidecar discovery, installation, or integrity verification.
#[derive(Debug, thiserror::Error)]
pub enum SidecarError {
    #[error("explicit license disclosure acceptance is required before installing sidecar")]
    LicenseNotAccepted,
    #[error("sidecar `{0:?}` is not installed or approved")]
    NotInstalled(SidecarKind),
    #[error("refusing sidecar `{0:?}`: tampered binary or integrity failure ({1})")]
    TamperedBinary(SidecarKind, String),
    #[error("checksum verification failed: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("missing matching entry for `{0}` in official checksum manifest")]
    MissingChecksumEntry(String),
    #[error("network error downloading sidecar: {0}")]
    Network(String),
    #[error("invalid sidecar manifest: {0}")]
    Manifest(String),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// Manages optional external sidecars under a dedicated directory.
#[derive(Debug, Clone)]
pub struct SidecarManager {
    sidecars_dir: PathBuf,
    manifest_path: PathBuf,
}

impl SidecarManager {
    pub fn new(sidecars_dir: impl Into<PathBuf>) -> Self {
        let dir = sidecars_dir.into();
        let manifest_path = dir.join("sidecars.json");
        Self {
            sidecars_dir: dir,
            manifest_path,
        }
    }

    pub fn sidecars_dir(&self) -> &Path {
        &self.sidecars_dir
    }

    pub fn load_manifest(&self) -> Result<SidecarManifest, SidecarError> {
        if !self.manifest_path.exists() {
            return Ok(SidecarManifest::default());
        }
        let raw = fs::read(&self.manifest_path)?;
        let parsed: SidecarManifest =
            serde_json::from_slice(&raw).map_err(|e| SidecarError::Manifest(e.to_string()))?;
        if parsed.schema != 1 {
            return Err(SidecarError::Manifest(format!(
                "unsupported sidecars.json schema {}",
                parsed.schema
            )));
        }
        Ok(parsed)
    }

    fn save_manifest(&self, manifest: &SidecarManifest) -> Result<(), SidecarError> {
        ensure_private_dir(&self.sidecars_dir)?;
        let tmp = self.sidecars_dir.join("sidecars.json.tmp");
        let bytes = serde_json::to_vec_pretty(manifest)
            .map_err(|e| SidecarError::Manifest(e.to_string()))?;
        fs::write(&tmp, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&tmp, &self.manifest_path)?;
        Ok(())
    }

    /// Re-verifies a pinned sidecar immediately before execution:
    /// non-symlink regular file, safe Unix ownership/permissions, and exact SHA-256.
    pub fn verify_before_exec(&self, kind: SidecarKind) -> Result<VerifiedSidecar, SidecarError> {
        let manifest = self.load_manifest()?;
        let rec = manifest
            .entries
            .get(&kind)
            .ok_or(SidecarError::NotInstalled(kind))?;
        verify_binary_integrity(kind, &rec.path, &rec.sha256_hex, rec.origin)?;
        Ok(VerifiedSidecar {
            kind,
            exe_path: rec.path.clone(),
            sha256_hex: rec.sha256_hex.clone(),
            variant: rec.variant,
            origin: rec.origin,
        })
    }

    /// Scans system `PATH` strictly **read-only** for suggestion purposes only.
    /// Explicitly excludes `.`, empty entries, temp dirs, and any caller-supplied
    /// excluded directories (such as Downloads).
    pub fn detect_path_suggestions(&self, excluded_dirs: &[PathBuf]) -> Vec<PathSuggestion> {
        let Some(path_var) = std::env::var_os("PATH") else {
            return Vec::new();
        };
        let temp_dir = std::env::temp_dir().canonicalize().ok();
        let excluded: Vec<PathBuf> = excluded_dirs
            .iter()
            .filter_map(|p| p.canonicalize().ok())
            .collect();

        let mut suggestions = Vec::new();
        for dir in std::env::split_paths(&path_var) {
            if dir.as_os_str().is_empty() || dir == Path::new(".") {
                continue;
            }
            let Ok(canon_dir) = dir.canonicalize() else {
                continue;
            };
            if temp_dir.as_ref().is_some_and(|t| canon_dir.starts_with(t)) {
                continue;
            }
            if excluded.iter().any(|ex| canon_dir.starts_with(ex)) {
                continue;
            }
            for &kind in &SidecarKind::ALL {
                for &exe in kind.candidate_exe_names() {
                    let candidate = canon_dir.join(exe);
                    if let Ok(meta) = fs::symlink_metadata(&candidate)
                        && meta.file_type().is_file()
                    {
                        suggestions.push(PathSuggestion {
                            kind,
                            path: candidate,
                        });
                        break;
                    }
                }
            }
        }
        suggestions
    }

    /// Explicitly approves and SHA-256 pins a canonical absolute path chosen by the user.
    pub fn approve_system_path(
        &self,
        kind: SidecarKind,
        candidate_path: &Path,
        variant: SidecarVariant,
        version: Option<String>,
    ) -> Result<VerifiedSidecar, SidecarError> {
        let meta = fs::symlink_metadata(candidate_path)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(SidecarError::TamperedBinary(
                kind,
                "approved path must be a regular non-symlink file".to_owned(),
            ));
        }
        let canonical = candidate_path.canonicalize()?;
        let sha256_hex = compute_file_sha256(&canonical)?;
        verify_binary_integrity(
            kind,
            &canonical,
            &sha256_hex,
            SidecarOrigin::UserApprovedPath,
        )?;

        let mut manifest = self.load_manifest()?;
        manifest.entries.insert(
            kind,
            SidecarRecord {
                kind,
                path: canonical.clone(),
                sha256_hex: sha256_hex.clone(),
                variant,
                origin: SidecarOrigin::UserApprovedPath,
                version,
                approved_at_ms: now_ms(),
            },
        );
        self.save_manifest(&manifest)?;

        Ok(VerifiedSidecar {
            kind,
            exe_path: canonical,
            sha256_hex,
            variant,
            origin: SidecarOrigin::UserApprovedPath,
        })
    }

    /// Downloads a managed sidecar binary AND its official checksum manifest via
    /// `dm-net` [`SecureHttpTransport`], requires `license_accepted == true`,
    /// verifies exact SHA-256 before moving into `<sidecars_dir>`, and pins it in
    /// `sidecars.json`.
    #[allow(clippy::too_many_arguments)]
    pub async fn install_managed_sidecar(
        &self,
        transport: &SecureHttpTransport,
        kind: SidecarKind,
        variant: SidecarVariant,
        license_accepted: bool,
        binary_url: &str,
        checksums_url: &str,
        checksum_asset_name: &str,
        allow_private_for_test: bool,
        version: Option<String>,
        cancel: CancellationToken,
    ) -> Result<VerifiedSidecar, SidecarError> {
        if !license_accepted {
            return Err(SidecarError::LicenseNotAccepted);
        }
        if !allow_private_for_test {
            for (label, raw) in [("checksums_url", checksums_url), ("binary_url", binary_url)] {
                let parsed = url::Url::parse(raw)
                    .map_err(|e| SidecarError::Network(format!("invalid {label} `{raw}`: {e}")))?;
                if parsed.scheme() != "https" {
                    return Err(SidecarError::Network(format!(
                        "{label} must use https:// (got `{}`)",
                        parsed.scheme()
                    )));
                }
            }
        }
        ensure_private_dir(&self.sidecars_dir)?;

        // 1. Fetch official checksum manifest (`<= 1 MiB`).
        let sums_bytes = fetch_bounded(
            transport,
            checksums_url,
            1024 * 1024,
            allow_private_for_test,
            cancel.clone(),
        )
        .await?;
        let sums_text = String::from_utf8(sums_bytes)
            .map_err(|_| SidecarError::Manifest("checksums manifest is not UTF-8".to_owned()))?;
        let expected_sha = parse_sha256_sum_for_asset(&sums_text, checksum_asset_name)
            .ok_or_else(|| SidecarError::MissingChecksumEntry(checksum_asset_name.to_owned()))?;

        // 2. Fetch binary payload (`<= 256 MiB`) into a temp file inside `sidecars_dir`.
        let bin_bytes = fetch_bounded(
            transport,
            binary_url,
            256 * 1024 * 1024,
            allow_private_for_test,
            cancel,
        )
        .await?;

        let actual_sha = sha256_hex_bytes(&bin_bytes);
        if !actual_sha.eq_ignore_ascii_case(&expected_sha) {
            return Err(SidecarError::ChecksumMismatch {
                expected: expected_sha,
                actual: actual_sha,
            });
        }

        let target_name = kind.candidate_exe_names()[0];
        let tmp_path = self.sidecars_dir.join(format!("{target_name}.dl.tmp"));
        let final_path = self.sidecars_dir.join(target_name);
        fs::write(&tmp_path, &bin_bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o700))?;
        }
        fs::rename(&tmp_path, &final_path)?;

        let mut manifest = self.load_manifest()?;
        manifest.entries.insert(
            kind,
            SidecarRecord {
                kind,
                path: final_path.clone(),
                sha256_hex: actual_sha.clone(),
                variant,
                origin: SidecarOrigin::Managed,
                version,
                approved_at_ms: now_ms(),
            },
        );
        self.save_manifest(&manifest)?;

        Ok(VerifiedSidecar {
            kind,
            exe_path: final_path,
            sha256_hex: actual_sha,
            variant,
            origin: SidecarOrigin::Managed,
        })
    }

    /// Removes a pinned sidecar record (and deletes the binary if `origin == Managed`).
    pub fn remove_sidecar(&self, kind: SidecarKind) -> Result<bool, SidecarError> {
        let mut manifest = self.load_manifest()?;
        let Some(rec) = manifest.entries.remove(&kind) else {
            return Ok(false);
        };
        if rec.origin == SidecarOrigin::Managed && rec.path.exists() {
            let _ = fs::remove_file(&rec.path);
        }
        self.save_manifest(&manifest)?;
        Ok(true)
    }
}

/// Parses standard `SHA2-256SUMS` / `checksums.sha256` lines (`<64-hex>  <filename>`).
pub fn parse_sha256_sum_for_asset(manifest_text: &str, asset_name: &str) -> Option<String> {
    for raw_line in manifest_text.lines().take(2048) {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(digest), Some(name_raw)) = (parts.next(), parts.next()) else {
            continue;
        };
        let name = name_raw.trim_start_matches('*');
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) && base == asset_name
        {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}

fn verify_binary_integrity(
    kind: SidecarKind,
    path: &Path,
    expected_sha256: &str,
    origin: SidecarOrigin,
) -> Result<(), SidecarError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| SidecarError::TamperedBinary(kind, format!("cannot stat binary: {e}")))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(SidecarError::TamperedBinary(
            kind,
            "binary is a symlink or non-regular file".to_owned(),
        ));
    }
    #[cfg(unix)]
    if origin == SidecarOrigin::Managed {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let euid = dm_platform::current_euid();
        if meta.uid() != euid {
            return Err(SidecarError::TamperedBinary(
                kind,
                "managed binary is not owned by current user".to_owned(),
            ));
        }
        if (meta.permissions().mode() & 0o022) != 0 {
            return Err(SidecarError::TamperedBinary(
                kind,
                "managed binary is group/world-writable".to_owned(),
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = origin;

    let actual_sha = compute_file_sha256(path)?;
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(SidecarError::TamperedBinary(
            kind,
            format!("SHA-256 mismatch (expected {expected_sha256}, got {actual_sha})"),
        ));
    }
    Ok(())
}

pub fn compute_file_sha256(path: &Path) -> Result<String, SidecarError> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_lower(&hasher.finalize())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX[(b >> 4) as usize]));
        out.push(char::from(HEX[(b & 0x0f) as usize]));
    }
    out
}

fn ensure_private_dir(dir: &Path) -> Result<(), SidecarError> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

async fn fetch_bounded(
    transport: &SecureHttpTransport,
    url: &str,
    max_bytes: usize,
    allow_private_network: bool,
    cancel: CancellationToken,
) -> Result<Vec<u8>, SidecarError> {
    let mut stream = transport
        .open_range_stream_with_cancel(
            RangeRequest {
                url: url.to_owned(),
                referrer_url: None,
                headers: BTreeMap::new(),
                proxy: None,
                allow_private_network,
                http3_mode: dm_protocol::v1::Http3Mode::Disabled,
                range: None,
                if_range: None,
            },
            cancel,
        )
        .await
        .map_err(|e| SidecarError::Network(e.to_string()))?;

    let mut out = Vec::new();
    while let Some(chunk_res) = stream.next_chunk().await {
        let chunk = chunk_res.map_err(|e| SidecarError::Network(e.to_string()))?;
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(SidecarError::Network(format!(
                "sidecar response exceeded {max_bytes} B cap"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
