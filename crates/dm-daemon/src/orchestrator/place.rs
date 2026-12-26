//! "Save as" for a download that already runs or is done: `POST /v1/downloads/{id}/relink` with
//! `move_file`. A running transfer is never interrupted for it, because a one-time link would not
//! survive that.
//!
//! On the same volume a rename at the end is enough. To another volume a plain web download goes
//! at once ([`DownloadManager::follow_place`]): the disk writer copies what is there while new data
//! goes to both files, and then only the new file is left. Everything else, such as a stream or a
//! torrent, is moved when it is complete.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dm_core::error::StorageError;
use dm_core::sanitize::{SafeDestPath, resolve_safe_dest};
use dm_core::traits::{MetadataStore as _, PreparedFileHandle};
use dm_db::PartialPlace;
use dm_ipc::ApiError;
use dm_platform::PlatformError;
use dm_protocol::ErrorCode;
use dm_protocol::v1::{DownloadState, FilePresence, RelinkResponse};
use tokio::sync::{Mutex, MutexGuard};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use super::{
    DownloadManager, FOLDER_KEY, MEDIA_DB_KEY, db_to_api_error, storage_to_api_error, watching,
};

/// Settings key prefix of the path that a running download gets when it is complete. With a
/// separator at its end it is only a folder, and the file keeps its name.
pub(super) const PLACE_KEY: &str = "dl_place";

/// The choice of the user and the end of the transfer must not miss each other.
#[derive(Default)]
pub(super) struct PlaceLocks([Mutex<()>; 16]);

impl PlaceLocks {
    pub(super) async fn lock(&self, id: &str) -> MutexGuard<'_, ()> {
        let mut hasher = DefaultHasher::new();
        id.hash(&mut hasher);
        let place = usize::try_from(hasher.finish() % 16).unwrap_or(0);
        self.0[place].lock().await
    }
}

impl DownloadManager {
    /// Moves a complete file to `new_path`, or remembers the path until the file is complete. A
    /// name that is taken gets a number.
    pub(super) async fn place(&self, id: &str, new_path: &str) -> Result<RelinkResponse, ApiError> {
        if dm_ipc::caller::is_remote() {
            return Err(refused("only this computer can move a file"));
        }
        let wanted = safe_target(new_path)?;
        if self.is_watched(wanted.dest_dir()) {
            return Err(refused(watching::WATCHED));
        }
        let _lock = self.place_locks.lock(id).await;
        let detail = self.store.get_download(id).await.map_err(db_to_api_error)?;
        let is_media = self.has_mark(MEDIA_DB_KEY, id).await?;
        let final_path = match (detail.summary.state, detail.summary.final_path) {
            (DownloadState::Completed, Some(current)) => {
                let wanted = if is_media {
                    safe_target(&like_video(new_path, &current))?
                } else {
                    wanted
                };
                let busy = self
                    .actions
                    .lock()
                    .is_ok_and(|tasks| tasks.contains_key(id));
                if busy {
                    return Err(ApiError::conflict(
                        ErrorCode::Conflict,
                        "the file is still being checked or unpacked",
                    ));
                }
                self.move_placed(id, PathBuf::from(current), wanted)
                    .await
                    .map_err(|e| {
                        ApiError::conflict(
                            ErrorCode::Conflict,
                            format!("the file was not moved: {e}"),
                        )
                    })?
            }
            (DownloadState::Completed | DownloadState::Cancelled, _) => {
                return Err(ApiError::conflict(
                    ErrorCode::Conflict,
                    "this download has no file",
                ));
            }
            _ => {
                if let Some(total) = detail.summary.total_bytes.filter(|_| !is_media) {
                    self.has_room(&detail.summary.dest_dir, wanted.dest_dir(), total)
                        .await?;
                }
                let shown = std::ffi::OsStr::new(&detail.summary.filename);
                let place = if !is_media {
                    wanted.final_path().to_string_lossy().into_owned()
                } else if Path::new(new_path).file_name() == Some(shown) {
                    // `yt-dlp` has not said the real name yet.
                    let folder = wanted.dest_dir().to_string_lossy();
                    format!("{folder}{}", std::path::MAIN_SEPARATOR)
                } else {
                    let wanted = safe_target(&with_ending(new_path, "mp4"))?;
                    wanted.final_path().to_string_lossy().into_owned()
                };
                self.store
                    .set_setting(&format!("{PLACE_KEY}:{id}"), place)
                    .await
                    .map_err(db_to_api_error)?;
                if let Some(run) = self.running.lock().ok().as_ref().and_then(|m| m.get(id)) {
                    run.place_chosen.notify_one();
                }
                wanted.final_path().to_string_lossy().into_owned()
            }
        };
        Ok(RelinkResponse {
            id: id.to_owned(),
            file_presence: FilePresence::Present,
            final_path,
        })
    }

    /// Refuses a folder on another volume that the whole file does not fit on.
    async fn has_room(&self, current: &str, folder: &Path, total: u64) -> Result<(), ApiError> {
        let storage = Arc::clone(&self.storage);
        let (current, folder) = (PathBuf::from(current), folder.to_path_buf());
        let checked = tokio::task::spawn_blocking(move || {
            if !storage.on_other_volume(&current, &folder) {
                return Ok(());
            }
            // A volume that cannot be asked is left to the write itself.
            storage
                .nearest_volume(&folder)
                .map_or(Ok(()), |volume| storage.check_volume(&volume, total))
        });
        checked
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
            .map_err(|refused| {
                let mut answer = storage_to_api_error(refused.clone());
                // It is shown in the window that asks for the folder.
                if let StorageError::InsufficientDiskSpace { needed, available } = refused {
                    answer.envelope.error.message = format!(
                        "There is not enough space on this drive. The file needs {}, and {} are free",
                        in_units(needed),
                        in_units(available)
                    );
                }
                answer
            })
    }

    pub(super) async fn has_chosen_place(&self, id: &str) -> bool {
        let stored = self.store.get_setting(&format!("{PLACE_KEY}:{id}")).await;
        matches!(stored, Ok(Some(_)))
    }

    /// The file that the user chose for a download that is not complete. `None` for a stream that
    /// has no name yet.
    pub(super) async fn chosen_place(&self, id: &str) -> Option<SafeDestPath> {
        let stored = self.store.get_setting(&format!("{PLACE_KEY}:{id}")).await;
        let place = stored
            .ok()
            .flatten()
            .filter(|place| !place.ends_with(std::path::MAIN_SEPARATOR))?;
        let place = safe_target(&place).ok()?;
        (!self.is_watched(place.dest_dir())).then_some(place)
    }

    /// Runs beside the transfer of a web download and takes its file to another volume when the
    /// user chooses one. Returns where the file is once `over` says that nothing more is written.
    /// A copy that has begun then goes on to its end, unless `stop` says otherwise. What did not
    /// work here is left to [`Self::settle_place`].
    pub(super) async fn follow_place(
        &self,
        id: &str,
        handle: &PreparedFileHandle,
        total_bytes: Option<u64>,
        over: &CancellationToken,
        stop: &CancellationToken,
    ) -> SafeDestPath {
        let mut current = handle.dest.clone();
        let chosen = self
            .running
            .lock()
            .ok()
            .and_then(|running| Some(Arc::clone(&running.get(id)?.place_chosen)))
            .unwrap_or_default();
        loop {
            if let Some(wanted) = self.place_on_other_volume(id, &current).await {
                let move_on = self.carry_over(id, handle, &current, wanted, total_bytes, stop);
                match move_on.await {
                    Ok(place) => current = place,
                    Err(_) if stop.is_cancelled() => {}
                    Err(error) => {
                        warn!(download_id = %id, %error, "the file moves when it is complete");
                    }
                }
            }
            tokio::select! {
                biased;
                () = over.cancelled() => return current,
                () = chosen.notified() => {}
            }
        }
    }

    async fn place_on_other_volume(
        &self,
        id: &str,
        current: &SafeDestPath,
    ) -> Option<SafeDestPath> {
        let wanted = self.chosen_place(id).await?;
        let storage = Arc::clone(&self.storage);
        let (from, to) = (
            current.dest_dir().to_path_buf(),
            wanted.dest_dir().to_path_buf(),
        );
        let other = tokio::task::spawn_blocking(move || storage.on_other_volume(&from, &to));
        other.await.unwrap_or(false).then_some(wanted)
    }

    /// At every moment the database names a partial file that has everything, so a crash loses
    /// nothing.
    async fn carry_over(
        &self,
        id: &str,
        handle: &PreparedFileHandle,
        current: &SafeDestPath,
        wanted: SafeDestPath,
        total_bytes: Option<u64>,
        stop: &CancellationToken,
    ) -> Result<SafeDestPath, String> {
        let choosing = self.target_lock.lock().await;
        let target = self
            .free_target(id, wanted, true)
            .await
            .map_err(|(_, message)| message)?;
        if let Ok(mut moving) = self.moving_to.lock() {
            moving.insert(id.to_owned(), target.partial_path());
        }
        drop(choosing);
        let moved = self
            .copy_and_switch(id, handle, current, &target, total_bytes, stop)
            .await;
        if let Ok(mut moving) = self.moving_to.lock() {
            moving.remove(id);
        }
        moved?;
        info!(download_id = %id, "the running download goes on on the chosen drive");
        // The windows read the row again, which has another name and folder now.
        self.emit_state_change(id, DownloadState::Running, DownloadState::Running);
        Ok(target)
    }

    async fn copy_and_switch(
        &self,
        id: &str,
        handle: &PreparedFileHandle,
        current: &SafeDestPath,
        target: &SafeDestPath,
        total_bytes: Option<u64>,
        stop: &CancellationToken,
    ) -> Result<(), String> {
        let mut copied = self
            .storage
            .begin_move(handle, target.clone(), total_bytes)
            .await
            .map_err(|e| e.to_string())?;
        let whole = tokio::select! {
            biased;
            () = stop.cancelled() => Err("the transfer has stopped".to_owned()),
            answer = &mut copied => match answer {
                Ok(result) => result.map_err(|e| e.to_string()),
                Err(_) => Err("the disk writer has stopped".to_owned()),
            },
        };
        let switched = match whole {
            Ok(()) => self.record_partial(id, target).await,
            Err(error) => Err(error),
        };
        if let Err(error) = switched {
            let _ = self.storage.end_move(handle, false).await;
            return Err(error);
        }
        if let Err(error) = self.storage.end_move(handle, true).await {
            // The new file failed in the last moment. The first one has everything.
            self.record_partial(id, current).await?;
            return Err(error.to_string());
        }
        Ok(())
    }

    async fn record_partial(&self, id: &str, target: &SafeDestPath) -> Result<(), String> {
        let final_path = target.final_path();
        let name = final_path.file_name().unwrap_or_default();
        let place = PartialPlace {
            dest_dir: target.dest_dir().to_string_lossy().into_owned(),
            filename: name.to_string_lossy().into_owned(),
            temp_path: target.partial_path().to_string_lossy().into_owned(),
            final_path: final_path.to_string_lossy().into_owned(),
        };
        self.store
            .record_partial_place(id, place, &format!("{FOLDER_KEY}:{id}"))
            .await
            .map_err(|e| e.to_string())?;
        self.remember_folder(id, target.dest_dir());
        Ok(())
    }

    /// Where the file of a download is that has just been marked complete. The caller holds the
    /// lock since before that. A file that cannot be moved stays where it is.
    pub(super) async fn settle_place(&self, id: &str, current: String) -> String {
        let key = format!("{PLACE_KEY}:{id}");
        let Ok(Some(wanted)) = self.store.get_setting(&key).await else {
            return current;
        };
        let _ = self.store.delete_setting(&key).await;
        let is_media = self.has_mark(MEDIA_DB_KEY, id).await.unwrap_or(false);
        let wanted = if wanted.ends_with(std::path::MAIN_SEPARATOR) {
            let name = Path::new(&current).file_name().unwrap_or_default();
            safe_target(&format!("{wanted}{}", name.to_string_lossy()))
        } else if is_media {
            safe_target(&like_video(&wanted, &current))
        } else {
            safe_target(&wanted)
        };
        let Ok(wanted) = wanted else {
            return current;
        };
        // The name is taken, and the file has a number already. A lower one that is free now belongs
        // to a download that is not complete.
        if wanted.final_path().exists() && is_numbered(Path::new(&current), &wanted) {
            return current;
        }
        match self.move_placed(id, PathBuf::from(&current), wanted).await {
            Ok(path) => path,
            Err(error) => {
                warn!(download_id = %id, %error, "the file stays in its first folder");
                current
            }
        }
    }

    async fn move_placed(
        &self,
        id: &str,
        from: PathBuf,
        to: SafeDestPath,
    ) -> Result<String, String> {
        if self.is_watched(to.dest_dir()) {
            return Err(watching::WATCHED.to_owned());
        }
        let staged = to.dest_dir().join(format!(".{id}.ddpart"));
        let placed = tokio::task::spawn_blocking(move || move_file(&from, &to, &staged))
            .await
            .map_err(|e| e.to_string())??;
        let path = placed.to_string_lossy().into_owned();
        self.store
            .record_place(id, &path)
            .await
            .map_err(|e| e.to_string())?;
        Ok(path)
    }
}

#[allow(clippy::cast_precision_loss)]
fn in_units(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb < 1024.0 {
        format!("{mb:.1} MiB")
    } else {
        format!("{:.1} GiB", mb / 1024.0)
    }
}

fn refused(message: &str) -> ApiError {
    ApiError::bad_request(ErrorCode::InvalidUrl, message)
}

fn safe_target(path: &str) -> Result<SafeDestPath, ApiError> {
    let path = Path::new(path);
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(refused("the new path needs a folder and a name"));
    };
    if !dir.is_absolute() {
        return Err(refused("the new path must be absolute"));
    }
    resolve_safe_dest(dir, &name.to_string_lossy())
        .map_err(|e| ApiError::bad_request(e.to_error_code(), e.to_string()))
}

/// The type of a video is known only when it is there. The name that the user gave it can lack the
/// ending, or have the wrong one. This works on the plain text: a title with a dot in it would lose
/// its end if it were made safe without an ending.
fn with_ending(path: &str, ending: &str) -> String {
    const VIDEO_OR_SOUND: [&str; 10] = [
        "mp4", "mkv", "webm", "mov", "m4v", "flv", "mp3", "m4a", "opus", "ogg",
    ];
    let stem = match path.rsplit_once('.') {
        Some((stem, given))
            if VIDEO_OR_SOUND
                .iter()
                .any(|known| given.eq_ignore_ascii_case(known)) =>
        {
            stem
        }
        _ => path,
    };
    format!("{stem}.{ending}")
}

/// `path` with the ending of the video at `current`.
fn like_video(path: &str, current: &str) -> String {
    match Path::new(current).extension() {
        Some(ending) => with_ending(path, &ending.to_string_lossy()),
        None => path.to_owned(),
    }
}

/// Whether the file at `path` got a number because the name of `wanted` was taken.
fn is_numbered(path: &Path, wanted: &SafeDestPath) -> bool {
    path.parent() == Some(wanted.dest_dir())
        && (1..=999).any(|n| wanted.numbered(n).final_path() == path)
}

/// Never overwrites. Another volume needs a copy, which `staged` holds until it is whole.
fn move_file(from: &Path, to: &SafeDestPath, staged: &Path) -> Result<PathBuf, String> {
    if !from.is_file() {
        return Err("the file is no longer there".to_owned());
    }
    if from == to.final_path() {
        return Ok(from.to_path_buf());
    }
    std::fs::create_dir_all(to.dest_dir()).map_err(|e| e.to_string())?;
    match rename_to_free_name(from, to) {
        Err(PlatformError::AlreadyExists) => return Err("the name is taken".to_owned()),
        Ok(path) => return Ok(path),
        Err(_) => {}
    }
    let placed = copy_whole(from, staged)
        .and_then(|()| rename_to_free_name(staged, to).map_err(|e| e.to_string()));
    if placed.is_err() {
        let _ = std::fs::remove_file(staged);
    } else if let Err(error) = std::fs::remove_file(from) {
        warn!(%error, "the first copy of a moved file could not be removed");
    }
    placed
}

fn rename_to_free_name(from: &Path, to: &SafeDestPath) -> Result<PathBuf, PlatformError> {
    let numbered = (1..=999).map(|n| to.collision_path(n));
    for path in std::iter::once(to.final_path()).chain(numbered) {
        // Its own old name with a number is free as well.
        if path == from {
            return Ok(path);
        }
        match dm_platform::rename_noreplace(from, &path) {
            Ok(()) => return Ok(path),
            Err(PlatformError::AlreadyExists) => {}
            Err(error) => return Err(error),
        }
    }
    Err(PlatformError::AlreadyExists)
}

fn copy_whole(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to).map_err(|e| e.to_string())?;
    // Only Windows copies the mark "from the internet" along with the file.
    if let Some(mark) =
        dm_platform::read_origin_or_raw_motw(from, None).map_err(|e| e.to_string())?
    {
        dm_platform::apply_raw_motw(to, &mark).map_err(|e| e.to_string())?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .open(to)
        .and_then(|file| file.sync_all())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn target(dir: &Path, name: &str) -> SafeDestPath {
        safe_target(&dir.join(name).to_string_lossy()).unwrap()
    }

    #[test]
    fn the_name_of_a_video_gets_the_ending_of_its_file() {
        for (given, name) in [
            ("My film", "My film.webm"),
            ("My film.mp4", "My film.webm"),
            ("My film.WEBM", "My film.webm"),
            ("Dr. No and the others", "Dr. No and the others.webm"),
        ] {
            assert_eq!(like_video(given, "/videos/a.webm"), name);
        }
        assert_eq!(like_video("My film.mp4", "/videos/a"), "My film.mp4");
    }

    #[test]
    fn a_taken_name_gets_a_number_and_nothing_is_overwritten() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (from, to) = (tmp.path().join("in"), tmp.path().join("out"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("film.mp4"), b"old").unwrap();
        std::fs::write(from.join("a"), b"new").unwrap();

        let staged = to.join("staged");
        let placed = move_file(&from.join("a"), &target(&to, "film.mp4"), &staged).unwrap();
        assert_eq!(placed, to.join("film (1).mp4"));
        assert_eq!(std::fs::read(&placed).unwrap(), b"new");
        assert_eq!(std::fs::read(to.join("film.mp4")).unwrap(), b"old");
        assert!(!from.join("a").exists());

        // Saving it under the same name again changes nothing.
        let again = move_file(&placed, &target(&to, "film.mp4"), &staged).unwrap();
        assert_eq!(again, placed);
    }

    #[test]
    fn a_copy_is_whole_before_it_gets_its_name() {
        let tmp = tempfile::TempDir::new().unwrap();
        let from = tmp.path().join("a.bin");
        std::fs::write(&from, vec![9; 100_000]).unwrap();
        let staged = tmp.path().join(".id.ddpart");
        copy_whole(&from, &staged).unwrap();
        assert_eq!(std::fs::read(&staged).unwrap(), vec![9; 100_000]);
    }

    #[test]
    fn a_target_is_absolute_and_has_a_plain_name() {
        for bad in ["", "film.mp4", "folder/film.mp4", "../film.mp4"] {
            assert!(safe_target(bad).is_err(), "{bad}");
        }
        let tmp = tempfile::TempDir::new().unwrap();
        let device = target(tmp.path(), "CON.txt");
        assert_ne!(device.filename(), "CON.txt");
    }
}
