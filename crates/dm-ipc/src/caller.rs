//! Per-request caller context shared between the IPC transport and the daemon services.
//!
//! The local IPC stack never sets a context (callers are the OS-authenticated local user). The
//! Phase 6 remote stack runs every handler inside [`scope`] so services can apply the
//! `--remote-dest-root` jail (P6) and force `allow_private_network = false` for remote callers
//! without changing the [`crate::DaemonService`] method signatures.

use std::future::Future;
use std::path::{Component, Path, PathBuf};

use axum::http::StatusCode;
use dm_protocol::ErrorCode;
use serde_json::json;

use crate::server::ApiError;

/// Context attached to every request that arrived over the authenticated remote listener.
#[derive(Debug, Clone)]
pub struct RemoteCaller {
    /// Canonical destination root every remote path must stay inside.
    pub dest_root: PathBuf,
}

tokio::task_local! {
    static CALLER: Option<RemoteCaller>;
}

/// Runs `fut` with `caller` visible to [`current`].
pub async fn scope<F: Future>(caller: RemoteCaller, fut: F) -> F::Output {
    CALLER.scope(Some(caller), fut).await
}

/// The remote caller context of the current request, `None` for local IPC callers.
#[must_use]
pub fn current() -> Option<RemoteCaller> {
    CALLER.try_with(Clone::clone).ok().flatten()
}

/// `true` when the current request arrived over the remote listener.
#[must_use]
pub fn is_remote() -> bool {
    current().is_some()
}

/// Builds the uniform jail rejection (`400`, `InvalidUrl` class, reason `DEST_OUTSIDE_ROOT`).
#[must_use]
pub fn outside_root_error() -> ApiError {
    let mut err = ApiError::new(
        StatusCode::BAD_REQUEST,
        ErrorCode::InvalidUrl,
        "DEST_OUTSIDE_ROOT: path must stay inside the configured remote destination root",
        false,
    );
    err.envelope = err
        .envelope
        .with_details(json!({ "reason": "DEST_OUTSIDE_ROOT" }));
    err
}

/// `403` for something only local callers may ask for.
#[must_use]
pub fn local_only_error(message: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        ErrorCode::Unauthorized,
        message,
        false,
    )
}

/// Remote callers may only name a plain file for a tool that writes it itself: no separators,
/// drive or stream `:`, traversal, or the `%`, `$` and `~` that `yt-dlp -o` expands. Local callers
/// are not restricted.
pub fn check_remote_file_name(name: Option<&str>) -> Result<(), ApiError> {
    let Some(name) = name.filter(|_| is_remote()) else {
        return Ok(());
    };
    if is_plain_file_name(name) {
        Ok(())
    } else {
        Err(outside_root_error())
    }
}

fn is_plain_file_name(name: &str) -> bool {
    !name.trim_end_matches([' ', '.']).is_empty()
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ':' | '%' | '$' | '~') || c.is_control())
}

/// Resolves `candidate` against `root` and proves it stays inside the canonical `root`.
///
/// * relative paths are joined onto the root; `..` components are refused outright;
/// * the deepest existing ancestor is `canonicalize`d (resolving symlinks / junctions), so a
///   link escaping the root is detected even when the final path does not exist yet;
/// * a dangling link on the path fails closed.
///
/// Returns the resolved absolute path (not necessarily existing).
pub fn confine_to_root(candidate: &Path, root: &Path) -> Result<PathBuf, ApiError> {
    let root_c = std::fs::canonicalize(root).map_err(|_| outside_root_error())?;
    let abs = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root_c.join(candidate)
    };
    if abs.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(outside_root_error());
    }
    // Windows: a `:` inside any normal component is an NTFS alternate data stream (or device)
    // name, even when its base file already exists. Unix keeps `:` legal on existing names.
    #[cfg(windows)]
    if abs
        .components()
        .any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().contains(':')))
    {
        return Err(outside_root_error());
    }
    let mut existing = abs.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while std::fs::symlink_metadata(&existing).is_err() {
        let Some(name) = existing.file_name().map(std::ffi::OsStr::to_os_string) else {
            return Err(outside_root_error());
        };
        // The not-yet-existing tail is attacker-controlled text: refuse NUL, control characters and
        // `:` (a Windows NTFS alternate data stream `name:stream` or a drive/device prefix would
        // otherwise escape the textual `starts_with` proof).
        if !tail_component_is_safe(&name) {
            return Err(outside_root_error());
        }
        tail.push(name);
        if !existing.pop() {
            return Err(outside_root_error());
        }
    }
    let mut resolved = std::fs::canonicalize(&existing).map_err(|_| outside_root_error())?;
    for part in tail.iter().rev() {
        resolved.push(part);
    }
    if resolved.starts_with(&root_c) {
        Ok(resolved)
    } else {
        Err(outside_root_error())
    }
}

/// A not-yet-existing path component must be plain text: no NUL, no control characters, no `:`.
fn tail_component_is_safe(name: &std::ffi::OsStr) -> bool {
    let text = name.to_string_lossy();
    !text
        .chars()
        .any(|c| c == '\0' || c == ':' || c.is_control())
}

/// Applies the remote jail to an optional destination string.
///
/// * local callers: returned unchanged (`None` stays `None`);
/// * remote callers: `None` resolves to the root itself, `Some(p)` must be confined.
pub fn jail_optional_dir(dir: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(caller) = current() else {
        return Ok(dir.map(ToOwned::to_owned));
    };
    let resolved = match dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(d) => confine_to_root(Path::new(d), &caller.dest_root)?,
        None => confine_to_root(&caller.dest_root, &caller.dest_root)?,
    };
    Ok(Some(resolved.to_string_lossy().into_owned()))
}

/// Applies the remote jail to a required path (rule `target_dir`, relink `new_path`, …).
pub fn jail_required_path(path: &str) -> Result<String, ApiError> {
    let Some(caller) = current() else {
        return Ok(path.to_owned());
    };
    Ok(confine_to_root(Path::new(path), &caller.dest_root)?
        .to_string_lossy()
        .into_owned())
}

/// Applies the remote jail to a path taken from a download row. A relative one was used against
/// the daemon's working directory, not the root, so it is checked there too.
pub fn jail_stored_path(path: &Path) -> Result<(), ApiError> {
    let Some(caller) = current() else {
        return Ok(());
    };
    let abs = std::path::absolute(path).map_err(|_| outside_root_error())?;
    confine_to_root(&abs, &caller.dest_root).map(|_| ())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn root() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("downloads/sub")).unwrap();
        d
    }

    #[test]
    fn relative_and_nested_paths_resolve_inside_the_root() {
        let d = root();
        let r = d.path().join("downloads");
        let ok = confine_to_root(Path::new("sub/new/file"), &r).unwrap();
        assert!(ok.starts_with(std::fs::canonicalize(&r).unwrap()));
        assert!(confine_to_root(&r, &r).is_ok());
        assert!(confine_to_root(&r.join("sub"), &r).is_ok());
    }

    #[test]
    fn parent_dir_and_foreign_absolute_paths_are_refused() {
        let d = root();
        let r = d.path().join("downloads");
        assert!(confine_to_root(Path::new("../x"), &r).is_err());
        assert!(confine_to_root(Path::new("sub/../../x"), &r).is_err());
        assert!(confine_to_root(d.path(), &r).is_err());
        assert!(confine_to_root(&d.path().join("downloads-evil"), &r).is_err());
    }

    #[test]
    fn remote_file_names_are_plain_names() {
        for ok in ["clip.mp4", "my video (1).mkv", ".hidden", "a..b"] {
            assert!(is_plain_file_name(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "..",
            ".. ",
            "../x",
            "..\\x",
            "/etc/cron.d/x",
            "C:\\x",
            "x:ads",
            "%(title)s",
            "$HOME",
            "~",
            "a\u{0}b",
            "a\nb",
        ] {
            assert!(!is_plain_file_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn colon_nul_and_control_chars_in_a_new_tail_are_refused() {
        let d = root();
        let r = d.path().join("downloads");
        // `sub:ads` would be an NTFS alternate data stream on Windows.
        for bad in [
            "sub/new:ads",
            "new:ads",
            "sub/a:b/c",
            "x\u{1}y",
            "sub/ta\u{7f}il",
            "sub/nl\nx",
        ] {
            assert!(
                confine_to_root(Path::new(bad), &r).is_err(),
                "tail {bad:?} must be refused"
            );
        }
        let nul = std::path::PathBuf::from(std::ffi::OsString::from("sub/a\0b"));
        assert!(confine_to_root(&nul, &r).is_err());
        // Ordinary new names (spaces, dots, unicode) stay allowed.
        for ok in ["sub/new dir/file.tar.gz", "sub/ünï.bin"] {
            assert!(confine_to_root(Path::new(ok), &r).is_ok(), "{ok:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_refused_even_for_not_yet_existing_targets() {
        let d = root();
        let r = d.path().join("downloads");
        let outside = d.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, r.join("link")).unwrap();
        assert!(confine_to_root(&r.join("link"), &r).is_err());
        assert!(confine_to_root(&r.join("link/new/file"), &r).is_err());
        std::os::unix::fs::symlink(d.path().join("missing-target"), r.join("dangling")).unwrap();
        assert!(confine_to_root(&r.join("dangling/x"), &r).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn directory_junction_escape_is_refused() {
        let d = root();
        let r = d.path().join("downloads");
        let outside = d.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let link = r.join("link");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        if !status.status.success() {
            return; // junction creation unavailable on this host
        }
        assert!(confine_to_root(&link, &r).is_err());
        assert!(confine_to_root(&link.join("new"), &r).is_err());
    }

    #[tokio::test]
    async fn context_is_visible_only_inside_scope() {
        assert!(current().is_none());
        let d = root();
        let r = d.path().join("downloads");
        scope(
            RemoteCaller {
                dest_root: r.clone(),
            },
            async {
                assert!(is_remote());
                assert!(jail_optional_dir(Some("sub")).unwrap().is_some());
                assert!(jail_optional_dir(Some("../etc")).is_err());
                // omitted dir resolves to the root itself
                let none = jail_optional_dir(None).unwrap().unwrap();
                assert!(Path::new(&none).starts_with(std::fs::canonicalize(&r).unwrap()));
                assert!(jail_stored_path(d.path()).is_err());
            },
        )
        .await;
        assert!(current().is_none());
        assert_eq!(
            jail_optional_dir(Some("/anywhere")).unwrap().as_deref(),
            Some("/anywhere")
        );
        assert!(jail_stored_path(Path::new("/anywhere")).is_ok());
    }
}
