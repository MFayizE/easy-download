//! Part A of M7.3: cancelling a `yt-dlp` job ends the program and everything it started, and
//! removes its private folder. What `yt-dlp` says about a page and about its file reaches the user.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dm_postproc::sidecars::{SidecarKind, SidecarManager, SidecarVariant};
use dm_protocol::v1::{
    CancelRequest, DownloadState, MediaEnqueueRequest, MediaInspectRequest, RelinkRequest,
    ResumeRequest,
};

use crate::support::{Bed, Faults, Server};

const SOON: Duration = Duration::from_secs(20);

/// A stand-in for `yt-dlp` whose child process appends to `beat` about once a second, and which
/// never ends by itself.
fn approve_stand_in(bed: &Bed, beat: &Path) {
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
    approve_script(bed, &script);
}

fn approve_script(bed: &Bed, script: &str) {
    let program = bed.root.path().join(if cfg!(windows) {
        "yt-dlp.cmd"
    } else {
        "yt-dlp"
    });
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

/// A stand-in that prints `page.json` when it is asked about a page, and otherwise saves
/// `video.bin` as `saved` and prints `report.txt`. It waits while there is a file `hold`.
fn approve_working_stand_in(bed: &Bed, saved: &Path) {
    let file = |name: &str| bed.root.path().join(name).display().to_string();
    let (page, video, report) = (file("page.json"), file("video.bin"), file("report.txt"));
    let hold = file("hold");
    let saved = saved.display();
    let script = if cfg!(windows) {
        format!(
            "@echo off\r\n\
             :next\r\n\
             if \"%~1\"==\"\" goto save\r\n\
             if \"%~1\"==\"--dump-single-json\" goto describe\r\n\
             shift\r\n\
             goto next\r\n\
             :describe\r\n\
             type \"{page}\"\r\n\
             exit /b 0\r\n\
             :save\r\n\
             if not exist \"{hold}\" goto write\r\n\
             ping -n 2 127.0.0.1 >nul\r\n\
             goto save\r\n\
             :write\r\n\
             copy /b /y \"{video}\" \"{saved}\" >nul\r\n\
             type \"{report}\"\r\n"
        )
    } else {
        format!(
            "#!/bin/sh\n\
             for arg in \"$@\"; do\n\
               [ \"$arg\" = --dump-single-json ] && exec cat \"{page}\"\n\
             done\n\
             while [ -e \"{hold}\" ]; do sleep 0.1; done\n\
             cp \"{video}\" \"{saved}\"\n\
             cat \"{report}\"\n"
        )
    };
    approve_script(bed, &script);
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
        allow_private_network: true,
        source_title: None,
        tags: Vec::new(),
        start_paused: false,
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_video_page_is_described_and_its_file_gets_its_own_name() {
    let bed = Bed::new().await;
    // The page itself is larger than any manifest, like those of the large video sites.
    let server = Server::start(3 << 20, Faults::default()).await;
    let url = server.url("watch");
    std::fs::create_dir_all(bed.files()).unwrap();
    let saved = bed.files().join("A title.mp4");
    approve_working_stand_in(&bed, &saved);
    let write = |name: &str, text: &str| std::fs::write(bed.root.path().join(name), text).unwrap();
    write(
        "page.json",
        r#"{"title": "A title", "duration": 9.5, "formats": [
            {"ext": "mp4", "vcodec": "avc1", "acodec": "mp4a", "width": 640, "height": 360, "filesize": 5000},
            {"ext": "mp4", "vcodec": "avc1", "acodec": "none", "width": 1920, "height": 1080}]}"#,
    );
    write("video.bin", "the video");
    let path = serde_json::to_string(&saved).unwrap();
    write(
        "report.txt",
        &format!("downdeck-progress:4/9\ndowndeck-saved:{path}\n"),
    );

    let inspect = MediaInspectRequest {
        url: url.clone(),
        referrer_url: None,
        headers: std::collections::BTreeMap::new(),
        allow_private_network: true,
    };
    let found = bed.client.inspect_media(&inspect).await.expect("inspect");
    assert_eq!(found.kind, "media");
    assert_eq!(found.title.as_deref(), Some("A title"));
    assert_eq!(found.duration_ms, Some(9_500));
    let labels: Vec<_> = found
        .variants
        .iter()
        .filter_map(|v| v.label.as_deref())
        .collect();
    assert_eq!(labels, ["360p"], "without FFmpeg only a complete file");
    assert!(found.needs_ffmpeg);

    let mut request = MediaEnqueueRequest {
        url,
        dest_dir: Some(bed.files().to_string_lossy().into_owned()),
        filename: None,
        format_selector: found.variants[0].format_selector.clone(),
        allow_playlist: false,
        embed_subtitles: false,
        embed_chapters: false,
        embed_thumbnail: false,
        allow_private_network: true,
        source_title: None,
        tags: Vec::new(),
        start_paused: false,
    };
    let id = bed.client.enqueue_media(&request).await.expect("media").id;
    bed.until(&id, DownloadState::Completed, SOON).await;
    let done = bed.detail(&id).await.summary;
    assert_eq!(done.filename, "A title.mp4");
    assert_eq!(done.final_path.as_deref(), saved.to_str());
    assert_eq!((done.total_bytes, done.downloaded_bytes), (Some(9), 9));
    let digest = blake3::hash(b"the video").to_hex().to_string();
    assert_eq!(done.computed_blake3, Some(digest));

    request.allow_private_network = false;
    let refused = bed.client.enqueue_media(&request).await;
    let refused = refused.expect_err("a private address").to_string();
    assert!(refused.contains("private network"), "{refused}");
}

/// The app adds a video like this while its window still asks where to save it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_video_can_wait_and_a_list_is_deleted_as_a_whole() {
    let bed = Bed::new().await;
    let server = Server::start(64, Faults::default()).await;
    let saved = bed.files().join("Second.mp4");
    let first = bed.files().join("First.mp4");
    approve_working_stand_in(&bed, &saved);
    let write = |name: &str, text: &str| std::fs::write(bed.root.path().join(name), text).unwrap();
    write("video.bin", "the video");
    std::fs::write(&first, "another one").unwrap();
    let path = |path: &Path| serde_json::to_string(path).unwrap();
    let report = [&first, &saved].map(|file| format!("downdeck-saved:{}\n", path(file)));
    write("report.txt", &report.concat());
    let request: MediaEnqueueRequest = serde_json::from_value(serde_json::json!({
        "url": server.url("watch"),
        "dest_dir": bed.files().to_string_lossy(),
        "allow_playlist": true,
        "start_paused": true,
    }))
    .unwrap();
    let old = bed.client.enqueue_media(&request).await.expect("media");
    assert_eq!(old.state, DownloadState::Paused);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(bed.state(&old.id).await, DownloadState::Paused);
    assert!(!saved.exists());

    let go = ResumeRequest::default();
    bed.client.resume(&old.id, go).await.expect("resume");
    bed.until(&old.id, DownloadState::Completed, SOON).await;
    let restart = ResumeRequest {
        restart_from_zero: true,
        ..ResumeRequest::default()
    };
    bed.client.resume(&old.id, restart).await.expect("again");
    let filter = dm_protocol::v1::ListFilter::default();
    let list = bed.client.list_downloads(&filter, Some(9), None).await;
    let rows = list.unwrap().items;
    let new = rows.iter().find(|row| row.id != old.id).expect("a new one");
    assert_ne!(new.state, DownloadState::Paused);
    bed.until(&new.id, DownloadState::Completed, SOON).await;

    bed.client.delete_download(&new.id, true).await.unwrap();
    assert!(!first.exists() && !saved.exists());
}

/// The user chooses the folder and the name while the video loads, when its type is not known yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_video_goes_where_the_user_says_while_it_loads() {
    let bed = Bed::new().await;
    let server = Server::start(64, Faults::default()).await;
    std::fs::create_dir_all(bed.files()).unwrap();
    let saved = bed.files().join("Mr. Real title - 1.webm");
    approve_working_stand_in(&bed, &saved);
    let write = |name: &str, text: &str| std::fs::write(bed.root.path().join(name), text).unwrap();
    write("video.bin", "the video");
    let path = serde_json::to_string(&saved).unwrap();
    write("report.txt", &format!("downdeck-saved:{path}\n"));
    let chosen = bed.root.path().join("chosen");

    // The name as it is shown: only the folder changes. Another one gets the ending of the file.
    for (name, expected) in [
        ("Mr. Real title_ 1", "Mr. Real title - 1.webm"),
        ("Dr. No and the others", "Dr. No and the others.webm"),
        ("Other.mp4", "Other.webm"),
    ] {
        write("hold", "");
        let request = MediaEnqueueRequest {
            url: server.url("watch"),
            dest_dir: Some(bed.files().to_string_lossy().into_owned()),
            filename: None,
            format_selector: None,
            allow_playlist: false,
            embed_subtitles: false,
            embed_chapters: false,
            embed_thumbnail: false,
            allow_private_network: true,
            source_title: Some("Mr. Real title/ 1".to_owned()),
            tags: vec!["browser:chrome".to_owned()],
            start_paused: false,
        };
        let id = bed.client.enqueue_media(&request).await.expect("media").id;
        let shown = bed.detail(&id).await;
        assert_eq!(shown.summary.filename, "Mr. Real title_ 1");
        assert_eq!(shown.tags, ["media", "browser:chrome"]);
        let place = RelinkRequest {
            new_path: chosen.join(name).to_string_lossy().into_owned(),
            verify_blake3: false,
            move_file: true,
        };
        bed.client.relink(&id, &place).await.expect("place");
        std::fs::remove_file(bed.root.path().join("hold")).unwrap();
        bed.until(&id, DownloadState::Completed, SOON).await;
        // The row is complete just before the file moves; the app hears of it only afterwards.
        let deadline = Instant::now() + SOON;
        let target = chosen.join(expected);
        while bed.detail(&id).await.summary.final_path.as_deref() != target.to_str() {
            assert!(Instant::now() < deadline, "the file was not moved");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(bed.detail(&id).await.summary.filename, expected);
        assert!(chosen.join(expected).is_file());
        assert!(!saved.exists());

        // The answer can also come when the file is there already.
        let place = RelinkRequest {
            new_path: chosen.join("Late").to_string_lossy().into_owned(),
            ..place
        };
        let late = bed.client.relink(&id, &place).await.expect("move");
        let late = Path::new(&late.final_path);
        assert_eq!(late.extension().and_then(|e| e.to_str()), Some("webm"));
        assert!(late.is_file());

        // Nothing of this title may be in a file name.
        let nameless = MediaEnqueueRequest {
            source_title: Some("???".to_owned()),
            ..request
        };
        let id = bed.client.enqueue_media(&nameless).await.expect("media").id;
        let shown = bed.detail(&id).await.summary.filename;
        assert!(shown.starts_with("Video from "), "{shown}");
        bed.until(&id, DownloadState::Completed, SOON).await;
    }
}
