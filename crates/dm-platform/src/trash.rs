//! The recycle bin of the system.

use std::path::Path;

use crate::PlatformError;

/// Moves a file or a folder to the recycle bin, from where the user can get it back.
///
/// # Errors
/// [`PlatformError::Unsupported`] when there is none that can take it, for example on a network
/// drive. The file is still there then.
pub fn move_to_trash(path: &Path) -> Result<(), PlatformError> {
    // Also when the target of a link is gone.
    std::fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        crate::windows::move_to_trash(path)
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::move_to_trash(path)
    }
    #[cfg(target_os = "linux")]
    {
        linux::move_to_trash(path)
    }
}

/// What the files in it have together. Links are not followed.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn size_of(path: &Path) -> std::io::Result<u64> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Ok(meta.len());
    }
    std::fs::read_dir(path)?.try_fold(0u64, |sum, entry| {
        Ok(sum.saturating_add(size_of(&entry?.path())?))
    })
}

/// The rules of freedesktop.org, version 1.0.
#[cfg(target_os = "linux")]
mod linux {
    use std::fmt::Write as _;
    use std::io::Write as _;
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
    use std::path::{Path, PathBuf};

    use crate::PlatformError;

    pub(super) fn move_to_trash(path: &Path) -> Result<(), PlatformError> {
        let home = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")));
        into(path, home.as_deref())
    }

    pub(super) fn into(path: &Path, home: Option<&Path>) -> Result<(), PlatformError> {
        let none = |_| PlatformError::Unsupported("recycle bin".to_owned());
        // The folder without links, but not the target of a link that is thrown away itself.
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(PlatformError::InvalidInput("no file name".to_owned()));
        };
        let path = folder.canonicalize()?.join(name);
        let device = std::fs::symlink_metadata(&path)?.dev();
        let is_here = |dir: &Path| std::fs::metadata(dir).is_ok_and(|meta| meta.dev() == device);

        let own = home
            .map(|home| home.join("Trash"))
            .filter(|trash| is_here(trash) || (create(trash).is_ok() && is_here(trash)));
        let (trash, written) = if let Some(trash) = own {
            (trash, path.clone())
        } else {
            // The top folder of the drive. Paths are written relative to it.
            let top = path
                .ancestors()
                .skip(1)
                .take_while(|dir| is_here(dir))
                .last();
            let top = top.ok_or_else(|| PlatformError::Unsupported("recycle bin".to_owned()))?;
            let trash = top.join(format!(".Trash-{}", crate::current_euid()));
            let relative = path.strip_prefix(top).unwrap_or(&path).to_path_buf();
            (trash, relative)
        };
        create(&trash.join("files")).map_err(none)?;
        create(&trash.join("info")).map_err(none)?;

        for number in 1..10_000u32 {
            let mut stored = name.to_owned();
            if number > 1 {
                stored.push(format!(".{number}"));
            }
            let mut info_name = stored.clone();
            info_name.push(".trashinfo");
            let info = trash.join("info").join(info_name);
            // Creating the description is what takes the name.
            let mut file = match std::fs::File::create_new(&info) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(none(error)),
            };
            let text = format!(
                "[Trash Info]\nPath={}\nDeletionDate={}\n",
                encoded(&written),
                crate::unix_common::local_date_time()
            );
            let moved = file
                .write_all(text.as_bytes())
                .map_err(PlatformError::from)
                .and_then(|()| {
                    crate::linux::rename_noreplace(&path, &trash.join("files").join(&stored))
                });
            if let Err(error) = moved {
                let _ = std::fs::remove_file(&info);
                if matches!(error, PlatformError::AlreadyExists) {
                    continue;
                }
                return Err(error);
            }
            return Ok(());
        }
        Err(PlatformError::AlreadyExists)
    }

    fn create(dir: &Path) -> std::io::Result<()> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }

    fn encoded(path: &Path) -> String {
        let mut out = String::new();
        for &byte in path.as_os_str().as_bytes() {
            if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
                out.push(char::from(byte));
            } else {
                let _ = write!(out, "%{byte:02X}");
            }
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn nothing_there_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            move_to_trash(&dir.path().join("none")),
            Err(PlatformError::Io(_))
        ));
        std::fs::write(dir.path().join("a"), "12345").unwrap();
        std::fs::create_dir(dir.path().join("b")).unwrap();
        std::fs::write(dir.path().join("b").join("c"), "123").unwrap();
        assert_eq!(size_of(dir.path()).unwrap(), 8);
    }

    /// Leaves a small file in the bin of the user, so it runs only when it is asked for.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    #[ignore = "puts a file into the recycle bin of the user"]
    fn a_file_and_a_folder_go_to_the_bin() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Downdeck test ü.txt");
        std::fs::write(&file, "test").unwrap();
        move_to_trash(&file).unwrap();
        let folder = dir.path().join("Downdeck test folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("inside.txt"), "test").unwrap();
        move_to_trash(&folder).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn files_of_one_name_can_be_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        for text in ["first", "second"] {
            let file = dir.path().join("a b.txt");
            std::fs::write(&file, text).unwrap();
            linux::into(&file, Some(&home)).unwrap();
            assert!(!file.exists());
        }
        let trash = home.join("Trash");
        let read = |name: &str| std::fs::read_to_string(trash.join(name)).unwrap();
        assert_eq!(read("files/a b.txt"), "first");
        assert_eq!(read("files/a b.txt.2"), "second");
        let info = read("info/a b.txt.2.trashinfo");
        assert!(info.starts_with("[Trash Info]\nPath=/"), "{info}");
        assert!(info.contains("/a%20b.txt\nDeletionDate=20"), "{info}");
    }
}
