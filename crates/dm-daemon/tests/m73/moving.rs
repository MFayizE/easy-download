//! A folder on another drive that is chosen while the file already loads.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use dm_ipc::IpcError;
use dm_platform::{PlatformError, VolumeInfo};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{CancelRequest, DownloadState, RelinkRequest, RelinkResponse, ResumeRequest};
use dm_storage::storage::VolumeProber;
use dm_storage::{CoalescedPositionedStorage, OsFinalizeHooks};

use super::support::{Bed, FakeCost, Faults, KIB, MIB, Server};

const LONG: Duration = Duration::from_secs(20);

/// Every folder below `drive-d` is on another drive, which has `free` bytes left.
struct TwoDrives {
    free: AtomicU64,
}

fn on_d(dir: &Path) -> bool {
    dir.iter().any(|part| part == "drive-d")
}

impl VolumeProber for TwoDrives {
    fn probe_volume(&self, dir: &Path) -> Result<VolumeInfo, PlatformError> {
        let mut volume = dm_platform::probe_volume(dir)?;
        if on_d(dir) {
            volume.available_bytes = self.free.load(Ordering::SeqCst);
        }
        Ok(volume)
    }

    fn same_volume(&self, a: &Path, b: &Path) -> Result<bool, PlatformError> {
        Ok(on_d(a) == on_d(b))
    }
}

struct Two {
    bed: Bed,
    drives: Arc<TwoDrives>,
}

fn storage(drives: &Arc<TwoDrives>, write_delay: Option<Duration>) -> CoalescedPositionedStorage {
    CoalescedPositionedStorage::with_test_hooks(
        Arc::<TwoDrives>::clone(drives),
        Arc::new(OsFinalizeHooks),
        0,
        write_delay,
    )
}

impl Two {
    async fn new(write_delay: Option<Duration>) -> Self {
        let drives = Arc::new(TwoDrives {
            free: AtomicU64::new(1 << 40),
        });
        let storage = Arc::new(storage(&drives, write_delay));
        let bed = Bed::with(storage, FakeCost::new(Err(()))).await;
        std::fs::create_dir(bed.root.path().join("drive-d")).unwrap();
        Self { bed, drives }
    }

    fn on_d(&self, name: &str) -> PathBuf {
        self.bed
            .root
            .path()
            .join("drive-d")
            .join("films")
            .join(name)
    }

    async fn choose(&self, id: &str, path: &Path) -> Result<RelinkResponse, IpcError> {
        let request = RelinkRequest {
            new_path: path.to_string_lossy().into_owned(),
            verify_blake3: false,
            move_file: true,
        };
        self.bed.client.relink(id, &request).await
    }

    /// Without a folder of its own, like a download from the browser.
    async fn add(&self, server: &Server, name: &str, connections: u8) -> String {
        let mut request = self.bed.request(server, name, connections);
        (request.dest_dir, request.filename) = (None, None);
        self.bed.client.enqueue(&request).await.expect("add").id
    }

    async fn loaded(&self, id: &str, bytes: u64) {
        let deadline = Instant::now() + LONG;
        while self.bed.detail(id).await.summary.downloaded_bytes < bytes {
            assert!(Instant::now() < deadline, "nothing came");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Waits until the list says that the running download is in `folder`.
    async fn moved(&self, id: &str, folder: &Path) {
        let deadline = Instant::now() + LONG;
        loop {
            let now = self.bed.detail(id).await.summary;
            if now.dest_dir == folder.to_string_lossy() {
                assert_eq!(
                    now.state,
                    DownloadState::Running,
                    "it moved at the end only"
                );
                return;
            }
            assert!(Instant::now() < deadline, "still in {}", now.dest_dir);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The first file goes right after the list has changed.
    async fn left_first_folder(&self) {
        let deadline = Instant::now() + LONG;
        while !names(&self.bed.files()).is_empty() {
            assert!(Instant::now() < deadline, "the first file is still there");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn is_whole(&self, id: &str, path: &Path, size: u64) {
        self.bed.until(id, DownloadState::Completed, LONG).await;
        let done = self.bed.detail(id).await.summary;
        assert_eq!(done.final_path.as_deref(), path.to_str());
        assert_eq!(
            Some(done.filename.as_str()),
            path.file_name().unwrap().to_str()
        );
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(bytes.len() as u64, size);
        assert!(bytes.iter().all(|byte| *byte == 7));
        assert_eq!(names(&self.bed.files()), Vec::<String>::new());
        assert!(
            !names(path.parent().unwrap())
                .iter()
                .any(|n| n.ends_with(".ddpart"))
        );
    }
}

fn names(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

/// So slow that the file is not complete before [`hurry`], also with a slow disk.
async fn server(size: u64, connection_bps: u64) -> Server {
    let server = Server::start(size, Faults::default()).await;
    let speed = &server.faults.connection_bps;
    speed.store(connection_bps, Ordering::SeqCst);
    server
}

/// How much of the file was asked for. What was sent is no measure: near the end a connection takes
/// over a part of another one, and what the server had sent for it already is lost.
fn asked_bytes(server: &Server) -> u64 {
    let mut asked = server.faults.asked.lock().unwrap().clone();
    asked.sort_unstable();
    let (mut bytes, mut until) = (0, 0);
    for (start, end) in asked {
        bytes += (end + 1).saturating_sub(start.max(until));
        until = until.max(end + 1);
    }
    bytes
}

fn hurry(server: &Server) {
    server.faults.connection_bps.store(0, Ordering::SeqCst);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_download_goes_on_on_the_chosen_drive_with_the_same_connection() {
    let two = Two::new(None).await;
    let server = server(100 * MIB, 5 * MIB).await;
    let id = two.add(&server, "a.bin", 1).await;
    two.loaded(&id, 5 * MIB).await;
    let asked = server.requests();
    let film = two.on_d("film.bin");
    two.choose(&id, &film).await.expect("choice");
    two.moved(&id, film.parent().unwrap()).await;
    two.left_first_folder().await;
    assert_eq!(names(film.parent().unwrap()), ["film.bin.ddpart"]);
    hurry(&server);
    two.is_whole(&id, &film, 100 * MIB).await;
    assert_eq!(server.requests(), asked, "a one-time link would be lost");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_moves_under_many_connections_and_a_slow_disk() {
    let two = Two::new(Some(Duration::from_millis(2))).await;
    let server = server(200 * MIB, 2 * MIB).await;
    let id = two.add(&server, "a.bin", 8).await;
    two.loaded(&id, 8 * MIB).await;
    let film = two.on_d("film.bin");
    two.choose(&id, &film).await.expect("choice");
    two.moved(&id, film.parent().unwrap()).await;
    hurry(&server);
    two.is_whole(&id, &film, 200 * MIB).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_pause_and_a_restart_it_goes_on_where_it_was_moved_to() {
    let mut two = Two::new(None).await;
    let server = server(60 * MIB, 2 * MIB).await;
    let id = two.add(&server, "a.bin", 2).await;
    two.loaded(&id, 4 * MIB).await;
    let film = two.on_d("film.bin");
    two.choose(&id, &film).await.expect("choice");
    two.moved(&id, film.parent().unwrap()).await;
    two.bed.client.pause(&id).await.expect("pause");
    two.bed.until(&id, DownloadState::Paused, LONG).await;
    let kept = two.bed.detail(&id).await.summary.downloaded_bytes;
    assert!(kept >= 2 * MIB, "{kept}");
    assert_eq!(names(&two.bed.files()), Vec::<String>::new());
    assert_eq!(names(film.parent().unwrap()), ["film.bin.ddpart"]);

    two.bed.restart().await;
    hurry(&server);
    server.faults.asked.lock().unwrap().clear();
    let resume = two.bed.client.resume(&id, ResumeRequest::default());
    resume.await.expect("resume");
    two.is_whole(&id, &film, 60 * MIB).await;
    let again = asked_bytes(&server);
    assert!(again <= 60 * MIB - kept + MIB, "it began again: {again}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_right_after_the_choice_loses_nothing() {
    let two = Two::new(Some(Duration::from_millis(5))).await;
    let server = server(60 * MIB, 4 * MIB).await;
    let id = two.add(&server, "a.bin", 2).await;
    two.loaded(&id, 6 * MIB).await;
    let film = two.on_d("film.bin");
    two.choose(&id, &film).await.expect("choice");
    two.bed.client.pause(&id).await.expect("pause");
    two.bed.until(&id, DownloadState::Paused, LONG).await;
    let kept = two.bed.detail(&id).await.summary.downloaded_bytes;
    assert!(kept >= 4 * MIB, "{kept}");

    hurry(&server);
    let resume = two.bed.client.resume(&id, ResumeRequest::default());
    resume.await.expect("resume");
    two.is_whole(&id, &film, 60 * MIB).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_that_waits_begins_on_the_chosen_drive() {
    let two = Two::new(None).await;
    let server = server(MIB, 0).await;
    let mut request = two.bed.request(&server, "a.bin", 1);
    (request.dest_dir, request.filename, request.start_paused) = (None, None, true);
    let id = two.bed.client.enqueue(&request).await.expect("add").id;
    let film = two.on_d("film.bin");
    two.choose(&id, &film).await.expect("choice");
    let resume = two.bed.client.resume(&id, ResumeRequest::default());
    resume.await.expect("resume");
    two.is_whole(&id, &film, MIB).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_after_the_move_leaves_nothing_on_either_drive() {
    let two = Two::new(None).await;
    let server = server(100 * MIB, 4 * MIB).await;
    let id = two.add(&server, "a.bin", 1).await;
    two.loaded(&id, 2 * MIB).await;
    let film = two.on_d("film.bin");
    two.choose(&id, &film).await.expect("choice");
    two.moved(&id, film.parent().unwrap()).await;
    let delete_partial = true;
    let cancel = two.bed.client.cancel(&id, CancelRequest { delete_partial });
    cancel.await.expect("cancel");
    assert_eq!(names(&two.bed.files()), Vec::<String>::new());
    assert_eq!(names(film.parent().unwrap()), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drive_without_room_is_refused_at_once() {
    let two = Two::new(None).await;
    two.drives.free.store(3 * MIB, Ordering::SeqCst);
    let server = server(20 * MIB, MIB).await;
    let id = two.add(&server, "a.bin", 1).await;
    two.loaded(&id, 100 * KIB).await;
    let refused = two.choose(&id, &two.on_d("film.bin")).await;
    let Err(IpcError::Api { code, message, .. }) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(code, ErrorCode::InsufficientDiskSpace);
    assert!(
        message.contains("needs 20.0 MiB, and 3.0 MiB are free"),
        "{}",
        message
    );
    hurry(&server);
    two.bed.until(&id, DownloadState::Completed, LONG).await;
    assert_eq!(names(&two.bed.files()), ["a.bin"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_downloads_with_one_name_and_an_old_file_all_keep_their_bytes() {
    let two = Two::new(None).await;
    let server = server(60 * MIB, 3 * MIB).await;
    let film = two.on_d("film.bin");
    let folder = film.parent().unwrap();
    std::fs::create_dir(folder).unwrap();
    std::fs::write(&film, b"old").unwrap();
    let (a, b) = (
        two.add(&server, "a.bin", 1).await,
        two.add(&server, "b.bin", 1).await,
    );
    two.loaded(&a, MIB).await;
    two.loaded(&b, MIB).await;
    let (first, second) = tokio::join!(two.choose(&a, &film), two.choose(&b, &film));
    first.expect("first");
    second.expect("second");
    for id in [&a, &b] {
        two.moved(id, folder).await;
    }
    hurry(&server);
    for id in [&a, &b] {
        two.bed.until(id, DownloadState::Completed, LONG).await;
        let path = two.bed.detail(id).await.summary.final_path.unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 60 * MIB);
    }
    assert_eq!(std::fs::read(&film).unwrap(), b"old");
    let mut left = names(folder);
    left.sort();
    assert_eq!(left, ["film (1).bin", "film (2).bin", "film.bin"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_complete_file_does_not_take_the_number_of_one_that_still_loads() {
    let two = Two::new(None).await;
    let slow = server(60 * MIB, 3 * MIB).await;
    let quick = server(60 * MIB, 3 * MIB).await;
    let film = two.on_d("film.bin");
    let folder = film.parent().unwrap();
    std::fs::create_dir(folder).unwrap();
    std::fs::write(&film, b"old").unwrap();
    let mut ids = Vec::new();
    for server in [&slow, &quick] {
        let id = two.add(server, "a.bin", 1).await;
        two.loaded(&id, MIB).await;
        two.choose(&id, &film).await.expect("choice");
        two.moved(&id, folder).await;
        ids.push(id);
    }
    // The list has the name that stays, and the second one is complete first.
    let shown = two.bed.detail(&ids[0]).await.summary.filename;
    assert_eq!(shown, "film (1).bin");
    for (server, id, name) in [
        (&quick, &ids[1], "film (2).bin"),
        (&slow, &ids[0], "film (1).bin"),
    ] {
        hurry(server);
        two.bed.until(id, DownloadState::Completed, LONG).await;
        let path = two.bed.detail(id).await.summary.final_path;
        assert_eq!(path.as_deref(), folder.join(name).to_str());
        assert_eq!(
            std::fs::metadata(folder.join(name)).unwrap().len(),
            60 * MIB
        );
    }
    let path = two.bed.detail(&ids[1]).await.summary.final_path;
    assert_eq!(path.as_deref(), folder.join("film (2).bin").to_str());
}
