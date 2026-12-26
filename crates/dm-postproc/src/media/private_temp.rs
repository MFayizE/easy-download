//! A temporary folder for one `yt-dlp` run (`RF-4`).
//!
//! `yt-dlp` unpacks itself before it starts, which fails where `/tmp` is mounted `noexec`, and
//! must not happen where other users can write. Each run gets its own owner-only folder on the
//! data volume. It is removed when the run ends; what a killed daemon leaves is swept at startup.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const PREFIX: &str = "ytdlp-";

/// An owner-only folder that is removed with everything in it when dropped.
#[derive(Debug)]
pub struct PrivateTempDir {
    path: PathBuf,
}

impl PrivateTempDir {
    /// Creates `<data>/tmp/ytdlp-<uuid>`.
    pub fn create(data_dir: &Path) -> io::Result<Self> {
        let parent = std::path::absolute(data_dir.join("tmp"))?;
        std::fs::create_dir_all(&parent)?;
        let path = parent.join(format!("{PREFIX}{}", uuid::Uuid::now_v7()));
        dm_platform::create_private_dir(&path).map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Self { path })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrivateTempDir {
    fn drop(&mut self) {
        remove_folder(&self.path);
    }
}

/// Removes `path` with everything in it, and tries for three seconds. Windows releases the files of
/// a killed process a moment after it is gone.
pub(crate) fn remove_folder(path: &Path) {
    for _ in 0..60 {
        match std::fs::remove_dir_all(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => return,
        }
    }
}

/// Removes the folders of runs that ended without cleaning up. Call it before any run starts.
/// Returns how many were removed.
pub fn sweep_stale(data_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(data_dir.join("tmp")) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            let ours = entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(PREFIX))
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
            // `file_type` does not follow links, so a planted link is left alone.
            ours && entry.file_type().is_ok_and(|t| t.is_dir())
                && std::fs::remove_dir_all(entry.path()).is_ok()
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_private_and_goes_away_with_its_content() {
        let data = tempfile::tempdir().expect("data");
        let dir = PrivateTempDir::create(data.path()).expect("private folder");
        let path = dir.path().to_path_buf();
        assert_eq!(path.parent(), Some(data.path().join("tmp").as_path()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("folder")
                .permissions()
                .mode();
            assert_eq!(mode & 0o7777, 0o700);
        }
        #[cfg(windows)]
        assert!(dm_platform::file_is_owner_only(&path).expect("acl"));

        std::fs::create_dir(path.join("_MEI1")).expect("subfolder");
        std::fs::write(path.join("_MEI1/python.dll"), b"x").expect("file");
        #[cfg(windows)]
        assert!(dm_platform::file_is_owner_only(&path.join("_MEI1/python.dll")).expect("acl"));
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn only_folders_of_dead_runs_are_swept() {
        let data = tempfile::tempdir().expect("data");
        assert_eq!(sweep_stale(data.path()), 0);
        let stale = PrivateTempDir::create(data.path()).expect("private folder");
        std::fs::write(stale.path().join("left"), b"x").expect("file");
        let path = stale.path().to_path_buf();
        std::mem::forget(stale);
        let tmp = data.path().join("tmp");
        std::fs::create_dir(tmp.join("ytdlp-mine")).expect("other folder");
        std::fs::create_dir(tmp.join("other")).expect("other folder");
        let file = tmp.join(format!("ytdlp-{}", uuid::Uuid::now_v7()));
        std::fs::write(&file, b"x").expect("a file is not a folder");

        assert_eq!(sweep_stale(data.path()), 1);

        assert!(!path.exists());
        assert!(tmp.join("ytdlp-mine").is_dir() && tmp.join("other").is_dir() && file.is_file());
    }
}
