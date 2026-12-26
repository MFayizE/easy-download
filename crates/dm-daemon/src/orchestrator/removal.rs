//! Deleting the files of a download: for good, or into the recycle bin of the system.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dm_core::traits::MetadataStore as _;
use dm_ipc::{ApiError, FileRemoval};
use dm_platform::PlatformError;
use dm_protocol::ErrorCode;
use http::StatusCode;
use tracing::warn;

use super::{DeletableFiles, DownloadManager, db_to_api_error};

/// Settings key prefix of the files of a download beside the one that the list shows (JSON).
pub(super) const FILES_KEY: &str = "dl_files";

/// Moves one file or folder to the recycle bin.
pub type MoveToTrash = Arc<dyn Fn(&Path) -> Result<(), PlatformError> + Send + Sync>;

impl DownloadManager {
    /// Another recycle bin than the one of the system, for tests.
    #[doc(hidden)]
    pub fn set_trash(&self, trash: MoveToTrash) {
        let _ = self.trash.set(trash);
    }

    /// Remembers the files beside the first one, so that they can be deleted with it.
    pub(super) async fn record_other_files(&self, id: &str, files: &[String]) {
        if files.is_empty() {
            return;
        }
        let Ok(list) = serde_json::to_string(files) else {
            return;
        };
        if let Err(error) = self
            .store
            .set_setting(&format!("{FILES_KEY}:{id}"), list)
            .await
        {
            warn!(download_id = %id, %error, "could not store the list of files");
        }
    }

    pub(super) async fn other_files(&self, id: &str) -> Vec<String> {
        let stored = self.store.get_setting(&format!("{FILES_KEY}:{id}")).await;
        stored
            .ok()
            .flatten()
            .and_then(|list| serde_json::from_str(&list).ok())
            .unwrap_or_default()
    }

    /// Takes a download out of the list, and with it what `removal` says. When a complete file
    /// cannot be deleted, the download stays.
    pub(super) async fn remove_download(
        self: &Arc<Self>,
        id: &str,
        removal: FileRemoval,
    ) -> Result<(), ApiError> {
        let with_files = removal != FileRemoval::Keep;
        if with_files && matches!(self.deletable_files(id).await, Ok(None)) {
            let mut err = dm_ipc::caller::outside_root_error();
            err.status = StatusCode::FORBIDDEN;
            return Err(err);
        }
        let busy = self.stop_run(id, Duration::from_secs(2)).await;
        self.forget_tries(id);
        self.stop_actions(id).await;
        self.end_share_task(id).await;
        // The run that just ended may have moved the download, so the paths are checked again.
        let files = if with_files {
            self.deletable_files(id).await.ok().flatten()
        } else {
            None
        };
        // First: when another program has the file open, the download stays in the list.
        if let Some(files) = &files
            && let Err(refused) = self.remove_complete(files, removal).await
        {
            self.start_sharing(id);
            return Err(refused);
        }
        self.scrub_ephemeral(id);
        if let Ok(detail) = self.store.get_download(id).await
            && dm_ipc::caller::jail_stored_path(Path::new(&detail.summary.dest_dir)).is_ok()
        {
            self.discard_stream(id, Path::new(&detail.summary.dest_dir), busy)
                .await;
        }
        if let Some(files) = files {
            if let Some(path) = files.temp_path {
                let _ = std::fs::remove_file(path);
            }
            self.remove_staged_partials(id, &files.dest_dir, &files.filename)
                .await;
        }
        self.protocols.scrub_resume(&self.store, id).await;
        let deleted = self
            .store
            .delete_download(id)
            .await
            .map_err(db_to_api_error)?;
        self.release_metered([id]).await;
        self.delete_download_settings(id).await;
        if !deleted {
            return Err(ApiError::not_found(format!("download `{id}` not found")));
        }
        Ok(())
    }

    async fn remove_complete(
        &self,
        files: &DeletableFiles,
        removal: FileRemoval,
    ) -> Result<(), ApiError> {
        let own: Vec<PathBuf> = files
            .final_path
            .iter()
            .chain(&files.others)
            .map(PathBuf::from)
            .collect();
        let folder = PathBuf::from(&files.dest_dir);
        let trash = (removal == FileRemoval::Trash).then(|| {
            let system: MoveToTrash = Arc::new(dm_platform::move_to_trash);
            self.trash.get().cloned().unwrap_or(system)
        });
        // A large file or a slow drive takes its time.
        tokio::task::spawn_blocking(move || match trash {
            Some(trash) => throw_away(&own, &folder, &trash),
            None => delete_for_good(&own, &folder),
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
    }
}

fn not_deleted(error: &dyn std::fmt::Display) -> ApiError {
    ApiError::conflict(
        ErrorCode::Conflict,
        format!("the file could not be deleted: {error}"),
    )
}

fn delete_for_good(own: &[PathBuf], folder: &Path) -> Result<(), ApiError> {
    for path in own {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(not_deleted(&error)),
            _ => {}
        }
    }
    for path in own {
        remove_empty_folders(path, folder);
    }
    Ok(())
}

fn throw_away(own: &[PathBuf], folder: &Path, trash: &MoveToTrash) -> Result<(), ApiError> {
    let whole = own_folder(own, folder);
    for path in whole.as_ref().map_or(own, std::slice::from_ref) {
        match trash(path) {
            Ok(()) => {}
            Err(PlatformError::Io(error)) if error.kind() == ErrorKind::NotFound => {}
            // The status tells this answer from every other one.
            Err(PlatformError::Unsupported(_)) => {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    ErrorCode::Conflict,
                    "there is no recycle bin that can take the file",
                    false,
                ));
            }
            Err(error) => return Err(not_deleted(&error)),
        }
    }
    if whole.is_none() {
        for path in own {
            remove_empty_folders(path, folder);
        }
    }
    Ok(())
}

/// The folder inside `folder` that holds all these files and nothing else, as torrents have one.
fn own_folder(own: &[PathBuf], folder: &Path) -> Option<PathBuf> {
    let top = |path: &PathBuf| {
        let mut parts = path.strip_prefix(folder).ok()?.components();
        match (parts.next(), parts.next()) {
            (Some(Component::Normal(name)), Some(_)) => Some(folder.join(name)),
            _ => None,
        }
    };
    let first = top(own.first()?)?;
    if own.iter().any(|path| top(path).as_ref() != Some(&first)) {
        return None;
    }
    let own: HashSet<&Path> = own.iter().map(PathBuf::as_path).collect();
    let mut open = vec![first.clone()];
    while let Some(dir) = open.pop() {
        for entry in std::fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            if entry.file_type().ok()?.is_dir() {
                open.push(entry.path());
            } else if !own.contains(entry.path().as_path()) {
                return None;
            }
        }
    }
    Some(first)
}

/// Removes the folders between `folder` and the file that are empty now.
fn remove_empty_folders(path: &Path, folder: &Path) {
    let inside = path
        .ancestors()
        .skip(1)
        .take_while(|dir| *dir != folder && dir.starts_with(folder));
    for dir in inside {
        if std::fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn write(folder: &Path, names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|name| {
                let path = folder.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, name).unwrap();
                path
            })
            .collect()
    }

    #[test]
    fn a_folder_of_its_own_goes_as_a_whole() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let own = write(folder, &["Album/1.flac", "Album/art/cover.jpg"]);
        assert_eq!(own_folder(&own, folder), Some(folder.join("Album")));
        assert_eq!(own_folder(&own[..1], folder), None, "the cover is not ours");
        let single = write(folder, &["single.bin"]);
        assert_eq!(own_folder(&single, folder), None);
        let both = [own.clone(), single].concat();
        assert_eq!(own_folder(&both, folder), None);

        let bin = tempfile::tempdir().unwrap();
        let target = bin.path().to_path_buf();
        let trash: MoveToTrash = Arc::new(move |path| {
            std::fs::rename(path, target.join(path.file_name().unwrap()))?;
            Ok(())
        });
        throw_away(&own, folder, &trash).unwrap();
        assert!(!folder.join("Album").exists());
        assert!(bin.path().join("Album").join("art/cover.jpg").exists());
        assert!(folder.join("single.bin").exists());
    }

    #[test]
    fn files_of_others_and_their_folders_stay() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let own = write(folder, &["Album/1.flac", "Album/art/cover.jpg"]);
        let note = write(folder, &["Album/my note.txt"]);
        delete_for_good(&own, folder).unwrap();
        assert!(note[0].exists());
        assert!(!folder.join("Album/art").exists());
        // Again, with the files gone.
        std::fs::remove_file(&note[0]).unwrap();
        delete_for_good(&own, folder).unwrap();
        assert!(!folder.join("Album").exists());
        assert!(folder.exists());
    }

    #[test]
    fn without_a_recycle_bin_nothing_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let own = write(dir.path(), &["a.bin"]);
        let none: MoveToTrash = Arc::new(|_| Err(PlatformError::Unsupported(String::new())));
        let refused = throw_away(&own, dir.path(), &none).unwrap_err();
        assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(own[0].exists());
    }
}
