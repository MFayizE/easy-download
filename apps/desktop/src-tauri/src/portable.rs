//! Portable-mode detection shared with the daemon and CLI.
//!
//! The desktop shell must never disagree with `downdeck-daemon` / `downdeck` about portable vs standard
//! mode, so resolution is delegated to [`dm_platform::resolve_app_dirs_with_env`]:
//! `--portable <dir>` > `DOWNDECK_PORTABLE` > `.portable` marker next to the executable > OS dirs.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use dm_platform::{AppDirs, AppMode, PlatformError, resolve_app_dirs_with_env};

/// Extracts `--portable <dir>` / `--portable=<dir>` from `args` (`args[0]` is the executable).
pub fn parse_portable_arg<I, S>(args: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut it = args.into_iter().map(Into::into).skip(1);
    while let Some(arg) = it.next() {
        if arg == "--portable" {
            return it.next().filter(|v| !v.is_empty()).map(PathBuf::from);
        }
        if let Some(value) = arg.to_string_lossy().strip_prefix("--portable=")
            && !value.is_empty()
        {
            return Some(PathBuf::from(value));
        }
    }
    None
}

fn absolutize(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Resolves the application directories exactly like the daemon would, with a relative portable
/// root converted to an absolute one so the shell, the spawned daemon, and Tauri agree.
pub fn resolve_dirs<I, S>(
    args: I,
    exe: Option<&Path>,
    env_portable: Option<&OsStr>,
) -> Result<AppDirs, PlatformError>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let explicit = parse_portable_arg(args).map(|p| absolutize(&p));
    let dirs = resolve_app_dirs_with_env(explicit.as_deref(), exe, env_portable)?;
    if let AppMode::Portable(root) = &dirs.mode
        && root.is_relative()
    {
        return resolve_app_dirs_with_env(Some(&absolutize(root)), exe, None);
    }
    Ok(dirs)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use dm_platform::{PORTABLE_MARKER_FILE, resolve_app_dirs_with_env};
    use tempfile::TempDir;

    use super::*;

    fn argv(parts: &[&str]) -> Vec<OsString> {
        parts.iter().map(OsString::from).collect()
    }

    #[test]
    fn marker_name_is_the_dotted_dm_platform_constant() {
        // Regression: the desktop shell once looked for `portable` (no dot) while the daemon and
        // CLI look for `.portable`.
        assert_eq!(PORTABLE_MARKER_FILE, ".portable");
    }

    #[test]
    fn parses_both_flag_forms_and_ignores_argv0() {
        assert_eq!(
            parse_portable_arg(argv(&["downdeck-desktop", "--portable", "D:/usb"])),
            Some(PathBuf::from("D:/usb"))
        );
        assert_eq!(
            parse_portable_arg(argv(&["downdeck-desktop", "--portable=D:/usb2"])),
            Some(PathBuf::from("D:/usb2"))
        );
        assert_eq!(
            parse_portable_arg(argv(&["--portable", "ignored-argv0"])),
            None
        );
        assert_eq!(
            parse_portable_arg(argv(&["downdeck-desktop", "--portable"])),
            None
        );
        assert_eq!(
            parse_portable_arg(argv(&["downdeck-desktop", "--portable="])),
            None
        );
        assert_eq!(
            parse_portable_arg(argv(&["downdeck-desktop", "https://x.test/f"])),
            None
        );
    }

    #[test]
    fn dotted_marker_next_to_exe_matches_dm_platform() {
        let dir = TempDir::new().expect("tempdir");
        let exe = dir.path().join("downdeck-desktop.exe");
        fs::write(dir.path().join(".portable"), b"").expect("marker");

        let ours = resolve_dirs(argv(&["downdeck-desktop"]), Some(&exe), None).expect("ours");
        let theirs = resolve_app_dirs_with_env(None, Some(&exe), None).expect("dm-platform");
        assert_eq!(ours, theirs);
        assert_eq!(ours.mode, AppMode::Portable(dir.path().to_path_buf()));
        assert_eq!(ours.root_dir, dir.path().join("data"));
    }

    /// The installer uses `productName` for the folder of the programs, and Tauri uses `identifier`
    /// for the `WebView2` profile. A new name in `tauri.conf.json` must not bring data and programs
    /// together again.
    #[cfg(windows)]
    #[test]
    fn data_folder_is_none_of_the_folders_that_tauri_names() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        let dirs = resolve_dirs(argv(&["downdeck-desktop"]), None, None).expect("standard");
        assert!(!dirs.is_portable());
        let local = dirs.root_dir.parent().expect("LOCALAPPDATA");
        let ours = dirs.root_dir.file_name().expect("name").to_string_lossy();
        for key in ["productName", "identifier"] {
            let theirs = conf[key].as_str().expect(key);
            assert!(!ours.eq_ignore_ascii_case(theirs), "{key} {theirs}");
        }
        assert_eq!(
            crate::ui_state::file_path(&dirs, &local.join("io.github.mfayize.downdeck")),
            dirs.root_dir.join("ui-state.json")
        );
    }

    #[test]
    fn undotted_marker_is_not_a_portable_marker() {
        let dir = TempDir::new().expect("tempdir");
        let exe = dir.path().join("downdeck-desktop.exe");
        fs::write(dir.path().join("portable"), b"").expect("wrong marker");
        let ours = resolve_dirs(argv(&["downdeck-desktop"]), Some(&exe), None).expect("ours");
        assert!(!ours.is_portable());
    }

    #[test]
    fn explicit_flag_matches_dm_platform_and_beats_env_and_marker() {
        let dir = TempDir::new().expect("tempdir");
        let exe = dir.path().join("downdeck-desktop.exe");
        fs::write(dir.path().join(".portable"), b"").expect("marker");
        let flag_root = dir.path().join("flag");
        let env_root = dir.path().join("env");

        let ours = resolve_dirs(
            argv(&[
                "downdeck-desktop",
                "--portable",
                flag_root.to_str().expect("utf8"),
            ]),
            Some(&exe),
            Some(env_root.as_os_str()),
        )
        .expect("ours");
        let theirs =
            resolve_app_dirs_with_env(Some(&flag_root), Some(&exe), Some(env_root.as_os_str()))
                .expect("dm-platform");
        assert_eq!(ours, theirs);
        assert_eq!(ours.mode, AppMode::Portable(flag_root));
    }

    #[test]
    fn env_var_matches_dm_platform_for_path_and_flag_values() {
        let dir = TempDir::new().expect("tempdir");
        let exe = dir.path().join("downdeck-desktop.exe");

        let env_root = dir.path().join("env");
        let ours = resolve_dirs(
            argv(&["downdeck-desktop"]),
            Some(&exe),
            Some(env_root.as_os_str()),
        )
        .expect("ours");
        let theirs = resolve_app_dirs_with_env(None, Some(&exe), Some(env_root.as_os_str()))
            .expect("dm-platform");
        assert_eq!(ours, theirs);

        let ours = resolve_dirs(
            argv(&["downdeck-desktop"]),
            Some(&exe),
            Some(OsStr::new("1")),
        )
        .expect("ours");
        assert_eq!(ours.mode, AppMode::Portable(dir.path().to_path_buf()));

        let ours = resolve_dirs(
            argv(&["downdeck-desktop"]),
            Some(&exe),
            Some(OsStr::new("0")),
        )
        .expect("ours");
        assert!(!ours.is_portable());
    }

    #[test]
    fn relative_portable_root_is_made_absolute() {
        let exe = std::env::temp_dir().join("downdeck-desktop.exe");
        let dirs = resolve_dirs(
            argv(&["downdeck-desktop", "--portable", "relative-root"]),
            Some(&exe),
            None,
        )
        .expect("resolve");
        match dirs.mode {
            AppMode::Portable(root) => assert!(root.is_absolute(), "{root:?}"),
            AppMode::Standard => panic!("expected portable mode"),
        }
        assert!(dirs.root_dir.is_absolute());
    }
}
