//! Phase 7 M7.2: sidecar routes through a real daemon process.
//!
//! `spike_s7_9` is a manual check that contacts GitHub and YouTube. It is ignored by default:
//! `DOWNDECK_S79_NODE=<path of a local Node> cargo test -p dm-daemon --test m72_sidecars -- --ignored --nocapture`

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use dm_ipc::{IpcClient, IpcError};
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{
    DownloadState, MediaEnqueueRequest, SidecarApprovePathRequest, SidecarInstallRequest,
    SidecarStatusDto,
};

struct Daemon {
    child: Child,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn start_daemon(portable: &Path, working_dir: &Path) -> (Daemon, IpcClient) {
    let child = Command::new(PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon")))
        .arg("--portable")
        .arg(portable)
        .current_dir(working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn downdeck-daemon");
    let daemon = Daemon { child };
    let dirs = resolve_app_dirs(Some(portable), None).expect("dirs");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(client) = IpcClient::from_app_dirs(&dirs)
            && client.health().await.is_ok()
        {
            return (daemon, client);
        }
        assert!(Instant::now() < deadline, "daemon did not start");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn install(version: Option<&str>) -> SidecarInstallRequest {
    SidecarInstallRequest {
        variant: "upstream".to_owned(),
        license_accepted: true,
        binary_url: None,
        checksums_url: None,
        asset_name: None,
        version: version.map(str::to_owned),
    }
}

async fn status(client: &IpcClient, name: &str) -> SidecarStatusDto {
    let list = client.list_sidecars().await.expect("list");
    list.into_iter().find(|s| s.name == name).expect(name)
}

fn refused_with<T: std::fmt::Debug>(result: Result<T, IpcError>, expected: u16, words: &str) {
    match result {
        Err(IpcError::Api {
            status, message, ..
        }) => {
            assert_eq!(status, expected, "{message}");
            assert!(message.contains(words), "{message}");
        }
        other => panic!("expected {expected} {words}, got {other:?}"),
    }
}

/// Every refusal here happens before a request leaves the daemon.
#[tokio::test]
async fn the_routes_refuse_what_the_app_must_not_do() {
    let root = tempfile::tempdir().expect("root");
    let portable = root.path().join("portable");
    let stale = data_dir(&portable)
        .join("tmp")
        .join(format!("ytdlp-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&stale).expect("stale folder");
    let (_daemon, client) = start_daemon(&portable, root.path()).await;
    assert!(
        !stale.exists(),
        "the folder of a dead run is swept at startup"
    );

    let list = client.list_sidecars().await.expect("list");
    let managed: Vec<&str> = list
        .iter()
        .filter(|s| s.managed_install)
        .map(|s| s.name.as_str())
        .collect();
    let expected: &[&str] = if cfg!(windows) {
        &["yt-dlp", "deno", "ffmpeg"]
    } else {
        &["yt-dlp", "deno"]
    };
    assert_eq!(managed, expected);

    refused_with(
        client.install_sidecar("node", &install(None)).await,
        400,
        "approve",
    );
    refused_with(
        client
            .install_sidecar("deno", &install(Some("2.8.0")))
            .await,
        400,
        "2.8.1",
    );
    let mut unaccepted = install(None);
    unaccepted.license_accepted = false;
    refused_with(
        client.install_sidecar("yt-dlp", &unaccepted).await,
        400,
        "license",
    );
    let mut elsewhere = install(None);
    elsewhere.binary_url = Some("https://e.test/deno.zip".to_owned());
    refused_with(
        client.install_sidecar("deno", &elsewhere).await,
        400,
        "official release",
    );
    refused_with(client.check_sidecar_update("node").await, 400, "approve");
    refused_with(client.rollback_sidecar("deno").await, 404, "no previous");
    assert!(client.rollback_sidecar("../deno").await.is_err());

    let text = root.path().join("notes.exe");
    std::fs::write(&text, "not a program").expect("file");
    let request = SidecarApprovePathRequest {
        path: text.to_string_lossy().into_owned(),
        variant: None,
    };
    refused_with(
        client.approve_sidecar_path("node", &request).await,
        400,
        "node",
    );
    assert!(!status(&client, "node").await.installed);
}

fn data_dir(portable: &Path) -> PathBuf {
    resolve_app_dirs(Some(portable), None)
        .expect("dirs")
        .root_dir
}

async fn save_video(client: &IpcClient, url: &str, name: &str, folder: &Path) -> String {
    let started = Instant::now();
    let job = client
        .enqueue_media(&MediaEnqueueRequest {
            url: url.to_owned(),
            dest_dir: Some(folder.to_string_lossy().into_owned()),
            filename: Some(name.to_owned()),
            format_selector: Some("b[ext=mp4]/bv[ext=mp4]".to_owned()),
            allow_playlist: false,
            embed_subtitles: false,
            embed_chapters: false,
            embed_thumbnail: false,
            allow_private_network: true,
            source_title: None,
            tags: Vec::new(),
            start_paused: false,
        })
        .await
        .expect("enqueue");
    loop {
        let detail = client.get_download(&job.id).await.expect("job");
        match detail.summary.state {
            DownloadState::Completed => break,
            DownloadState::Failed => {
                return format!("FAILED: {}", detail.error_message.unwrap_or_default());
            }
            _ => assert!(started.elapsed() < Duration::from_secs(180), "too slow"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let bytes = std::fs::metadata(folder.join(name)).map_or(0, |m| m.len());
    format!("completed, {bytes} bytes, {:.1?}", started.elapsed())
}

/// Spike `S7.9`: real releases, a real YouTube video, once with Deno and once with Node.
#[tokio::test]
#[ignore = "manual: downloads about 200 MB from GitHub and one YouTube video"]
async fn spike_s7_9() {
    const VIDEO: &str = "https://www.youtube.com/watch?v=jNQXAC9IVRw";
    let root = tempfile::tempdir().expect("root");
    let folder = root.path().join("videos");
    std::fs::create_dir(&folder).expect("videos");
    // A `deno.exe` that is no program: starting it would fail the run.
    std::fs::write(folder.join("deno.exe"), "planted").expect("planted");
    let portable = root.path().join("portable");
    let (_daemon, client) = start_daemon(&portable, &folder).await;

    for name in ["yt-dlp", "deno"] {
        let started = Instant::now();
        let installed = client
            .install_sidecar(name, &install(None))
            .await
            .expect(name);
        println!(
            "installed {name} {} in {:.1?}, sha256 {}",
            installed.version.unwrap_or_default(),
            started.elapsed(),
            installed.sha256_hex.unwrap_or_default()
        );
    }
    println!(
        "Deno: {}",
        save_video(&client, VIDEO, "deno.mp4", &folder).await
    );

    let update = client.check_sidecar_update("deno").await.expect("check");
    println!("check-update deno: {update:?}");
    assert_eq!(
        status(&client, "deno").await.version.as_deref(),
        Some("2.9.9")
    );
    if update.update_available {
        let request = install(Some(&update.latest));
        let new = client
            .install_sidecar("deno", &request)
            .await
            .expect("update");
        println!(
            "updated to {:?}, previous {:?}",
            new.version, new.previous_version
        );
        let old = client.rollback_sidecar("deno").await.expect("rollback");
        println!("rolled back to {:?}", old.version);
        assert_eq!(old.version.as_deref(), Some("2.9.9"));
    }

    client.remove_sidecar("deno").await.expect("remove");
    println!(
        "No runtime: {}",
        save_video(&client, VIDEO, "none.mp4", &folder).await
    );
    if let Some(node) = std::env::var_os("DOWNDECK_S79_NODE") {
        let request = SidecarApprovePathRequest {
            path: PathBuf::from(node).to_string_lossy().into_owned(),
            variant: None,
        };
        let approved = client
            .approve_sidecar_path("node", &request)
            .await
            .expect("approve node");
        println!("approved node {:?}", approved.version);
        println!(
            "Node: {}",
            save_video(&client, VIDEO, "node.mp4", &folder).await
        );
    }
    let left = std::fs::read_dir(data_dir(&portable).join("tmp")).map_or(0, Iterator::count);
    assert_eq!(left, 0, "no temporary folder is left");
}
