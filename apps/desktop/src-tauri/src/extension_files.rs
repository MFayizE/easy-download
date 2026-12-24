//! The browser extension that the application carries, for browsers that have no listing in a store.
//! Browsers load it from a folder, so it is written into the data folder and kept up to date there.

use std::io;
use std::path::{Path, PathBuf};

use dm_native_host::register::{self, RegistrationMode};

include!(concat!(env!("OUT_DIR"), "/extension_files.rs"));

/// The user sees this name when they drag the folder into the browser.
const FOLDER_NAME: &str = "Downdeck extension";

/// Whether this build carries the extension.
#[must_use]
pub fn is_available() -> bool {
    !EXTENSION_FILES.is_empty()
}

/// The folder has a parent of its own, so that a file manager shows nothing else beside it.
#[must_use]
pub fn folder(mode: &RegistrationMode, home: &Path) -> PathBuf {
    let host_dir = match mode {
        RegistrationMode::Standard => register::standard_host_dir(home),
        RegistrationMode::Portable(root) => root.join("data").join("native-host"),
    };
    host_dir
        .with_file_name("browser-extension")
        .join(FOLDER_NAME)
}

/// Writes the extension into `folder`.
pub fn put(folder: &Path) -> io::Result<()> {
    put_files(EXTENSION_FILES, folder)
}

/// Brings the folder to the version of the application, when the user has set it up before.
pub fn update(folder: &Path) -> io::Result<()> {
    if is_available() && folder.join("manifest.json").is_file() {
        put(folder)
    } else {
        Ok(())
    }
}

fn put_files(files: &[(&str, &[u8])], folder: &Path) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    // The manifest goes last, because a browser that starts meanwhile reads it first.
    let (manifest, others): (Vec<_>, Vec<_>) =
        files.iter().partition(|(name, _)| *name == "manifest.json");
    for (name, content) in others.into_iter().chain(manifest) {
        let path = folder.join(name);
        if std::fs::read(&path).is_ok_and(|old| old == *content) {
            continue;
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, content)?;
    }
    remove_others(files, folder, folder)
}

/// Removes files of an earlier version.
fn remove_others(files: &[(&str, &[u8])], root: &Path, dir: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            remove_others(files, root, &path)?;
            // Only succeeds when nothing is left in it.
            let _ = std::fs::remove_dir(&path);
        } else if !files.iter().any(|(name, _)| root.join(name) == path) {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_replaces_and_removes_files() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let folder = tmp.path().join("browser-extension").join(FOLDER_NAME);
        put_files(
            &[
                ("manifest.json", b"1"),
                ("chunks/a.js", b"a"),
                ("b.js", b"b"),
            ],
            &folder,
        )
        .expect("first version");
        put_files(&[("manifest.json", b"2"), ("b.js", b"b")], &folder).expect("second version");
        assert_eq!(
            std::fs::read(folder.join("manifest.json")).expect("manifest"),
            b"2"
        );
        assert!(folder.join("b.js").is_file());
        assert!(!folder.join("chunks").exists());
    }

    #[test]
    fn nothing_is_written_before_the_user_asks_for_it() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let folder = folder(
            &RegistrationMode::Portable(tmp.path().to_path_buf()),
            Path::new("unused"),
        );
        assert!(folder.starts_with(tmp.path().join("data")));
        update(&folder).expect("nothing to do");
        assert!(!folder.exists());
    }

    /// The host would refuse an extension with another key.
    #[test]
    fn the_carried_extension_has_the_manual_key() {
        let Some((_, manifest)) = EXTENSION_FILES.iter().find(|(n, _)| *n == "manifest.json")
        else {
            return;
        };
        let manifest: serde_json::Value = serde_json::from_slice(manifest).expect("json");
        let key = include_str!("../../../extension/manual/manual-public-key.txt").trim();
        assert_eq!(manifest["key"], key);
    }
}
