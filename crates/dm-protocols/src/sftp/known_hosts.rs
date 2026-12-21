//! App-owned SSH `known_hosts` verifier & atomic TOFU pin store (`ADR-023`, `T26`).
//!
//! - **Standard Mode:** Reads host `~/.ssh/known_hosts` strictly **read-only**,
//!   and reads/writes user-approved TOFU pins ONLY to `<app_data>/config/known_hosts`.
//! - **Portable Mode:** Reads/writes **ONLY** `<portable_root>/data/config/known_hosts`
//!   (zero access to host `~/.ssh`!).
//! - **Changed Host Key:** ALWAYS fails hard (`HostKeyCheck::Mismatch`) — never
//!   overwrites an existing pin and never allows credentials to be transmitted.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use dm_platform::AppMode;
use russh::keys::{HashAlg, PublicKey};
use uuid::Uuid;

/// Storage mode controlling whether host `~/.ssh/known_hosts` may be read.
#[derive(Debug, Clone)]
pub enum KnownHostsMode {
    /// Standard install: reads `system_known_hosts` read-only (if present) and
    /// persists approved pins exclusively into `app_known_hosts`.
    Standard {
        app_known_hosts: PathBuf,
        system_known_hosts: Option<PathBuf>,
    },
    /// Portable install: strictly isolated to `app_known_hosts` (ZERO host `~/.ssh`).
    Portable { app_known_hosts: PathBuf },
}

impl KnownHostsMode {
    /// Builds the policy directly from `AppMode` and app config directory.
    pub fn from_app_mode(mode: &AppMode, config_dir: &Path) -> Self {
        let app_known_hosts = config_dir.join("known_hosts");
        match mode {
            AppMode::Portable(_) => Self::Portable { app_known_hosts },
            AppMode::Standard => {
                let system_known_hosts = default_user_ssh_known_hosts();
                Self::Standard {
                    app_known_hosts,
                    system_known_hosts,
                }
            }
        }
    }

    /// Path to the writable app-owned `known_hosts` pin file.
    pub fn app_known_hosts_path(&self) -> &Path {
        match self {
            Self::Standard {
                app_known_hosts, ..
            }
            | Self::Portable { app_known_hosts } => app_known_hosts,
        }
    }

    /// Optional read-only host `~/.ssh/known_hosts` path (`None` in Portable Mode).
    pub fn system_known_hosts_path(&self) -> Option<&Path> {
        match self {
            Self::Standard {
                system_known_hosts, ..
            } => system_known_hosts.as_deref(),
            Self::Portable { .. } => None,
        }
    }
}

/// Verdict produced when comparing a server-presented SSH host key against `known_hosts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyCheck {
    Trusted {
        sha256_fingerprint: String,
    },
    Unknown {
        host: String,
        port: u16,
        key_type: String,
        sha256_fingerprint: String,
        key_openssh: String,
    },
    Mismatch {
        host: String,
        port: u16,
        expected_fingerprint: String,
        presented_fingerprint: String,
    },
}

/// App-owned `known_hosts` store supporting explicit TOFU pin approval.
#[derive(Debug, Clone)]
pub struct KnownHostsStore {
    mode: KnownHostsMode,
}

impl KnownHostsStore {
    pub const fn new(mode: KnownHostsMode) -> Self {
        Self { mode }
    }

    pub const fn mode(&self) -> &KnownHostsMode {
        &self.mode
    }

    /// Checks a presented SSH public key against `app_known_hosts` (and, in
    /// Standard Mode only, read-only `system_known_hosts`).
    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> HostKeyCheck {
        let app_path = self.mode.app_known_hosts_path();
        let sys_path = self.mode.system_known_hosts_path();
        verify_host_key(host, port, key, app_path, sys_path)
    }

    /// Atomically persists an explicitly user-approved host-key pin into
    /// `app_known_hosts` (`0600` on Unix).
    ///
    /// Refuses to overwrite an existing pin with a **different** key (prevents
    /// silent MITM re-pinning).
    pub fn approve_host_key(
        &self,
        host: &str,
        port: u16,
        key_openssh: &str,
    ) -> Result<String, std::io::Error> {
        let clean_host = host.trim();
        if clean_host.is_empty() || clean_host.bytes().any(|b| b <= 0x1F || b == 0x7F) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid host for known_hosts entry",
            ));
        }
        let parsed_key = PublicKey::from_openssh(key_openssh.trim()).map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid OpenSSH public key: {e}"),
            )
        })?;
        let presented_fp = format_sha256_fingerprint(&parsed_key);

        match self.check(clean_host, port, &parsed_key) {
            HostKeyCheck::Trusted { sha256_fingerprint } => return Ok(sha256_fingerprint),
            HostKeyCheck::Mismatch {
                expected_fingerprint,
                ..
            } => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!(
                        "refusing to overwrite pinned host key for {clean_host}:{port} (pinned {expected_fingerprint}, presented {presented_fp})"
                    ),
                ));
            }
            HostKeyCheck::Unknown { .. } => {}
        }

        let app_path = self.mode.app_known_hosts_path();
        if let Some(parent) = app_path.parent() {
            fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }

        let mut existing = match fs::read_to_string(app_path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        if !existing.is_empty() && !existing.ends_with('\n') {
            existing.push('\n');
        }
        let host_entry = format_host_entry(clean_host, port);
        let openssh_line = parsed_key.to_openssh().map_err(|e| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("failed to encode OpenSSH key: {e}"),
            )
        })?;
        let _ = writeln!(existing, "{host_entry} {openssh_line}");

        write_atomic_private(app_path, existing.as_bytes())?;
        Ok(presented_fp)
    }
}

/// Formats an OpenSSH `known_hosts` host pattern (`host` for port 22, `[host]:port` otherwise).
pub fn format_host_entry(host: &str, port: u16) -> String {
    let h = host.trim().to_ascii_lowercase();
    if port == 22 {
        h
    } else {
        format!("[{h}]:{port}")
    }
}

/// Formats an SSH host key's SHA-256 fingerprint (`SHA256:<unpadded-base64>`).
pub fn format_sha256_fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// Checks `key` against `app_known_hosts` first, then optional read-only
/// `system_known_hosts`. Never modifies either file.
///
/// Collects **all** pinned keys matching `(host, port)` across both files
/// (supporting plain hosts, `[host]:port`, comma-separated host patterns, and
/// OpenSSH `|1|<salt_b64>|<hmac_sha1_b64>` hashed hostnames). Returns `Trusted`
/// if **any** matching key equals `key`'s SHA-256 fingerprint, `Mismatch` if
/// pinned keys exist for the host and none match, else `Unknown`.
pub fn verify_host_key(
    host: &str,
    port: u16,
    key: &PublicKey,
    app_known_hosts: &Path,
    system_known_hosts: Option<&Path>,
) -> HostKeyCheck {
    let presented_fp = format_sha256_fingerprint(key);
    let key_type = key.algorithm().to_string();
    let key_openssh = key.to_openssh().unwrap_or_default();

    let mut candidate_paths = vec![app_known_hosts];
    if let Some(sys) = system_known_hosts {
        candidate_paths.push(sys);
    }

    let target_plain = host.trim().to_ascii_lowercase();
    let target_bracketed = format_host_entry(&target_plain, port);

    let mut first_expected_fp: Option<String> = None;

    for path in candidate_paths {
        let Ok(contents) = fs::read_to_string(path) else {
            continue;
        };
        for pinned_key in find_all_pinned_keys(&contents, &target_plain, port, &target_bracketed) {
            let expected_fp = format_sha256_fingerprint(&pinned_key);
            if expected_fp == presented_fp {
                return HostKeyCheck::Trusted {
                    sha256_fingerprint: presented_fp,
                };
            }
            if first_expected_fp.is_none() {
                first_expected_fp = Some(expected_fp);
            }
        }
    }

    if let Some(expected_fingerprint) = first_expected_fp {
        return HostKeyCheck::Mismatch {
            host: host.to_owned(),
            port,
            expected_fingerprint,
            presented_fingerprint: presented_fp,
        };
    }

    HostKeyCheck::Unknown {
        host: host.to_owned(),
        port,
        key_type,
        sha256_fingerprint: presented_fp,
        key_openssh,
    }
}

fn find_all_pinned_keys(
    contents: &str,
    target_plain: &str,
    port: u16,
    target_bracketed: &str,
) -> Vec<PublicKey> {
    let mut keys = Vec::new();
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(host_field) = parts.next() else {
            continue;
        };
        let Some(key_type) = parts.next() else {
            continue;
        };
        let Some(key_b64) = parts.next() else {
            continue;
        };
        // Skip @cert-authority / @revoked markers for plain host-key pinning.
        if host_field.starts_with('@') {
            continue;
        }
        let matches_host = if host_field.starts_with("|1|") {
            matches_hashed_host(host_field, target_plain, port, target_bracketed)
        } else {
            host_field.split(',').any(|pat| {
                let p = pat.trim().to_ascii_lowercase();
                if port == 22 {
                    p == target_plain || p == target_bracketed
                } else {
                    p == target_bracketed
                }
            })
        };
        if !matches_host {
            continue;
        }
        let openssh = format!("{key_type} {key_b64}");
        if let Ok(pk) = PublicKey::from_openssh(&openssh) {
            keys.push(pk);
        }
    }
    keys
}

/// Verifies an OpenSSH `|1|<salt_b64>|<hmac_sha1_b64>` hashed host entry
/// using `aws-lc-rs` HMAC-SHA1 (zero new crates, constant-time compare).
fn matches_hashed_host(entry: &str, target_plain: &str, port: u16, target_bracketed: &str) -> bool {
    let Some(rest) = entry.strip_prefix("|1|") else {
        return false;
    };
    let Some((salt_b64, expected_b64)) = rest.split_once('|') else {
        return false;
    };
    if expected_b64.contains('|') {
        return false;
    }
    let (Some(salt), Some(expected)) =
        (decode_base64_std(salt_b64), decode_base64_std(expected_b64))
    else {
        return false;
    };
    if expected.len() != 20 {
        return false;
    }
    let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
    let check_one =
        |candidate: &str| aws_lc_rs::hmac::verify(&key, candidate.as_bytes(), &expected).is_ok();
    if port == 22 {
        check_one(target_plain) || check_one(target_bracketed)
    } else {
        check_one(target_bracketed)
    }
}

fn decode_base64_std(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let chunks = bytes.as_chunks::<4>().0;
    let last_idx = chunks.len().saturating_sub(1);
    let mut out = Vec::with_capacity(chunks.len() * 3);
    for (idx, chunk) in chunks.iter().enumerate() {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let has_pad = chunk[2] == b'=' || chunk[3] == b'=';
        if has_pad && idx != last_idx {
            return None;
        }
        let c = if chunk[2] == b'=' {
            None
        } else {
            Some(val(chunk[2])?)
        };
        let d = if chunk[3] == b'=' {
            None
        } else {
            Some(val(chunk[3])?)
        };
        if c.is_none() && d.is_some() {
            return None;
        }
        out.push((a << 2) | (b >> 4));
        if let Some(cv) = c {
            out.push((b << 4) | (cv >> 2));
            if let Some(dv) = d {
                out.push((cv << 6) | dv);
            }
        }
    }
    Some(out)
}

fn default_user_ssh_known_hosts() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from)?;
    #[cfg(unix)]
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(home.join(".ssh").join("known_hosts"))
}

fn write_atomic_private(path: &Path, data: &[u8]) -> Result<(), std::io::Error> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(".known_hosts.{}.tmp", Uuid::now_v7()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file: File = opts.open(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod base64_tests {
    use super::decode_base64_std;

    #[test]
    fn rejects_mid_stream_padding() {
        assert_eq!(decode_base64_std("YWJj"), Some(b"abc".to_vec()));
        assert_eq!(decode_base64_std("YWI="), Some(b"ab".to_vec()));
        assert!(
            decode_base64_std("YWI=YWJj").is_none(),
            "non-final '=' padding must be rejected"
        );
        assert!(decode_base64_std("YQ==YWJj").is_none());
    }
}
