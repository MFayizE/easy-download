use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::PlatformError;

/// Canonical marker filename next to the executable activating portable mode.
pub const PORTABLE_MARKER_FILE: &str = ".portable";

/// Maximum safe Unix domain socket path byte length before falling back to
/// `/tmp/ed-<uid>-<hash>/daemon.sock` (macOS `sun_path` limit is 104 bytes).
pub const MAX_SAFE_UNIX_SOCKET_PATH_BYTES: usize = 96;

/// Resolved application runtime mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppMode {
    Standard,
    Portable(PathBuf),
}

/// Complete set of resolved application directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    pub mode: AppMode,
    pub root_dir: PathBuf,
    pub db_dir: PathBuf,
    pub config_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub run_dir: PathBuf,
}

impl AppDirs {
    /// Returns `true` when operating in true portable mode.
    pub const fn is_portable(&self) -> bool {
        matches!(self.mode, AppMode::Portable(_))
    }

    /// Path to the primary SQLite database file (`easy-download.db`).
    pub fn db_path(&self) -> PathBuf {
        self.db_dir.join("easy-download.db")
    }

    /// Path to the exclusive single-instance lockfile (`daemon.lock`).
    pub fn lock_path(&self) -> PathBuf {
        self.run_dir.join("daemon.lock")
    }

    /// Path to the per-session 256-bit bearer token file (`daemon.token`).
    pub fn token_path(&self) -> PathBuf {
        self.run_dir.join("daemon.token")
    }
}

/// Resolves standard OS directories vs true portable directories (`<root>/data/...`).
///
/// Activation priority:
/// 1. Explicit `--portable <dir>` override.
/// 2. Presence of `.portable` marker file in the executable's parent directory.
/// 3. Standard OS per-user application directories.
pub fn resolve_app_dirs(
    explicit_portable: Option<&Path>,
    exe_path: Option<&Path>,
) -> Result<AppDirs, PlatformError> {
    if let Some(portable_root) = explicit_portable {
        return Ok(build_portable_dirs(portable_root.to_path_buf()));
    }

    if let Some(exe) = exe_path
        && let Some(exe_dir) = exe.parent()
        && exe_dir.join(PORTABLE_MARKER_FILE).is_file()
    {
        return Ok(build_portable_dirs(exe_dir.to_path_buf()));
    }

    resolve_standard_os_dirs()
}

fn build_portable_dirs(portable_root: PathBuf) -> AppDirs {
    let data_root = portable_root.join("data");
    AppDirs {
        mode: AppMode::Portable(portable_root),
        db_dir: data_root.join("db"),
        config_dir: data_root.join("config"),
        logs_dir: data_root.join("logs"),
        run_dir: data_root.join("run"),
        root_dir: data_root,
    }
}

fn resolve_standard_os_dirs() -> Result<AppDirs, PlatformError> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| {
                PlatformError::InvalidInput("LOCALAPPDATA environment variable is unset".to_owned())
            })?
            .join("easy-download");
        Ok(AppDirs {
            mode: AppMode::Standard,
            db_dir: base.join("db"),
            config_dir: base.join("config"),
            logs_dir: base.join("logs"),
            run_dir: base.join("run"),
            root_dir: base,
        })
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
            PlatformError::InvalidInput("HOME environment variable is unset".to_owned())
        })?;
        let base = home
            .join("Library")
            .join("Application Support")
            .join("easy-download");
        Ok(AppDirs {
            mode: AppMode::Standard,
            db_dir: base.join("db"),
            config_dir: base.join("config"),
            logs_dir: home.join("Library").join("Logs").join("easy-download"),
            run_dir: base.join("run"),
            root_dir: base,
        })
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| {
            PlatformError::InvalidInput("HOME environment variable is unset".to_owned())
        })?;
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("share"))
            .join("easy-download");
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("easy-download");
        let cache_home = std::env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".cache"))
            .join("easy-download");
        let run_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(|p| PathBuf::from(p).join("easy-download"))
            .unwrap_or_else(|| data_home.join("run"));

        Ok(AppDirs {
            mode: AppMode::Standard,
            db_dir: data_home.join("db"),
            config_dir: config_home,
            logs_dir: cache_home.join("logs"),
            run_dir,
            root_dir: data_home,
        })
    }
}

/// Computes the deterministic lowercase 12-hex-char SHA-256 prefix of `bytes`.
pub fn sha256_hex_12(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(12);
    for byte in &digest[..6] {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Computes a safe Unix Domain Socket path obeying the `sun_path` length limit
/// (`<= 96` bytes; falls back deterministically to `/tmp/ed-<uid>-<hash>/daemon.sock`).
pub fn unix_socket_path(run_dir: &Path, uid: u32) -> PathBuf {
    let candidate = run_dir.join("daemon.sock");
    let candidate_len = candidate.to_string_lossy().len();
    if candidate_len <= MAX_SAFE_UNIX_SOCKET_PATH_BYTES {
        return candidate;
    }

    let canonical = std::fs::canonicalize(run_dir).unwrap_or_else(|_| run_dir.to_path_buf());
    let hash = sha256_hex_12(canonical.to_string_lossy().as_bytes());
    PathBuf::from(format!("/tmp/ed-{uid}-{hash}/daemon.sock"))
}

/// Computes the Windows Named Pipe path scoped per OS user SID and runtime mode
/// (`std` vs `port-<sha256_12(canonical_portable_root)>`).
pub fn windows_pipe_name(user_sid: &str, mode: &AppMode) -> String {
    let sid_hash = sha256_hex_12(user_sid.as_bytes());
    let mode_id = match mode {
        AppMode::Standard => "std".to_owned(),
        AppMode::Portable(root) => {
            let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
            // Normalize case on Windows so equivalent paths map to one pipe name.
            let normalized = canonical.to_string_lossy().to_ascii_lowercase();
            format!("port-{}", sha256_hex_12(normalized.as_bytes()))
        }
    };
    format!(r"\\.\pipe\easy-download-{sid_hash}-{mode_id}")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn explicit_portable_flag_isolates_all_dirs_under_data() {
        let dir = TempDir::new().expect("tempdir");
        let resolved = resolve_app_dirs(Some(dir.path()), None).expect("resolve explicit portable");

        assert!(resolved.is_portable());
        assert_eq!(resolved.root_dir, dir.path().join("data"));
        assert_eq!(
            resolved.db_path(),
            dir.path().join("data").join("db").join("easy-download.db")
        );
        assert_eq!(resolved.config_dir, dir.path().join("data").join("config"));
        assert_eq!(resolved.logs_dir, dir.path().join("data").join("logs"));
        assert_eq!(resolved.run_dir, dir.path().join("data").join("run"));
    }

    #[test]
    fn portable_marker_next_to_exe_activates_portable_mode() {
        let dir = TempDir::new().expect("tempdir");
        fs::write(dir.path().join(PORTABLE_MARKER_FILE), b"").expect("write marker");
        let fake_exe = dir.path().join("ezdl-daemon.exe");

        let resolved = resolve_app_dirs(None, Some(&fake_exe)).expect("resolve marker portable");
        assert!(resolved.is_portable());
        assert_eq!(resolved.root_dir, dir.path().join("data"));
    }

    #[test]
    fn standard_mode_activates_when_no_marker_or_override() {
        let dir = TempDir::new().expect("tempdir");
        let fake_exe = dir.path().join("ezdl-daemon.exe");
        let resolved = resolve_app_dirs(None, Some(&fake_exe)).expect("resolve standard");
        assert!(!resolved.is_portable());
    }

    #[test]
    fn unix_socket_path_falls_back_when_exceeding_96_bytes() {
        let short = Path::new("/run/user/1000/easy-download");
        assert_eq!(
            unix_socket_path(short, 1000),
            PathBuf::from("/run/user/1000/easy-download/daemon.sock")
        );

        let long_path = PathBuf::from(format!("/mnt/{}/data/run", "a".repeat(100)));
        let fallback1 = unix_socket_path(&long_path, 1000);
        let fallback2 = unix_socket_path(&long_path, 1000);
        assert_eq!(fallback1, fallback2);
        let s = fallback1.to_string_lossy();
        assert!(s.starts_with("/tmp/ed-1000-"));
        assert!(s.ends_with("/daemon.sock"));
        assert!(s.len() <= MAX_SAFE_UNIX_SOCKET_PATH_BYTES);
    }

    #[test]
    fn windows_pipe_name_separates_standard_and_distinct_portable_roots() {
        let sid = "S-1-5-21-123456-789012-345678-1001";
        let std_pipe = windows_pipe_name(sid, &AppMode::Standard);
        let port_a = windows_pipe_name(sid, &AppMode::Portable(PathBuf::from(r"C:\USB_A\ezdl")));
        let port_b = windows_pipe_name(sid, &AppMode::Portable(PathBuf::from(r"D:\USB_B\ezdl")));

        assert!(std_pipe.starts_with(r"\\.\pipe\easy-download-"));
        assert!(std_pipe.ends_with("-std"));
        assert_ne!(std_pipe, port_a);
        assert_ne!(port_a, port_b);
        assert!(port_a.contains("-port-"));
    }
}
