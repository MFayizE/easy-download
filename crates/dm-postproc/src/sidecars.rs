//! Managed external sidecar registry with SHA-256 pinning and anti-`PATH`-hijack
//! enforcement (`ADR-006`, `ADR-019`, `OD-4.4`, `T18`, `T19`).
//!
//! Invariants:
//! - Managed sidecars reside strictly under `<app_data>/sidecars/` (Standard) or
//!   `<portable_root>/data/sidecars/` (Portable), never bundled in core installers.
//! - Every execution calls [`SidecarManager::verify_before_exec`], validating:
//!   non-symlink regular file, Unix owner == `current_euid()` & non-group/world-writable,
//!   and exact `SHA-256 == pinned sha256_hex` inside `sidecars.json`.
//! - `yt-dlp`, Deno and Node below their minimum version are refused by the same call.
//! - Every install gets a folder of its own, and `sidecars.json` is replaced last. An interrupted
//!   update therefore leaves the working version alone, and the version before it stays available
//!   for one rollback.
//! - System `PATH` detection is **suggestion-only** (never auto-executes, skips `.`,
//!   download dirs, and temp dirs) until explicitly approved by canonical path.

mod build;
mod release;
mod unpack;
mod version;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use dm_core::traits::RangeRequest;
use dm_net::SecureHttpTransport;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

pub use release::{INITIAL_DENO_VERSION, ReleaseSource, parse_release_checksum};
pub use unpack::MAX_PROGRAM_BYTES;
pub use version::ToolVersion;

use crate::media::private_temp::PrivateTempDir;
use crate::media::runner::{prepare_command, run_command};

/// Supported external sidecar tools (strictly outside core `MIT OR Apache-2.0` installers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidecarKind {
    YtDlp,
    Ffmpeg,
    SevenZip,
    Unrar,
    Deno,
    Node,
}

impl SidecarKind {
    pub const ALL: [Self; 6] = [
        Self::YtDlp,
        Self::Deno,
        Self::Node,
        Self::Ffmpeg,
        Self::SevenZip,
        Self::Unrar,
    ];

    /// The oldest version that may be started. A tool with a minimum must report its version.
    pub const fn minimum_version(self) -> Option<&'static str> {
        match self {
            Self::YtDlp => Some("2026.07.04"),
            Self::Deno => Some("2.8.1"),
            Self::Node => Some("22.0.0"),
            Self::Ffmpeg | Self::SevenZip | Self::Unrar => None,
        }
    }

    /// Whether this app installs and updates the tool itself on this system.
    pub fn has_managed_install(self) -> bool {
        release::asset_for_this_system(self).is_some()
            || (self == Self::Ffmpeg && build::PinnedBuild::for_this_system().is_some())
    }

    /// Reads a tool name as used in routes and settings.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "ffmpeg",
            Self::SevenZip => "7z",
            Self::Unrar => "unrar",
            Self::Deno => "deno",
            Self::Node => "node",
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
                Self::Deno => &["deno.exe"],
                Self::Node => &["node.exe"],
            }
        }
        #[cfg(not(windows))]
        {
            match self {
                Self::YtDlp => &["yt-dlp"],
                Self::Ffmpeg => &["ffmpeg"],
                Self::SevenZip => &["7z", "7zz", "7za"],
                Self::Unrar => &["unrar"],
                Self::Deno => &["deno"],
                Self::Node => &["node"],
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
                "FFmpeg (LGPLv2.1+) joins picture and sound, and converts or cuts videos. Downloaded separately from the builds of BtbN on GitHub."
            }
            (SidecarKind::Ffmpeg, Self::Gpl) => {
                "FFmpeg GPLv3 optional external sidecar (includes libx264/libx265). Downloaded separately; never bundled in Downdeck."
            }
            (SidecarKind::YtDlp, _) => {
                "yt-dlp (Unlicense) optional external sidecar. Downloaded separately from official release checksums."
            }
            (SidecarKind::SevenZip, _) => {
                "7-Zip optional external sidecar (LGPL-2.1+ / BSD / unRAR restriction). Explicitly approved by user."
            }
            (SidecarKind::Unrar, _) => {
                "UnRAR optional external sidecar (non-free source-available). Never linked or bundled in Downdeck."
            }
            (SidecarKind::Deno, _) => {
                "Deno (MIT, Deno Land Inc.) optional JavaScript runtime that yt-dlp needs for some sites, such as YouTube. Downloaded separately from its official release."
            }
            (SidecarKind::Node, _) => {
                "Node.js (MIT) can replace Deno as the JavaScript runtime for yt-dlp. Never downloaded; approve a copy you installed yourself."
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
    /// The other files of the program with their SHA-256, by name, in the same folder.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub companions: BTreeMap<String, String>,
}

/// On-disk manifest schema for pinned sidecars (`sidecars.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarManifest {
    pub schema: u32,
    pub entries: BTreeMap<SidecarKind, SidecarRecord>,
    /// The version before the current one, kept for one rollback.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub previous: BTreeMap<SidecarKind, SidecarRecord>,
}

impl Default for SidecarManifest {
    fn default() -> Self {
        Self {
            schema: 1,
            entries: BTreeMap::new(),
            previous: BTreeMap::new(),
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
    #[error(
        "the checksum file ({checksum_file}) and GitHub ({github}) publish different hashes; nothing was installed"
    )]
    HashSourcesDisagree {
        checksum_file: String,
        github: String,
    },
    #[error("unusable release: {0}")]
    Release(String),
    #[error("refused archive: {0}")]
    Archive(String),
    #[error("{} is not installed by Downdeck; approve the path of a copy you installed", .0.as_str())]
    NoManagedInstall(SidecarKind),
    #[error("{} {found} is older than the minimum {minimum}; update it first", .kind.as_str())]
    BelowMinimum {
        kind: SidecarKind,
        found: String,
        minimum: &'static str,
    },
    #[error("the version of {} is unknown; install or approve it again", .0.as_str())]
    UnknownVersion(SidecarKind),
    #[error("the selected file does not answer `--version` as {name} does: {1}", name = .0.as_str())]
    NotTheProgram(SidecarKind, String),
    #[error("{} is being installed already", .0.as_str())]
    Busy(SidecarKind),
    #[error("there is no previous version of {} to return to", .0.as_str())]
    NoPreviousVersion(SidecarKind),
    #[error("network error downloading sidecar: {0}")]
    Network(String),
    #[error("invalid sidecar manifest: {0}")]
    Manifest(String),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

/// What a check for updates found. Nothing is installed by checking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    pub installed: Option<String>,
    pub latest: String,
    pub update_available: bool,
    pub download_bytes: u64,
}

/// How long a program may take to answer `--version`. `yt-dlp` unpacks itself first.
const VERSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// Folder under `<sidecars_dir>` with one subfolder per installed version.
const VERSIONS_DIR: &str = "versions";
/// More than this lie in a folder that does not belong to one program.
const MAX_LIBRARIES: usize = 64;

/// Manages optional external sidecars under a dedicated directory.
#[derive(Debug, Clone)]
pub struct SidecarManager {
    sidecars_dir: PathBuf,
    manifest_path: PathBuf,
    /// Held while `sidecars.json` is read, changed and written back.
    changing: Arc<Mutex<()>>,
    installing: Arc<Mutex<BTreeMap<SidecarKind, InstallProgress>>>,
}

/// How much of a program is here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InstallProgress {
    pub done: u64,
    /// `0` until the size is known.
    pub total: u64,
}

/// One running install. Its entry goes away with it, also after a failure.
struct Installing {
    kind: SidecarKind,
    all: Arc<Mutex<BTreeMap<SidecarKind, InstallProgress>>>,
}

impl Installing {
    fn report(&self, done: u64, total: u64) {
        lock(&self.all).insert(self.kind, InstallProgress { done, total });
    }
}

impl Drop for Installing {
    fn drop(&mut self) {
        lock(&self.all).remove(&self.kind);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SidecarManager {
    pub fn new(sidecars_dir: impl Into<PathBuf>) -> Self {
        let dir = sidecars_dir.into();
        let manifest_path = dir.join("sidecars.json");
        Self {
            sidecars_dir: dir,
            manifest_path,
            changing: Arc::new(Mutex::new(())),
            installing: Arc::default(),
        }
    }

    /// The progress of an install that runs now.
    pub fn install_progress(&self, kind: SidecarKind) -> Option<InstallProgress> {
        lock(&self.installing).get(&kind).copied()
    }

    fn begin_install(&self, kind: SidecarKind) -> Result<Installing, SidecarError> {
        let mut all = lock(&self.installing);
        if all.contains_key(&kind) {
            return Err(SidecarError::Busy(kind));
        }
        all.insert(kind, InstallProgress::default());
        Ok(Installing {
            kind,
            all: Arc::clone(&self.installing),
        })
    }

    pub fn sidecars_dir(&self) -> &Path {
        &self.sidecars_dir
    }

    /// The application data folder, which holds `sidecars/` and `tmp/`.
    pub fn data_dir(&self) -> &Path {
        self.sidecars_dir.parent().unwrap_or(&self.sidecars_dir)
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        lock(&self.changing)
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
        let mut file = File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&tmp, &self.manifest_path)?;
        Ok(())
    }

    /// Re-verifies a pinned sidecar immediately before execution: non-symlink regular file, safe
    /// Unix ownership/permissions, exact SHA-256, and the minimum version.
    pub fn verify_before_exec(&self, kind: SidecarKind) -> Result<VerifiedSidecar, SidecarError> {
        let manifest = self.load_manifest()?;
        let rec = manifest
            .entries
            .get(&kind)
            .ok_or(SidecarError::NotInstalled(kind))?;
        verify_record(rec)
    }

    /// The JavaScript runtime `yt-dlp` may use: Deno if there is one, otherwise Node, otherwise
    /// none. A runtime that fails its check is an error, not a reason to try the next one.
    pub fn verify_js_runtime(&self) -> Result<Option<VerifiedSidecar>, SidecarError> {
        for kind in [SidecarKind::Deno, SidecarKind::Node] {
            match self.verify_before_exec(kind) {
                Err(SidecarError::NotInstalled(_)) => {}
                found => return found.map(Some),
            }
        }
        Ok(None)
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
        let canonical = regular_file(kind, candidate_path)?;
        let companions = libraries_beside(kind, &canonical)?;
        let record = SidecarRecord {
            kind,
            sha256_hex: compute_file_sha256(&canonical)?,
            path: canonical,
            variant,
            origin: SidecarOrigin::UserApprovedPath,
            version,
            approved_at_ms: now_ms(),
            companions,
        };
        self.make_current(&record)
    }

    /// Approves a path as [`Self::approve_system_path`] does. A tool with a minimum version is
    /// first asked for its version, so an old or wrong program is never pinned.
    pub async fn approve_local_program(
        &self,
        kind: SidecarKind,
        candidate_path: &Path,
        variant: SidecarVariant,
        cancel: CancellationToken,
    ) -> Result<(VerifiedSidecar, Option<String>), SidecarError> {
        if kind.minimum_version().is_none() {
            let approved = self.approve_system_path(kind, candidate_path, variant, None)?;
            return Ok((approved, None));
        }
        let canonical = regular_file(kind, candidate_path)?;
        // A `.cmd` or `.ps1` stand-in would start something that is not pinned.
        #[cfg(windows)]
        if !canonical
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(SidecarError::NotTheProgram(kind, "not an .exe file".into()));
        }
        let pins = || {
            let libraries = libraries_beside(kind, &canonical)?;
            Ok::<_, SidecarError>((compute_file_sha256(&canonical)?, libraries))
        };
        let before = pins()?;
        let version = self
            .ask_version(kind, &canonical, cancel)
            .await?
            .to_string();
        check_minimum(kind, Some(&version))?;
        if pins()? != before {
            return Err(SidecarError::TamperedBinary(
                kind,
                "the file changed while it was checked".to_owned(),
            ));
        }
        let approved =
            self.approve_system_path(kind, &canonical, variant, Some(version.clone()))?;
        Ok((approved, Some(version)))
    }

    /// Runs `<exe> --version` with an empty environment in a folder of its own.
    async fn ask_version(
        &self,
        kind: SidecarKind,
        exe: &Path,
        cancel: CancellationToken,
    ) -> Result<ToolVersion, SidecarError> {
        let refuse = |why: String| SidecarError::NotTheProgram(kind, why);
        let temp = PrivateTempDir::create(self.data_dir())?;
        let mut command = prepare_command(exe, &[OsString::from("--version")], &temp, true);
        // Windows programs cannot load system libraries without it.
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
        #[cfg(not(windows))]
        let _ = &mut command;
        let (lines, mut output) = tokio::sync::mpsc::channel(8);
        let stop = cancel.child_token();
        let _stop_on_return = stop.clone().drop_guard();
        let first = async {
            let mut first = None;
            while let Some(line) = output.recv().await {
                first.get_or_insert(line);
            }
            first
        };
        let answered = tokio::time::timeout(VERSION_TIMEOUT, async {
            tokio::join!(run_command(command, stop, lines), first)
        })
        .await;
        let (status, first) = answered.map_err(|_| refuse("no answer in time".to_owned()))?;
        status.map_err(|e| refuse(e.to_string()))?;
        first
            .and_then(|line| ToolVersion::reported_by(kind, &line))
            .ok_or_else(|| refuse("unexpected output".to_owned()))
    }

    /// Installs or updates `yt-dlp` or Deno from its official release. The archive or program must
    /// match both the checksum file of the release and the digest published by GitHub before it is
    /// opened. `version` selects a release; without it Deno is installed at
    /// [`INITIAL_DENO_VERSION`] and `yt-dlp` at the latest one. Of `FFmpeg` there is the one build
    /// that this version of Downdeck knows by its hash.
    #[allow(clippy::too_many_arguments)]
    pub async fn install_release(
        &self,
        transport: &SecureHttpTransport,
        source: &ReleaseSource,
        kind: SidecarKind,
        version: Option<&str>,
        license_accepted: bool,
        cancel: CancellationToken,
    ) -> Result<(VerifiedSidecar, String), SidecarError> {
        if !license_accepted {
            return Err(SidecarError::LicenseNotAccepted);
        }
        let installing = self.begin_install(kind)?;
        if kind == SidecarKind::Ffmpeg {
            return self
                .install_build(transport, source, version, &installing, cancel)
                .await;
        }
        if !kind.has_managed_install() {
            return Err(SidecarError::NoManagedInstall(kind));
        }
        let wanted = version
            .or((kind == SidecarKind::Deno).then_some(INITIAL_DENO_VERSION))
            .map(|v| {
                ToolVersion::parse(v)
                    .ok_or_else(|| SidecarError::Release("malformed version".to_owned()))
            })
            .transpose()?;
        if let Some(wanted) = &wanted {
            check_minimum(kind, Some(&wanted.to_string()))?;
        }
        let release = source
            .find(transport, kind, wanted.as_ref(), cancel.clone())
            .await?;
        let version = release.version.to_string();
        check_minimum(kind, Some(&version))?;
        let expected = source
            .agreed_sha256(transport, &release, cancel.clone())
            .await?;
        let data = source
            .download(transport, &release, &installing, cancel)
            .await?;
        let actual = sha256_hex_bytes(&data);
        if actual != expected {
            return Err(SidecarError::ChecksumMismatch { expected, actual });
        }
        let manager = self.clone();
        let record_version = version.clone();
        let verified = tokio::task::spawn_blocking(move || {
            let program = kind.candidate_exe_names()[0];
            manager.place_managed(
                kind,
                SidecarVariant::Upstream,
                Some(record_version),
                |folder| {
                    let sha256 = write_program(&folder.join(program), |out| {
                        if release.asset.zipped {
                            unpack::unpack_single_file(&data, program, MAX_PROGRAM_BYTES, out)?;
                        } else {
                            out.write_all(&data)?;
                        }
                        Ok(())
                    })?;
                    Ok(BTreeMap::from([(program.to_owned(), sha256)]))
                },
            )
        })
        .await
        .map_err(|e| SidecarError::Io(io::Error::other(e.to_string())))??;
        Ok((verified, version))
    }

    /// Compares the installed version with the latest release. Reads release data only.
    pub async fn check_update(
        &self,
        transport: &SecureHttpTransport,
        source: &ReleaseSource,
        kind: SidecarKind,
        cancel: CancellationToken,
    ) -> Result<UpdateCheck, SidecarError> {
        if kind == SidecarKind::Ffmpeg {
            return self.check_build(source);
        }
        let release = source.find(transport, kind, None, cancel).await?;
        let installed = self
            .load_manifest()?
            .entries
            .get(&kind)
            .map(|r| r.version.clone());
        let update_available = installed.as_ref().is_some_and(|version| {
            // An unknown version cannot be started, so any release is better.
            version
                .as_deref()
                .and_then(ToolVersion::parse)
                .is_none_or(|v| v < release.version)
        });
        Ok(UpdateCheck {
            installed: installed.flatten(),
            latest: release.version.to_string(),
            update_available,
            download_bytes: release.size,
        })
    }

    /// Returns to the version before the last install. The current one becomes the previous one.
    pub fn rollback(&self, kind: SidecarKind) -> Result<VerifiedSidecar, SidecarError> {
        let _guard = self.lock();
        let mut manifest = self.load_manifest()?;
        let previous = manifest
            .previous
            .get(&kind)
            .cloned()
            .ok_or(SidecarError::NoPreviousVersion(kind))?;
        let verified = verify_record(&previous)?;
        if let Some(current) = manifest.entries.insert(kind, previous) {
            manifest.previous.insert(kind, current);
        }
        self.save_manifest(&manifest)?;
        Ok(verified)
    }

    /// Downloads a managed sidecar binary AND its official checksum manifest via
    /// `dm-net` [`SecureHttpTransport`], requires `license_accepted == true`,
    /// verifies exact SHA-256 before anything is written under `<sidecars_dir>`, and pins it in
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

        // 2. Fetch binary payload (`<= 256 MiB`).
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
        let program = kind.candidate_exe_names()[0];
        self.place_managed(kind, variant, version, |folder| {
            let sha256 =
                write_program(&folder.join(program), |out| Ok(out.write_all(&bin_bytes)?))?;
            Ok(BTreeMap::from([(program.to_owned(), sha256)]))
        })
    }

    /// Asks the installed program for its version and records it. An old or wrong program is taken
    /// out of use again.
    pub async fn confirm_version(
        &self,
        kind: SidecarKind,
        cancel: CancellationToken,
    ) -> Result<String, SidecarError> {
        let entry = self.load_manifest()?.entries.remove(&kind);
        let rec = entry.ok_or(SidecarError::NotInstalled(kind))?;
        verify_files(&rec)?;
        let checked = match self.ask_version(kind, &rec.path, cancel).await {
            Ok(version) => {
                let version = version.to_string();
                check_minimum(kind, Some(&version)).map(|()| version)
            }
            Err(error) => Err(error),
        };
        let _guard = self.lock();
        let mut manifest = self.load_manifest()?;
        if manifest.entries.get(&kind) != Some(&rec) {
            return Err(SidecarError::NotInstalled(kind));
        }
        if let Ok(version) = &checked {
            if let Some(entry) = manifest.entries.get_mut(&kind) {
                entry.version = Some(version.clone());
            }
        } else {
            manifest.entries.remove(&kind);
            if let Some(previous) = manifest.previous.remove(&kind) {
                manifest.entries.insert(kind, previous);
            }
        }
        self.save_manifest(&manifest)?;
        if checked.is_err() {
            self.discard(&rec);
        }
        checked
    }

    /// Writes a program into a new folder and makes it the current version. `write` returns the
    /// SHA-256 of each file it has written. Until the last step `sidecars.json` names the old
    /// version, which is never touched.
    fn place_managed(
        &self,
        kind: SidecarKind,
        variant: SidecarVariant,
        version: Option<String>,
        write: impl FnOnce(&Path) -> Result<BTreeMap<String, String>, SidecarError>,
    ) -> Result<VerifiedSidecar, SidecarError> {
        ensure_private_dir(&self.sidecars_dir)?;
        let versions = self.sidecars_dir.join(VERSIONS_DIR);
        ensure_private_dir(&versions)?;
        let folder = versions.join(format!("{}-{}", kind.as_str(), uuid::Uuid::now_v7()));
        dm_platform::create_private_dir(&folder)
            .map_err(|e| SidecarError::Io(io::Error::other(e.to_string())))?;
        let program = kind.candidate_exe_names()[0];
        let placed = (|| {
            let mut files = write(&folder)?;
            let sha256_hex = files
                .remove(program)
                .ok_or_else(|| SidecarError::Archive(format!("{program} is missing")))?;
            self.make_current(&SidecarRecord {
                kind,
                path: folder.join(program),
                sha256_hex,
                variant,
                origin: SidecarOrigin::Managed,
                version,
                approved_at_ms: now_ms(),
                companions: files,
            })
        })();
        if placed.is_err() {
            let _ = fs::remove_dir_all(&folder);
        }
        placed
    }

    /// Pins `record` and keeps the version it replaces for one rollback.
    fn make_current(&self, record: &SidecarRecord) -> Result<VerifiedSidecar, SidecarError> {
        verify_files(record)?;
        let _guard = self.lock();
        let kind = record.kind;
        let mut manifest = self.load_manifest()?;
        let replaced = manifest.entries.insert(kind, record.clone());
        let dropped = match replaced {
            // The same program again, or a file changed in place, is nothing to return to.
            Some(old) if old.sha256_hex == record.sha256_hex || old.path == record.path => {
                Some(old).filter(|old| old.path != record.path)
            }
            Some(old) => manifest.previous.insert(kind, old),
            None => None,
        };
        self.save_manifest(&manifest)?;
        if let Some(dropped) = dropped {
            self.discard(&dropped);
        }
        Ok(VerifiedSidecar::from(record))
    }

    /// Deletes the files of a managed version that is no longer listed. Never a user's own file.
    fn discard(&self, record: &SidecarRecord) {
        if record.origin != SidecarOrigin::Managed || !record.path.starts_with(&self.sidecars_dir) {
            return;
        }
        let _ = fs::remove_file(&record.path);
        for name in record.companions.keys() {
            let _ = fs::remove_file(record.path.with_file_name(name));
        }
        // Only the version's own folder is empty afterwards.
        if let Some(folder) = record.path.parent()
            && folder != self.sidecars_dir
        {
            let _ = fs::remove_dir(folder);
        }
    }

    /// Removes version folders that `sidecars.json` does not list, left by an interrupted install
    /// or by a program that was still running. Call it before any install starts.
    pub fn sweep_unlisted_versions(&self) {
        let _guard = self.lock();
        // An unreadable list says nothing about what is unused.
        let Ok(manifest) = self.load_manifest() else {
            return;
        };
        let Ok(folders) = fs::read_dir(self.sidecars_dir.join(VERSIONS_DIR)) else {
            return;
        };
        for folder in folders.flatten() {
            let path = folder.path();
            let listed = manifest
                .entries
                .values()
                .chain(manifest.previous.values())
                .any(|record| record.path.starts_with(&path));
            if !listed && folder.file_type().is_ok_and(|t| t.is_dir()) {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }

    /// Removes a sidecar and its previous version (and deletes their files if managed).
    pub fn remove_sidecar(&self, kind: SidecarKind) -> Result<bool, SidecarError> {
        let _guard = self.lock();
        let mut manifest = self.load_manifest()?;
        let removed = [
            manifest.entries.remove(&kind),
            manifest.previous.remove(&kind),
        ];
        if removed.iter().all(Option::is_none) {
            return Ok(false);
        }
        self.save_manifest(&manifest)?;
        for record in removed.iter().flatten() {
            self.discard(record);
        }
        Ok(true)
    }
}

impl From<&SidecarRecord> for VerifiedSidecar {
    fn from(record: &SidecarRecord) -> Self {
        Self {
            kind: record.kind,
            exe_path: record.path.clone(),
            sha256_hex: record.sha256_hex.clone(),
            variant: record.variant,
            origin: record.origin,
        }
    }
}

fn verify_record(record: &SidecarRecord) -> Result<VerifiedSidecar, SidecarError> {
    check_minimum(record.kind, record.version.as_deref())?;
    verify_files(record)?;
    Ok(VerifiedSidecar::from(record))
}

/// Checks the program and the files it loads. Windows also loads other libraries from the folder of
/// a program, so nothing else may lie there.
fn verify_files(record: &SidecarRecord) -> Result<(), SidecarError> {
    let check = |path: &Path, sha256: &str| {
        verify_binary_integrity(record.kind, path, sha256, record.origin)
    };
    check(&record.path, &record.sha256_hex)?;
    let approved = record.origin == SidecarOrigin::UserApprovedPath;
    if record.companions.is_empty() && !(approved && cfg!(windows)) {
        return Ok(());
    }
    for (name, sha256) in &record.companions {
        check(&record.path.with_file_name(name), sha256)?;
    }
    for entry in fs::read_dir(record.path.parent().unwrap_or(&record.path))? {
        let name = entry?.file_name();
        let listed = Some(name.as_os_str()) == record.path.file_name()
            || name
                .to_str()
                .is_some_and(|n| record.companions.contains_key(n));
        // Beside a program of the user lie files that it does not load by itself.
        if !listed && (!approved || is_library(&name)) {
            return Err(SidecarError::TamperedBinary(
                record.kind,
                format!("`{}` does not belong to it", name.to_string_lossy()),
            ));
        }
    }
    Ok(())
}

/// Windows takes the libraries of a program from its own folder first.
fn is_library(name: &std::ffi::OsStr) -> bool {
    cfg!(windows)
        && Path::new(name)
            .extension()
            .is_some_and(|ending| ending.eq_ignore_ascii_case("dll"))
}

/// The libraries that lie beside `exe`, with their SHA-256. Always empty outside Windows.
fn libraries_beside(
    kind: SidecarKind,
    exe: &Path,
) -> Result<BTreeMap<String, String>, SidecarError> {
    let mut found = BTreeMap::new();
    if !cfg!(windows) {
        return Ok(found);
    }
    for entry in fs::read_dir(exe.parent().unwrap_or(exe))? {
        let entry = entry?;
        let name = entry.file_name();
        if !is_library(&name) {
            continue;
        }
        let Some(name) = name.to_str().filter(|_| found.len() < MAX_LIBRARIES) else {
            return Err(SidecarError::NotTheProgram(
                kind,
                "too many other libraries lie in its folder; put it into a folder of its own"
                    .to_owned(),
            ));
        };
        found.insert(name.to_owned(), compute_file_sha256(&entry.path())?);
    }
    Ok(found)
}

/// Writes one file of a program, for the current user only, and returns its SHA-256.
fn write_program(
    path: &Path,
    write: impl FnOnce(&mut HashingWriter) -> Result<(), SidecarError>,
) -> Result<String, SidecarError> {
    let mut out = HashingWriter {
        file: File::create_new(path)?,
        hasher: Sha256::new(),
    };
    write(&mut out)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        out.file
            .set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    out.file.sync_all()?;
    Ok(hex_lower(&out.hasher.finalize()))
}

/// The canonical path of a regular file that is not a link.
fn regular_file(kind: SidecarKind, path: &Path) -> Result<PathBuf, SidecarError> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(SidecarError::TamperedBinary(
            kind,
            "approved path must be a regular non-symlink file".to_owned(),
        ));
    }
    Ok(path.canonicalize()?)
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

/// Refuses versions below the minimum of `kind`, and unknown ones if it has a minimum.
fn check_minimum(kind: SidecarKind, version: Option<&str>) -> Result<(), SidecarError> {
    let Some(minimum) = kind.minimum_version() else {
        return Ok(());
    };
    let found = version
        .and_then(ToolVersion::parse)
        .ok_or(SidecarError::UnknownVersion(kind))?;
    if ToolVersion::parse(minimum).is_none_or(|min| found < min) {
        return Err(SidecarError::BelowMinimum {
            kind,
            found: found.to_string(),
            minimum,
        });
    }
    Ok(())
}

/// Hashes everything written through it.
struct HashingWriter {
    file: File,
    hasher: Sha256,
}

impl Write for HashingWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.file.write(data)?;
        self.hasher.update(&data[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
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
    fetch_reported(
        transport,
        url,
        max_bytes,
        allow_private_network,
        cancel,
        |_| {},
    )
    .await
}

/// As [`fetch_bounded`]. `on_bytes` hears how many bytes are here after each piece.
async fn fetch_reported(
    transport: &SecureHttpTransport,
    url: &str,
    max_bytes: usize,
    allow_private_network: bool,
    cancel: CancellationToken,
    on_bytes: impl Fn(u64) + Send,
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
        on_bytes(out.len() as u64);
    }
    Ok(out)
}
