//! Makes another file from a completed video or sound file: MP3, MP4, or a part of it. The new file
//! goes beside the old one and never replaces anything.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dm_core::traits::MetadataStore as _;
use dm_ipc::ApiError;
use dm_platform::{OriginMetadata, PlatformError};
use dm_postproc::media::convert::{MediaInfo, inspect_media, plan_mp4};
use dm_postproc::media::runner::{
    FfmpegRecipe, RunnerError, parse_ffmpeg_progress, run_ffmpeg_remux,
};
use dm_postproc::sidecars::{SidecarError, SidecarKind, VerifiedSidecar};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{DownloadDetail, DownloadState, ExtractDownloadResponse, MediaRecipe};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{DownloadManager, db_to_api_error, now_epoch_secs};

/// What FFmpeg can read here. Playlists are not among them: they name other files.
const MEDIA: [&str; 26] = [
    "3gp", "aac", "avi", "flac", "flv", "m2ts", "m4a", "m4v", "mka", "mkv", "mov", "mp3", "mp4",
    "mpeg", "mpg", "mts", "oga", "ogg", "ogv", "opus", "ts", "wav", "webm", "weba", "wma", "wmv",
];
const MP3_KBPS: u16 = 192;
/// How often the progress is written down.
const REPORT_EVERY: Duration = Duration::from_secs(2);
const NO_FFMPEG: &str = "this needs FFmpeg: set it up in the settings, under Browser and video";

fn refused(why: &str) -> ApiError {
    ApiError::conflict(ErrorCode::Conflict, why)
}

fn extension(file: &Path) -> String {
    let ext = file.extension().unwrap_or_default();
    ext.to_string_lossy().to_ascii_lowercase()
}

/// Name of the new file, without the number that it gets when the name is taken.
fn new_name(file: &Path, recipe: MediaRecipe) -> (String, String) {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let old = extension(file);
    let (mark, ext) = match recipe {
        MediaRecipe::Mp3 => ("", "mp3"),
        MediaRecipe::Mp4 => ("", "mp4"),
        MediaRecipe::Cut { .. } | MediaRecipe::Stop => (" (cut)", old.as_str()),
    };
    (format!("{stem}{mark}"), ext.to_owned())
}

/// Gives `made` its name in the folder. A taken name gets a number.
fn put_in_place(made: &Path, stem: &str, ext: &str) -> std::io::Result<PathBuf> {
    let names = std::iter::once(format!("{stem}.{ext}"))
        .chain((1..=999).map(|n| format!("{stem} ({n}).{ext}")));
    for name in names {
        let target = made.with_file_name(name);
        match dm_platform::rename_noreplace(made, &target) {
            Ok(()) => return Ok(target),
            Err(PlatformError::AlreadyExists) => {}
            Err(PlatformError::Io(error)) => return Err(error),
            Err(error) => return Err(std::io::Error::other(error.to_string())),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// How far it is, in percent.
fn percent(done_us: u64, recipe: MediaRecipe, info: &MediaInfo) -> Option<u64> {
    let all = info.duration_secs?;
    let secs = match recipe {
        MediaRecipe::Cut {
            start_secs,
            end_secs,
        } => end_secs.min(all).saturating_sub(start_secs),
        _ => all,
    };
    (done_us / 10_000).checked_div(secs).map(|p| p.min(99))
}

fn in_words(error: &RunnerError) -> String {
    match error {
        RunnerError::Sidecar(SidecarError::NotInstalled(_)) => NO_FFMPEG.to_owned(),
        // The text is for the developers of FFmpeg; its last line says the most.
        RunnerError::NonZeroExit(text) => {
            let last = text.lines().map(str::trim).rfind(|line| !line.is_empty());
            let last: String = last.unwrap_or_default().chars().take(200).collect();
            format!("FFmpeg could not do it: {last}")
        }
        other => other.to_string(),
    }
}

/// Removes an unfinished file, however the work ends.
struct Unfinished(PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl DownloadManager {
    /// Starts to make a new file from a completed download, or stops that.
    pub(super) async fn work_on_media(
        self: &Arc<Self>,
        id: &str,
        recipe: MediaRecipe,
    ) -> Result<ExtractDownloadResponse, ApiError> {
        let detail = self.store.get_download(id).await;
        let detail = detail.map_err(db_to_api_error)?;
        let answer = |format: &str| ExtractDownloadResponse {
            format: format.to_owned(),
            files_extracted: 0,
            bytes_written: 0,
            motw_applied: 0,
            unwrapped_root: None,
            archive_deleted: false,
        };
        if recipe == MediaRecipe::Stop {
            if detail.summary.state == DownloadState::Completed {
                self.stop_work(id).await;
            } else {
                self.plan_no_extraction(id).await?;
            }
            return Ok(answer("stop"));
        }
        let file = Self::complete_file(&detail)?;
        if !MEDIA.contains(&extension(&file).as_str()) {
            return Err(refused("this is not a video or sound file"));
        }
        if let MediaRecipe::Cut {
            start_secs,
            end_secs,
        } = recipe
            && end_secs <= start_secs
        {
            return Err(refused("the end must be after the start"));
        }
        let known = self.postproc.processor.sidecars.load_manifest();
        if !known.is_ok_and(|programs| programs.entries.contains_key(&SidecarKind::Ffmpeg)) {
            return Err(refused(NO_FFMPEG));
        }
        let (stem, ext) = new_name(&file, recipe);
        let started = answer(&ext);
        let task_id = id.to_owned();
        let doing = format!("Making {stem}.{ext}");
        self.start_work(id, doing, move |mgr, stop| async move {
            let made = mgr
                .make_file(&task_id, &detail, &file, recipe, (&stem, &ext), &stop)
                .await;
            match made {
                Ok(path) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    ("converted", format!("Saved as {name}"))
                }
                Err(RunnerError::Cancelled) => ("not_converted", "Stopped".to_owned()),
                Err(error) => ("not_converted", in_words(&error)),
            }
        })
        .await?;
        Ok(started)
    }

    async fn verified_ffmpeg(&self) -> Result<VerifiedSidecar, RunnerError> {
        let sidecars = self.postproc.processor.sidecars.clone();
        tokio::task::spawn_blocking(move || sidecars.verify_before_exec(SidecarKind::Ffmpeg))
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))?
            .map_err(RunnerError::from)
    }

    async fn make_file(
        &self,
        id: &str,
        detail: &DownloadDetail,
        file: &Path,
        recipe: MediaRecipe,
        (stem, ext): (&str, &str),
        cancel: &CancellationToken,
    ) -> Result<PathBuf, RunnerError> {
        let turn = cancel.run_until_cancelled(self.action_turns.acquire());
        let _turn = turn
            .await
            .and_then(Result::ok)
            .ok_or(RunnerError::Cancelled)?;
        let ffmpeg = self.verified_ffmpeg().await?;
        let info = inspect_media(&ffmpeg, file, cancel.clone()).await?;
        if let (MediaRecipe::Cut { start_secs, .. }, Some(all)) = (recipe, info.duration_secs)
            && start_secs >= all.max(1)
        {
            return Err(std::io::Error::other("the start is after the end of the file").into());
        }
        // FFmpeg tells the kind of the file from the end of the name.
        let mark = uuid::Uuid::now_v7().simple().to_string();
        let unfinished = Unfinished(file.with_file_name(format!("{stem}.{mark}.ddpart.{ext}")));
        let (src, dst) = (file.to_owned(), unfinished.0.clone());
        let work = match recipe {
            MediaRecipe::Mp3 => FfmpegRecipe::ExtractMp3 {
                src,
                dst,
                bitrate_kbps: MP3_KBPS,
            },
            MediaRecipe::Mp4 => plan_mp4(&ffmpeg, &info, &src, &dst, cancel.clone())
                .await?
                .ok_or_else(|| {
                    std::io::Error::other("this FFmpeg cannot make MP4 videos: it has no H.264")
                })?,
            MediaRecipe::Cut {
                start_secs,
                end_secs,
            } => FfmpegRecipe::Trim {
                src,
                dst,
                start_secs,
                duration_secs: end_secs - start_secs,
            },
            MediaRecipe::Stop => return Err(RunnerError::Cancelled),
        };

        let (lines, mut seen) = mpsc::channel::<String>(64);
        let report = async {
            let mut last = Instant::now();
            while let Some(line) = seen.recv().await {
                let done = parse_ffmpeg_progress(&line).and_then(|us| percent(us, recipe, &info));
                if let Some(done) = done.filter(|_| last.elapsed() >= REPORT_EVERY) {
                    last = Instant::now();
                    let text = format!("Making {stem}.{ext}, {done} %");
                    self.save_actions(id, "running", Some(text)).await;
                }
            }
        };
        let run = run_ffmpeg_remux(&ffmpeg, &work, cancel.clone(), lines);
        tokio::join!(run, report).0?;

        let origin = OriginMetadata {
            host_url: detail.summary.original_url.clone(),
            referrer_url: detail.referrer_url.clone(),
            timestamp_secs: now_epoch_secs(),
        };
        let _ = dm_platform::apply_motw(&unfinished.0, &origin);
        Ok(put_in_place(&unfinished.0, stem, ext)?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const CUT: MediaRecipe = MediaRecipe::Cut {
        start_secs: 10,
        end_secs: 30,
    };

    #[test]
    fn the_new_file_replaces_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let film = dir.path().join("Film.one.MKV");
        let (stem, ext) = new_name(&film, CUT);
        assert_eq!((stem.as_str(), ext.as_str()), ("Film.one (cut)", "mkv"));
        let (stem, ext) = new_name(&film, MediaRecipe::Mp3);
        assert_eq!((stem.as_str(), ext.as_str()), ("Film.one", "mp3"));

        std::fs::write(dir.path().join("Film.one.mp3"), b"mine").unwrap();
        let made = dir.path().join("made");
        std::fs::write(&made, b"new").unwrap();
        let placed = put_in_place(&made, &stem, &ext).unwrap();
        assert_eq!(placed.file_name().unwrap(), "Film.one (1).mp3");
        let first = std::fs::read(dir.path().join("Film.one.mp3")).unwrap();
        assert_eq!(first, b"mine");
    }

    #[test]
    fn progress_counts_the_part_that_is_made() {
        let info = MediaInfo {
            duration_secs: Some(100),
            ..MediaInfo::default()
        };
        assert_eq!(percent(50_000_000, MediaRecipe::Mp3, &info), Some(50));
        assert_eq!(percent(5_000_000, CUT, &info), Some(25));
        assert_eq!(percent(500_000_000, CUT, &info), Some(99));
        assert_eq!(percent(1, CUT, &MediaInfo::default()), None);
        let late = MediaRecipe::Cut {
            start_secs: 200,
            end_secs: 300,
        };
        assert_eq!(percent(1, late, &info), None);
    }
}
