use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::PlatformError;

/// Canonical marker filename next to the executable activating portable mode.
pub const PORTABLE_MARKER_FILE: &str = ".portable";

/// Name of the data folder under `%LOCALAPPDATA%` on Windows.
///
/// Not `downdeck`: the installer puts the programs into `%LOCALAPPDATA%\Downdeck`, and Windows
/// ignores the case of names, so programs and data would share one folder.
pub const WINDOWS_DATA_DIR_NAME: &str = "downdeck-data";

/// Maximum safe Unix domain socket path byte length before falling back to
/// `/tmp/dd-<uid>-<hash>/daemon.sock` (macOS `sun_path` limit is 104 bytes).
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

    /// Path to the primary SQLite database file (`downdeck.db`).
    pub fn db_path(&self) -> PathBuf {
        self.db_dir.join("downdeck.db")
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

/// Environment variable that activates portable mode (read by `downdeck`, `downdeck-daemon`, and the
/// desktop shell through [`resolve_app_dirs`], so all three always agree).
///
/// Value semantics: empty / `0` / `false` / `no` / `off` (ASCII case-insensitive) = ignored;
/// `1` / `true` / `yes` / `on` = portable rooted at the executable's directory; any other value
/// is taken as the portable root directory (same meaning as `--portable <dir>`).
pub const PORTABLE_ENV_VAR: &str = "DOWNDECK_PORTABLE";

/// Resolves standard OS directories vs true portable directories (`<root>/data/...`).
///
/// Activation priority:
/// 1. Explicit `--portable <dir>` override.
/// 2. `DOWNDECK_PORTABLE` environment variable (see [`PORTABLE_ENV_VAR`]).
/// 3. Presence of `.portable` marker file in the executable's parent directory.
/// 4. Standard OS per-user application directories.
pub fn resolve_app_dirs(
    explicit_portable: Option<&Path>,
    exe_path: Option<&Path>,
) -> Result<AppDirs, PlatformError> {
    resolve_app_dirs_with_env(
        explicit_portable,
        exe_path,
        std::env::var_os(PORTABLE_ENV_VAR).as_deref(),
    )
}

/// Pure (environment-injected) form of [`resolve_app_dirs`] for deterministic testing.
pub fn resolve_app_dirs_with_env(
    explicit_portable: Option<&Path>,
    exe_path: Option<&Path>,
    env_portable: Option<&OsStr>,
) -> Result<AppDirs, PlatformError> {
    if let Some(portable_root) = explicit_portable {
        return Ok(build_portable_dirs(portable_root.to_path_buf()));
    }

    let exe_dir = exe_path.and_then(Path::parent);

    if let Some(root) = env_portable.and_then(|v| portable_root_from_env(v, exe_dir)) {
        return Ok(build_portable_dirs(root));
    }

    if let Some(exe_dir) = exe_dir
        && exe_dir.join(PORTABLE_MARKER_FILE).is_file()
    {
        return Ok(build_portable_dirs(exe_dir.to_path_buf()));
    }

    resolve_standard_os_dirs()
}

fn portable_root_from_env(value: &OsStr, exe_dir: Option<&Path>) -> Option<PathBuf> {
    let text = value.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lowered = trimmed.to_ascii_lowercase();
    match lowered.as_str() {
        "0" | "false" | "no" | "off" => None,
        "1" | "true" | "yes" | "on" => exe_dir.map(Path::to_path_buf),
        _ => Some(PathBuf::from(trimmed)),
    }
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
            .join(WINDOWS_DATA_DIR_NAME);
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
            .join("downdeck");
        Ok(AppDirs {
            mode: AppMode::Standard,
            db_dir: base.join("db"),
            config_dir: base.join("config"),
            logs_dir: home.join("Library").join("Logs").join("downdeck"),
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
            .map_or_else(|| home.join(".local").join("share"), PathBuf::from)
            .join("downdeck");
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map_or_else(|| home.join(".config"), PathBuf::from)
            .join("downdeck");
        let cache_home = std::env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map_or_else(|| home.join(".cache"), PathBuf::from)
            .join("downdeck");
        let run_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map_or_else(
                || data_home.join("run"),
                |p| PathBuf::from(p).join("downdeck"),
            );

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

/// The folder that browsers save to: "Downloads" of the current user, also when the user has moved
/// it. `None` when there is no such folder, for example for a service account.
#[must_use]
pub fn user_downloads_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let dir = crate::windows::known_downloads_dir();
    #[cfg(target_os = "macos")]
    let dir = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Downloads"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let dir = std::env::var_os("HOME").map(|home| {
        let home = PathBuf::from(home);
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map_or_else(|| home.join(".config"), PathBuf::from);
        std::fs::read_to_string(config.join("user-dirs.dirs"))
            .ok()
            .and_then(|text| xdg_download_dir(&text, &home))
            .unwrap_or_else(|| home.join("Downloads"))
    });
    dir.filter(|dir| dir.is_absolute() && dir.is_dir())
}

/// Reads `XDG_DOWNLOAD_DIR="$HOME/…"` from `user-dirs.dirs`.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn xdg_download_dir(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?
        .trim()
        .trim_matches('"');
    let dir = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    // Set to the home folder itself, it means that there is no such folder.
    (!value.is_empty() && dir != home).then_some(dir)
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
/// (`<= 96` bytes; falls back deterministically to `/tmp/dd-<uid>-<hash>/daemon.sock`).
pub fn unix_socket_path(run_dir: &Path, uid: u32) -> PathBuf {
    let candidate = run_dir.join("daemon.sock");
    let candidate_len = candidate.to_string_lossy().len();
    if candidate_len <= MAX_SAFE_UNIX_SOCKET_PATH_BYTES {
        return candidate;
    }

    let canonical = std::fs::canonicalize(run_dir).unwrap_or_else(|_| run_dir.to_path_buf());
    let hash = sha256_hex_12(canonical.to_string_lossy().as_bytes());
    PathBuf::from(format!("/tmp/dd-{uid}-{hash}/daemon.sock"))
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
    format!(r"\\.\pipe\downdeck-{sid_hash}-{mode_id}")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn the_downloads_folder_of_linux_is_read_from_its_file() {
        let home = Path::new("/home/me");
        let read = |text: &str| xdg_download_dir(text, home);
        assert_eq!(
            read("# x\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOWNLOAD_DIR=\"$HOME/Laden\"\n"),
            Some(home.join("Laden"))
        );
        assert_eq!(
            read("XDG_DOWNLOAD_DIR=\"/data/dl\""),
            Some(PathBuf::from("/data/dl"))
        );
        assert_eq!(read("XDG_DOWNLOAD_DIR=\"$HOME/\""), None);
        assert_eq!(read("XDG_DESKTOP_DIR=\"$HOME/Desktop\""), None);
    }

    #[test]
    fn the_downloads_folder_exists() {
        if let Some(dir) = user_downloads_dir() {
            assert!(dir.is_absolute() && dir.is_dir(), "{dir:?}");
        }
    }

    #[test]
    fn explicit_portable_flag_isolates_all_dirs_under_data() {
        let dir = TempDir::new().expect("tempdir");
        let resolved = resolve_app_dirs(Some(dir.path()), None).expect("resolve explicit portable");

        assert!(resolved.is_portable());
        assert_eq!(resolved.root_dir, dir.path().join("data"));
        assert_eq!(
            resolved.db_path(),
            dir.path().join("data").join("db").join("downdeck.db")
        );
        assert_eq!(resolved.config_dir, dir.path().join("data").join("config"));
        assert_eq!(resolved.logs_dir, dir.path().join("data").join("logs"));
        assert_eq!(resolved.run_dir, dir.path().join("data").join("run"));
    }

    #[test]
    fn env_var_semantics_match_documented_contract() {
        let dir = TempDir::new().expect("tempdir");
        let fake_exe = dir.path().join("downdeck.exe");
        let exe = Some(fake_exe.as_path());

        // Explicit directory value.
        let target = dir.path().join("usb");
        let r = resolve_app_dirs_with_env(None, exe, Some(target.as_os_str())).expect("env dir");
        assert_eq!(r.mode, AppMode::Portable(target));

        // Truthy flag -> executable directory.
        for v in ["1", "true", "YES", "On"] {
            let r = resolve_app_dirs_with_env(None, exe, Some(OsStr::new(v))).expect("truthy");
            assert_eq!(
                r.mode,
                AppMode::Portable(dir.path().to_path_buf()),
                "value {v}"
            );
        }

        // Falsy / empty values are ignored (fall through to standard mode here).
        for v in ["", "  ", "0", "false", "No", "OFF"] {
            let r = resolve_app_dirs_with_env(None, exe, Some(OsStr::new(v))).expect("falsy");
            assert!(
                !r.is_portable(),
                "value {v:?} must not activate portable mode"
            );
        }
    }

    #[test]
    fn explicit_flag_beats_env_and_env_beats_marker() {
        let dir = TempDir::new().expect("tempdir");
        let marker_dir = dir.path().join("exe");
        fs::create_dir_all(&marker_dir).expect("mkdir");
        fs::write(marker_dir.join(PORTABLE_MARKER_FILE), b"").expect("marker");
        let exe = marker_dir.join("downdeck.exe");

        let env_root = dir.path().join("env-root");
        let flag_root = dir.path().join("flag-root");

        let r = resolve_app_dirs_with_env(Some(&flag_root), Some(&exe), Some(env_root.as_os_str()))
            .expect("flag wins");
        assert_eq!(r.mode, AppMode::Portable(flag_root));

        let r = resolve_app_dirs_with_env(None, Some(&exe), Some(env_root.as_os_str()))
            .expect("env wins over marker");
        assert_eq!(r.mode, AppMode::Portable(env_root));

        let r = resolve_app_dirs_with_env(None, Some(&exe), None).expect("marker");
        assert_eq!(r.mode, AppMode::Portable(marker_dir));
    }

    #[test]
    fn portable_marker_next_to_exe_activates_portable_mode() {
        let dir = TempDir::new().expect("tempdir");
        fs::write(dir.path().join(PORTABLE_MARKER_FILE), b"").expect("write marker");
        let fake_exe = dir.path().join("downdeck-daemon.exe");

        let resolved = resolve_app_dirs(None, Some(&fake_exe)).expect("resolve marker portable");
        assert!(resolved.is_portable());
        assert_eq!(resolved.root_dir, dir.path().join("data"));
    }

    #[test]
    fn standard_mode_activates_when_no_marker_or_override() {
        let dir = TempDir::new().expect("tempdir");
        let fake_exe = dir.path().join("downdeck-daemon.exe");
        let resolved = resolve_app_dirs(None, Some(&fake_exe)).expect("resolve standard");
        assert!(!resolved.is_portable());
        let expected = if cfg!(windows) {
            "downdeck-data"
        } else {
            "downdeck"
        };
        assert_eq!(resolved.root_dir.file_name(), Some(OsStr::new(expected)));
    }

    /// `a` is `b` or lies inside it, for a file system that ignores case.
    #[cfg(windows)]
    fn is_same_or_inside(a: &Path, b: &Path) -> bool {
        let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        lower(a).starts_with(lower(b))
    }

    #[cfg(windows)]
    #[test]
    fn windows_data_is_apart_from_the_programs_and_the_web_view() {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA"));
        let dirs = resolve_app_dirs_with_env(None, None, None).expect("resolve standard");
        assert_eq!(dirs.root_dir, local.join("downdeck-data"));

        // The programs (NSIS installer), and the WebView2 profile, which the uninstaller can delete.
        for other in ["Downdeck", "io.github.mfayize.downdeck"] {
            let other = local.join(other);
            assert!(!is_same_or_inside(&dirs.root_dir, &other), "{other:?}");
            assert!(!is_same_or_inside(&other, &dirs.root_dir), "{other:?}");
        }
        // The check sees the former collision.
        assert!(is_same_or_inside(
            &local.join("downdeck"),
            &local.join("Downdeck")
        ));

        for dir in [
            &dirs.db_dir,
            &dirs.config_dir,
            &dirs.logs_dir,
            &dirs.run_dir,
        ] {
            assert!(dir.starts_with(&dirs.root_dir), "{dir:?}");
        }
    }

    #[test]
    fn unix_socket_path_falls_back_when_exceeding_96_bytes() {
        let short = Path::new("/run/user/1000/downdeck");
        assert_eq!(
            unix_socket_path(short, 1000),
            PathBuf::from("/run/user/1000/downdeck/daemon.sock")
        );

        let long_path = PathBuf::from(format!("/mnt/{}/data/run", "a".repeat(100)));
        let fallback1 = unix_socket_path(&long_path, 1000);
        let fallback2 = unix_socket_path(&long_path, 1000);
        assert_eq!(fallback1, fallback2);
        let s = fallback1.to_string_lossy();
        assert!(s.starts_with("/tmp/dd-1000-"));
        assert!(s.ends_with("/daemon.sock"));
        assert!(s.len() <= MAX_SAFE_UNIX_SOCKET_PATH_BYTES);
    }

    #[test]
    fn windows_pipe_name_separates_standard_and_distinct_portable_roots() {
        let sid = "S-1-5-21-123456-789012-345678-1001";
        let std_pipe = windows_pipe_name(sid, &AppMode::Standard);
        let port_a =
            windows_pipe_name(sid, &AppMode::Portable(PathBuf::from(r"C:\USB_A\downdeck")));
        let port_b =
            windows_pipe_name(sid, &AppMode::Portable(PathBuf::from(r"D:\USB_B\downdeck")));

        assert!(std_pipe.starts_with(r"\\.\pipe\downdeck-"));
        assert!(std_pipe.ends_with("-std"));
        assert_ne!(std_pipe, port_a);
        assert_ne!(port_a, port_b);
        assert!(port_a.contains("-port-"));
    }
}
