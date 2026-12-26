//! Durable, **secret-free** resume descriptors for non-HTTP transfers (Phase 6, M6.1 task 1.1).
//!
//! Metalink, BitTorrent and direct `sftp://` / `ftps://` / `ftp://` downloads must survive a pause,
//! a VPN kill-switch trip, a crash and a daemon restart. Everything needed to rebuild the job is
//! persisted here:
//!
//! * a small JSON descriptor in the SQLite `settings` table under `dl_resume:{id}`;
//! * for Metalink and BitTorrent, the original manifest / `.torrent` bytes in
//!   `<data>/resume/{id}.meta4` / `{id}.torrent` (owner-only permissions, SHA-256 pinned by the
//!   descriptor). For a magnet link whose details are not known yet, the link in `{id}.magnet`.
//!
//! The data of a torrent stays as long as its row: it is needed to share the files and to load
//! them again.
//!
//! **Nothing secret is ever stored**: no passwords, private keys, passphrases, cookies or vault
//! values. Credentials are re-read from the `SecretVault` at resume time. The URL kept for direct
//! transfers is the already-sanitized origin (`sanitized_origin_uri`, no userinfo/query) and the
//! non-secret username travels in its own field.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use dm_db::SqliteStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Extensions of all payload files.
const PAYLOADS: [&str; 3] = ["meta4", "torrent", "magnet"];
/// Settings-table key prefix of a persisted descriptor.
pub const RESUME_KEY_PREFIX: &str = "dl_resume:";
/// Descriptor schema version understood by this build.
pub const RESUME_DESCRIPTOR_VERSION: u8 = 1;
/// Maximum size of a persisted Metalink manifest (mirrors `MAX_METALINK_BYTES`).
pub const MAX_META4_PAYLOAD_BYTES: usize = 1024 * 1024;
/// Maximum size of a persisted `.torrent` payload (decoded bytes).
pub const MAX_TORRENT_PAYLOAD_BYTES: usize = 24 * 1024 * 1024;

/// Which non-HTTP engine owns the download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResumeKind {
    Metalink,
    Torrent,
    Sftp,
    Ftps,
    Ftp,
}

impl ResumeKind {
    /// Maps a `downloads.scheme` value onto a non-HTTP kind (`None` for HTTP-family rows).
    #[must_use]
    pub fn from_scheme(scheme: &str) -> Option<Self> {
        match scheme {
            "metalink" => Some(Self::Metalink),
            "torrent" => Some(Self::Torrent),
            "sftp" => Some(Self::Sftp),
            "ftps" => Some(Self::Ftps),
            "ftp" => Some(Self::Ftp),
            _ => None,
        }
    }

    fn payload_extension(self, is_magnet: bool) -> Option<&'static str> {
        match self {
            Self::Metalink => Some("meta4"),
            Self::Torrent if is_magnet => Some("magnet"),
            Self::Torrent => Some("torrent"),
            Self::Sftp | Self::Ftps | Self::Ftp => None,
        }
    }

    fn payload_cap(self) -> usize {
        match self {
            Self::Metalink => MAX_META4_PAYLOAD_BYTES,
            _ => MAX_TORRENT_PAYLOAD_BYTES,
        }
    }
}

/// Non-secret, versioned description of how to rebuild a non-HTTP job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // independent facts about the job
pub struct ResumeDescriptor {
    pub v: u8,
    pub kind: ResumeKind,
    pub dest_dir: String,
    #[serde(default)]
    pub allow_private_network: bool,
    #[serde(default)]
    pub allow_lan_peers: bool,
    #[serde(default)]
    pub selected_files: Option<Vec<usize>>,
    #[serde(default)]
    pub seed_ratio: f64,
    /// The payload is a magnet link, and the details behind it are not known yet.
    #[serde(default)]
    pub is_magnet: bool,
    /// Non-secret SSH/FTP login name (never a password).
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub allow_plaintext_ftp: bool,
    /// Lower-case hex SHA-256 of the persisted `.meta4` / `.torrent` payload file.
    #[serde(default)]
    pub payload_sha256: Option<String>,
}

impl ResumeDescriptor {
    /// A descriptor with every optional field at its neutral value.
    #[must_use]
    pub fn new(kind: ResumeKind, dest_dir: &Path) -> Self {
        Self {
            v: RESUME_DESCRIPTOR_VERSION,
            kind,
            dest_dir: dest_dir.to_string_lossy().into_owned(),
            allow_private_network: false,
            allow_lan_peers: false,
            selected_files: None,
            seed_ratio: 0.0,
            is_magnet: false,
            username: None,
            allow_plaintext_ftp: false,
            payload_sha256: None,
        }
    }
}

/// A descriptor that failed to load (missing / corrupt / tampered).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeLoadError(pub String);

impl std::fmt::Display for ResumeLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Lower-case hex SHA-256 of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn setting_key(id: &str) -> String {
    format!("{RESUME_KEY_PREFIX}{id}")
}

/// Only canonical UUID-ish ids may become file names.
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn payload_path(dir: &Path, id: &str, desc: &ResumeDescriptor) -> Option<PathBuf> {
    if !safe_id(id) {
        return None;
    }
    desc.kind
        .payload_extension(desc.is_magnet)
        .map(|ext| dir.join(format!("{id}.{ext}")))
}

/// Persists `desc` (and the optional manifest `payload`) for download `id`.
///
/// # Errors
/// Returns a message when the payload is too large, the files cannot be written or SQLite
/// refuses the descriptor.
pub async fn persist(
    store: &SqliteStore,
    dir: &Path,
    id: &str,
    mut desc: ResumeDescriptor,
    payload: Option<&[u8]>,
) -> Result<(), String> {
    if !safe_id(id) {
        return Err("download id is not a safe file stem".to_owned());
    }
    if let Some(bytes) = payload {
        let Some(path) = payload_path(dir, id, &desc) else {
            return Err("this transfer kind carries no payload file".to_owned());
        };
        if bytes.len() > desc.kind.payload_cap() {
            return Err("resume payload exceeds its size cap".to_owned());
        }
        desc.payload_sha256 = Some(sha256_hex(bytes));
        let bytes = bytes.to_vec();
        tokio::task::spawn_blocking(move || {
            dm_platform::write_secret_file_user_only(&path, &bytes).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| format!("resume payload write task: {e}"))??;
    }
    let json = serde_json::to_string(&desc).map_err(|e| e.to_string())?;
    store
        .set_setting(&setting_key(id), json)
        .await
        .map_err(|e| e.to_string())
}

/// Loads and validates the descriptor and (when present) the payload bytes for `id`.
///
/// # Errors
/// [`ResumeLoadError`] when the descriptor is absent, unparsable, from an unknown version, or its
/// payload file is missing / does not match the pinned SHA-256.
pub async fn load(
    store: &SqliteStore,
    dir: &Path,
    id: &str,
) -> Result<(ResumeDescriptor, Option<Vec<u8>>), ResumeLoadError> {
    let raw = store
        .get_setting(&setting_key(id))
        .await
        .map_err(|e| ResumeLoadError(format!("resume descriptor unreadable: {e}")))?
        .ok_or_else(|| ResumeLoadError("resume descriptor missing".to_owned()))?;
    let desc: ResumeDescriptor = serde_json::from_str(&raw)
        .map_err(|e| ResumeLoadError(format!("resume descriptor corrupt: {e}")))?;
    if desc.v != RESUME_DESCRIPTOR_VERSION {
        return Err(ResumeLoadError(format!(
            "resume descriptor version {} is not supported",
            desc.v
        )));
    }
    if desc.dest_dir.trim().is_empty() {
        return Err(ResumeLoadError(
            "resume descriptor has an empty destination".to_owned(),
        ));
    }
    let Some(path) = payload_path(dir, id, &desc) else {
        if desc.kind.payload_extension(desc.is_magnet).is_some() {
            return Err(ResumeLoadError("resume payload path invalid".to_owned()));
        }
        return Ok((desc, None));
    };
    let cap = desc.kind.payload_cap();
    let expected = desc
        .payload_sha256
        .clone()
        .ok_or_else(|| ResumeLoadError("resume descriptor lacks a payload digest".to_owned()))?;
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let meta = std::fs::metadata(&path).map_err(|e| format!("resume payload missing: {e}"))?;
        if !meta.is_file() || meta.len() > cap as u64 {
            return Err("resume payload is not a regular file within its size cap".to_owned());
        }
        std::fs::read(&path).map_err(|e| format!("resume payload unreadable: {e}"))
    })
    .await
    .map_err(|e| ResumeLoadError(format!("resume payload read task: {e}")))?
    .map_err(ResumeLoadError)?;
    if sha256_hex(&bytes) != expected {
        return Err(ResumeLoadError(
            "resume payload failed its SHA-256 check (corrupt or tampered)".to_owned(),
        ));
    }
    Ok((desc, Some(bytes)))
}

/// Removes the descriptor and every possible payload file for `id` (best effort, idempotent).
pub async fn scrub(store: &SqliteStore, dir: &Path, id: &str) {
    let _ = store.delete_setting(&setting_key(id)).await;
    scrub_files(dir, id);
}

/// The details are stored, so the magnet link is not needed any more.
pub fn scrub_magnet(dir: &Path, id: &str) {
    if safe_id(id) {
        let _ = std::fs::remove_file(dir.join(format!("{id}.magnet")));
    }
}

/// Synchronous variant of the file part of [`scrub`] (used from non-async cleanup paths).
pub fn scrub_files(dir: &Path, id: &str) {
    if !safe_id(id) {
        return;
    }
    for ext in PAYLOADS {
        let _ = std::fs::remove_file(dir.join(format!("{id}.{ext}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_map_from_schemes() {
        assert_eq!(
            ResumeKind::from_scheme("metalink"),
            Some(ResumeKind::Metalink)
        );
        assert_eq!(ResumeKind::from_scheme("ftp"), Some(ResumeKind::Ftp));
        assert_eq!(ResumeKind::from_scheme("https"), None);
    }

    #[test]
    fn unsafe_ids_never_become_paths() {
        assert!(!safe_id("../x"));
        assert!(!safe_id(""));
        assert!(safe_id("0190-abcd_ef"));
        let mut desc = ResumeDescriptor::new(ResumeKind::Torrent, Path::new("/dl"));
        assert!(payload_path(Path::new("."), "../evil", &desc).is_none());
        let name = |desc: &ResumeDescriptor| payload_path(Path::new(""), "a", desc);
        assert_eq!(name(&desc), Some(PathBuf::from("a.torrent")));
        desc.is_magnet = true;
        assert_eq!(name(&desc), Some(PathBuf::from("a.magnet")));
    }

    #[test]
    fn descriptor_json_carries_no_secret_fields() {
        let mut d = ResumeDescriptor::new(ResumeKind::Sftp, Path::new("/dl"));
        d.username = Some("alice".to_owned());
        let json = serde_json::to_string(&d).unwrap_or_default();
        for banned in [
            "password",
            "passphrase",
            "private_key",
            "cookie",
            "token",
            "secret",
        ] {
            assert!(
                !json.contains(banned),
                "descriptor leaked `{banned}`: {json}"
            );
        }
    }

    #[test]
    fn sha256_hex_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
