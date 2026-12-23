//! Part A of M7.3: cancelling a `yt-dlp` job ends the program and everything it started, and
//! removes its private folder.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dm_postproc::sidecars::{SidecarKind, SidecarManager, SidecarVariant};
use dm_protocol::v1::{CancelRequest, DownloadState, MediaEnqueueRequest, ResumeRequest};

use crate::support::Bed;

const SOON: Duration = Duration::from_secs(20);

/// A stand-in for `yt-dlp` whose child process appends to `beat` about once a second, and which
/// never ends by itself.
fn approve_stand_in(bed: &Bed, beat: &Path) {
    let program = bed.root.path().join(if cfg!(windows) {
        "yt-dlp.cmd"
    } else {
        "yt-dlp"
    });
    let script = if cfg!(windows) {
        format!(
            "@echo off\r\ncmd /d /c \"for /l %%i in (1,1,600) do (echo x>> \"{0}\" & ping -n 2 127.0.0.1 > nul)\"\r\n",
            beat.display()
        )
    } else {
        format!(
            "#!/bin/sh\nsh -c 'while :; do echo x >> \"{}\"; sleep 1; done' &\nwait\n",
            beat.display()
        )
    };
    std::fs::write(&program, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    SidecarManager::new(sidecars(bed))
        .approve_system_path(
            SidecarKind::YtDlp,
            &program,
            SidecarVariant::Upstream,
            Some("2026.12.12".to_owned()),
        )
        .expect("approve");
}

fn sidecars(bed: &Bed) -> PathBuf {
    let portable = bed.root.path().join("portable");
    let dirs = dm_platform::resolve_app_dirs(Some(&portable), None).unwrap();
    dirs.root_dir.join("sidecars")
}

fn beats(beat: &Path) -> u64 {
    std::fs::metadata(beat).map_or(0, |m| m.len())
}

/// Folders below the application data that `yt-dlp` jobs work in.
fn private_folders(bed: &Bed) -> Vec<PathBuf> {
    fn walk(folder: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                if entry.file_name().to_string_lossy().starts_with("ytdlp-") {
                    out.push(path.clone());
                }
                walk(&path, out);
            }
        }
    }
    let mut found = Vec::new();
    walk(&bed.root.path().join("portable"), &mut found);
    found
}

async fn started(bed: &Bed, beat: &Path) {
    let deadline = Instant::now() + SOON;
    while beats(beat) == 0 {
        assert!(Instant::now() < deadline, "the stand-in never ran");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(private_folders(bed).len(), 1);
}

/// The grandchild writes nothing any more, and the folder is gone.
async fn assert_stopped(bed: &Bed, beat: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !private_folders(bed).is_empty() {
        assert!(Instant::now() < deadline, "{:?}", private_folders(bed));
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let written = beats(beat);
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(beats(beat), written, "a process of the job still runs");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_media_job_ends_its_processes_and_removes_its_folder() {
    let bed = Bed::new().await;
    let beat = bed.root.path().join("beat");
    approve_stand_in(&bed, &beat);
    let request = MediaEnqueueRequest {
        url: "https://example.com/video".to_owned(),
        dest_dir: Some(bed.files().to_string_lossy().into_owned()),
        filename: Some("video.mp4".to_owned()),
        format_selector: None,
        allow_playlist: false,
        embed_subtitles: false,
        embed_chapters: false,
        embed_thumbnail: false,
    };
    let id = bed.client.enqueue_media(&request).await.expect("media").id;
    started(&bed, &beat).await;

    // A pause stops the program too, and a resume starts it again.
    bed.client.pause(&id).await.expect("pause");
    bed.until(&id, DownloadState::Paused, SOON).await;
    assert_stopped(&bed, &beat).await;
    std::fs::remove_file(&beat).unwrap();
    let again = ResumeRequest::default();
    bed.client.resume(&id, again).await.expect("resume");
    started(&bed, &beat).await;

    let cancelled = Instant::now();
    let cancel = CancelRequest::default();
    bed.client.cancel(&id, cancel).await.expect("cancel");
    assert_stopped(&bed, &beat).await;
    assert!(cancelled.elapsed() < Duration::from_secs(10));
    assert_eq!(bed.state(&id).await, DownloadState::Cancelled);
}
