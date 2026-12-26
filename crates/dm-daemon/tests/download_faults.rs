//! Everyday faults that once damaged files or stopped a download for good. Real daemon, real
//! sockets, and a small server whose behaviour depends on the path.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::{IpcClient, IpcError};
use dm_platform::{AppDirs, resolve_app_dirs};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadState, DownloadSummary, EnqueueRequest, FilePresence,
    ListFilter, PriorityMode, ResumeRequest, SettingsPatch, ShutdownRequest,
};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

const SIZE: usize = 3 * 1024 * 1024 + 77;
const PAGE: &str = "<!doctype html><html><title>Sign in</title></html>";

/// The file at `path`: every site has its own bytes.
fn content(path: &str) -> Vec<u8> {
    // The server reads its requests in lower case.
    let seed = path
        .to_lowercase()
        .bytes()
        .fold(7usize, |a, b| a * 31 % 251 + usize::from(b));
    let mut data: Vec<u8> = (0..SIZE)
        .map(|i| u8::try_from((i / 1000 + i + seed) % 251).unwrap_or(0))
        .collect();
    if path.contains("mislabelled") {
        data[..4].copy_from_slice(b"PK\x03\x04");
    }
    data
}

async fn answer(mut tcp: TcpStream, down: Arc<AtomicBool>) -> std::io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(tcp.read_u8().await?);
    }
    let head = String::from_utf8_lossy(&head).to_lowercase();
    if down.load(Ordering::SeqCst) {
        return Ok(());
    }
    let mut first = head.split_whitespace();
    let is_head = first.next() == Some("head");
    let path = first.next().unwrap_or_default().to_owned();
    if path.contains("page") {
        let body = if is_head { "" } else { PAGE };
        let text = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            PAGE.len()
        );
        return tcp.write_all(text.as_bytes()).await;
    }
    if path.contains("no-such-file") {
        return tcp
            .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .await;
    }
    if is_head && path.contains("get-only") {
        return tcp
            .write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
            .await;
    }
    let data = content(&path);
    let ranged = !path.contains("no-ranges");
    let range = head
        .lines()
        .find_map(|l| l.strip_prefix("range: bytes="))
        .and_then(|r| r.split_once('-'))
        .filter(|_| ranged)
        .map(|(a, b)| {
            let start = a.trim().parse().unwrap_or(0);
            let end = b.trim().parse().unwrap_or(SIZE - 1).min(SIZE - 1);
            (start, end)
        });
    let (start, end) = range.unwrap_or((0, SIZE - 1));
    let status = range.map_or_else(
        || "200 OK".to_owned(),
        |_| format!("206 Partial Content\r\ncontent-range: bytes {start}-{end}/{SIZE}"),
    );
    let kind = if path.contains("mislabelled") {
        "text/html"
    } else {
        "application/octet-stream"
    };
    let offer = if ranged {
        "accept-ranges: bytes\r\n"
    } else {
        ""
    };
    let length = if path.contains("no-length") {
        String::new()
    } else {
        format!("content-length: {}\r\n", end + 1 - start)
    };
    let text = format!(
        "HTTP/1.1 {status}\r\n{offer}{length}content-type: {kind}\r\netag: \"{path}\"\r\nconnection: close\r\n\r\n"
    );
    tcp.write_all(text.as_bytes()).await?;
    if is_head {
        return Ok(());
    }
    for chunk in data[start..=end].chunks(64 * 1024) {
        if down.load(Ordering::SeqCst) {
            return Ok(());
        }
        tcp.write_all(chunk).await?;
        if path.contains("slow") {
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
    }
    tcp.shutdown().await
}

struct Fixture {
    addr: SocketAddr,
    down: Arc<AtomicBool>,
    dirs: AppDirs,
    dest: TempDir,
    _root: TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let down = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&down);
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                tokio::spawn(answer(tcp, Arc::clone(&flag)));
            }
        });
        let root = TempDir::new().expect("root");
        Self {
            addr,
            down,
            dirs: resolve_app_dirs(Some(root.path()), None).expect("dirs"),
            dest: TempDir::new().expect("dest"),
            _root: root,
        }
    }

    async fn start(&self) -> (DaemonRuntime, IpcClient) {
        let mut config = DaemonConfig::from_app_dirs(self.dirs.clone());
        config.default_dest_dir = self.dest.path().to_path_buf();
        let runtime = DaemonRuntime::start(config).await.expect("start");
        let client = IpcClient::from_app_dirs(&self.dirs).expect("client");
        for _ in 0..80 {
            if client.health().await.is_ok() {
                return (runtime, client);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the daemon does not answer");
    }

    async fn add(&self, client: &IpcClient, path: &str, filename: Option<&str>) -> String {
        let request = EnqueueRequest {
            url: format!("http://{}{path}", self.addr),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: None,
            filename: filename.map(str::to_owned),
            priority_mode: PriorityMode::NormalSegmented,
            expected_checksum: None,
            proxy: None,
            max_conns: Some(2),
            max_bps: None,
            allow_private_network: true,
            start_paused: false,
            tags: Vec::new(),
            notes: None,
            allowed_hosts: None,
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        };
        client.enqueue(&request).await.expect("enqueue").id
    }
}

async fn stop(runtime: DaemonRuntime) {
    runtime.shutdown.cancel();
    runtime.wait_and_shutdown().await.expect("stop");
}

async fn wait_until(
    client: &IpcClient,
    id: &str,
    what: &str,
    done: impl Fn(&DownloadDetail) -> bool,
) -> DownloadDetail {
    // A slow disk can hold a commit back for many seconds.
    for _ in 0..2400 {
        let detail = client.get_download(id).await.expect("get");
        if done(&detail) {
            return detail;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let last = client.get_download(id).await.expect("get");
    panic!("{what}: {:?} {:?}", last.summary, last.error_message);
}

async fn wait_for(client: &IpcClient, id: &str, state: DownloadState) -> DownloadDetail {
    wait_until(client, id, &format!("{state:?}"), |d| {
        d.summary.state == state
    })
    .await
}

/// Running, with some bytes but not all.
async fn wait_for_bytes(client: &IpcClient, id: &str) {
    wait_until(client, id, "some bytes", |d| {
        d.summary.state == DownloadState::Running && d.summary.downloaded_bytes > 200_000
    })
    .await;
}

fn assert_whole(detail: &DownloadDetail, path: &str) {
    let file = detail.summary.final_path.as_deref().expect("final path");
    let (got, want) = (std::fs::read(file).expect("file"), content(path));
    let differs = got.iter().zip(&want).position(|(a, b)| a != b);
    assert!(
        got.len() == want.len() && differs.is_none(),
        "{file} is not {path}: {} bytes, differs at {differs:?}",
        got.len()
    );
}

const RESUME: ResumeRequest = ResumeRequest {
    restart_from_zero: false,
    queue: None,
    place: None,
    max_bps: None,
    seed_ratio: None,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_with_one_name_do_not_share_a_file() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let paths = [
        "/a/slow/setup.bin",
        "/z/slow/setup.bin",
        "/no-ranges/slow/Setup.bin",
    ];
    let mut ids = Vec::new();
    for path in paths {
        ids.push(fx.add(&client, path, None).await);
    }
    // One is paused and continued in between: it goes on in its own file.
    wait_for_bytes(&client, &ids[1]).await;
    client.pause(&ids[1]).await.expect("pause");
    let paused = wait_for(&client, &ids[1], DownloadState::Paused).await;
    client.resume(&ids[1], RESUME).await.expect("resume");
    for (id, path) in ids.iter().zip(paths) {
        assert_whole(&wait_for(&client, id, DownloadState::Completed).await, path);
    }
    let resumed = client.get_download(&ids[1]).await.expect("get");
    assert_eq!(resumed.summary.filename, paused.summary.filename);
    let names: Vec<_> = std::fs::read_dir(fx.dest.path())
        .expect("dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_removed_download_left_does_not_get_into_the_next_file() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let left = fx.dest.path().join("file.bin.ddpart");
    std::fs::write(&left, vec![0xEE; SIZE + 5000]).expect("write");
    // Without a length nothing else would cut the old end off.
    let path = "/no-ranges/no-length/file.bin";
    let id = fx.add(&client, path, None).await;
    let done = wait_for(&client, &id, DownloadState::Completed).await;
    assert_whole(&done, path);
    assert!(!left.exists());
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_complete_file_can_be_deleted_after_an_attempt_to_cancel_it() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let id = fx.add(&client, "/file.bin", None).await;
    let done = wait_for(&client, &id, DownloadState::Completed).await;
    let file = done.summary.final_path.expect("path");

    let refused = client
        .cancel(
            &id,
            CancelRequest {
                delete_partial: true,
            },
        )
        .await;
    assert!(
        matches!(refused, Err(IpcError::Api { status: 409, .. })),
        "{refused:?}"
    );
    let still = client.get_download(&id).await.expect("get");
    assert_eq!(still.summary.state, DownloadState::Completed);

    client.delete_download(&id, true).await.expect("delete");
    assert!(!Path::new(&file).exists());
    assert!(client.get_download(&id).await.is_err());
    stop(runtime).await;
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_cannot_be_deleted_stays_in_the_list() {
    use std::os::windows::fs::OpenOptionsExt as _;

    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let id = fx.add(&client, "/file.bin", None).await;
    let done = wait_for(&client, &id, DownloadState::Completed).await;
    let file = done.summary.final_path.expect("path");
    let open = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&file)
        .expect("open");
    let refused = client.delete_download(&id, true).await;
    assert!(
        matches!(refused, Err(IpcError::Api { status: 409, .. })),
        "{refused:?}"
    );
    assert!(client.get_download(&id).await.is_ok());
    drop(open);
    client.delete_download(&id, true).await.expect("delete");
    assert!(!Path::new(&file).exists());
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_goes_on_by_itself_when_the_network_is_back() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let paths = ["/slow/file.bin", "/no-ranges/slow/other.bin"];
    let mut ids = Vec::new();
    for path in paths {
        let id = fx.add(&client, path, None).await;
        wait_for_bytes(&client, &id).await;
        ids.push(id);
    }
    fx.down.store(true, Ordering::SeqCst);
    for id in &ids {
        let waiting = wait_for(&client, id, DownloadState::Queued).await;
        assert!(
            waiting
                .error_message
                .expect("reason")
                .contains("tries again by itself")
        );
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    fx.down.store(false, Ordering::SeqCst);
    for (id, path) in ids.iter().zip(paths) {
        assert_whole(&wait_for(&client, id, DownloadState::Completed).await, path);
    }
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_download_obeys_pause_resume_and_cancel() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    fx.down.store(true, Ordering::SeqCst);
    let mut ids = Vec::new();
    for path in ["/one.bin", "/two.bin", "/three.bin"] {
        let id = fx.add(&client, path, None).await;
        wait_until(&client, &id, "waiting", |d| {
            d.summary.state == DownloadState::Queued && d.error_message.is_some()
        })
        .await;
        ids.push(id);
    }
    client.pause(&ids[0]).await.expect("pause");
    let cancel = CancelRequest {
        delete_partial: true,
    };
    client.cancel(&ids[1], cancel).await.expect("cancel");
    fx.down.store(false, Ordering::SeqCst);
    // The user does not have to wait for the next try.
    client.resume(&ids[2], RESUME).await.expect("resume");
    wait_for(&client, &ids[2], DownloadState::Completed).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let state = |id: &str| {
        let client = client.clone();
        let id = id.to_owned();
        async move { client.get_download(&id).await.expect("get").summary.state }
    };
    assert_eq!(state(&ids[0]).await, DownloadState::Paused);
    assert_eq!(state(&ids[1]).await, DownloadState::Cancelled);
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unfinished_downloads_go_on_after_a_restart_but_paused_ones_do_not() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let one = SettingsPatch {
        max_concurrent_downloads: Some(1),
        ..SettingsPatch::default()
    };
    client.update_settings(&one).await.expect("settings");
    let paused = fx.add(&client, "/slow/paused.bin", None).await;
    wait_for_bytes(&client, &paused).await;
    client.pause(&paused).await.expect("pause");
    let running = fx.add(&client, "/slow/running.bin", None).await;
    wait_for_bytes(&client, &running).await;
    let queued = fx.add(&client, "/queued.bin", Some("my name.bin")).await;

    client
        .shutdown(ShutdownRequest::default())
        .await
        .expect("shutdown");
    runtime.wait_and_shutdown().await.expect("stop");

    let (runtime, client) = fx.start().await;
    let done = wait_for(&client, &running, DownloadState::Completed).await;
    assert_whole(&done, "/slow/running.bin");
    let done = wait_for(&client, &queued, DownloadState::Completed).await;
    assert_whole(&done, "/queued.bin");
    assert_eq!(done.summary.filename, "my name.bin");
    let still = client.get_download(&paused).await.expect("get");
    assert_eq!(still.summary.state, DownloadState::Paused);
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_allows_only_get_works() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let id = fx.add(&client, "/get-only/file.bin", None).await;
    let done = wait_for(&client, &id, DownloadState::Completed).await;
    assert_whole(&done, "/get-only/file.bin");
    assert!(done.accept_ranges);
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_cannot_be_continued_starts_again() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let path = "/no-ranges/slow/file.bin";
    let id = fx.add(&client, path, None).await;
    wait_for_bytes(&client, &id).await;
    client.pause(&id).await.expect("pause");
    wait_for(&client, &id, DownloadState::Paused).await;
    client.resume(&id, RESUME).await.expect("resume");
    let done = wait_for(&client, &id, DownloadState::Completed).await;
    assert_whole(&done, path);
    assert_eq!(done.summary.filename, "file.bin");
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_web_page_is_not_saved_as_the_file() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    for path in ["/page/setup.zip", "/page/watch?v=1"] {
        let id = fx.add(&client, path, None).await;
        let failed = wait_for(&client, &id, DownloadState::Failed).await;
        assert_eq!(failed.summary.error_code, Some(ErrorCode::InvalidUrl));
        assert!(failed.error_message.expect("reason").contains("web page"));
    }
    assert_eq!(std::fs::read_dir(fx.dest.path()).expect("dir").count(), 0);

    // Asked for by name, or a file that the server only calls a page.
    let page = fx.add(&client, "/page/watch", Some("page.html")).await;
    let done = wait_for(&client, &page, DownloadState::Completed).await;
    let saved = std::fs::read_to_string(done.summary.final_path.expect("path"));
    assert_eq!(saved.expect("read"), PAGE);
    let zip = fx.add(&client, "/mislabelled.zip", None).await;
    let done = wait_for(&client, &zip, DownloadState::Completed).await;
    assert_whole(&done, "/mislabelled.zip");
    stop(runtime).await;
}

async fn listed(client: &IpcClient, id: &str) -> DownloadSummary {
    let list = client
        .list_downloads(&ListFilter::default(), Some(50), None)
        .await
        .expect("list");
    let row = list.items.into_iter().find(|row| row.id == id);
    row.expect("in the list")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_says_why_a_download_failed_and_which_files_are_gone() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let failed = fx.add(&client, "/no-such-file.zip", None).await;
    wait_for(&client, &failed, DownloadState::Failed).await;
    assert_eq!(
        listed(&client, &failed).await.error_message.as_deref(),
        Some("The server does not have this file (HTTP 404)")
    );

    let id = fx.add(&client, "/file.bin", None).await;
    let done = wait_for(&client, &id, DownloadState::Completed).await;
    let file = done.summary.final_path.expect("path");
    let row = listed(&client, &id).await;
    assert_eq!(row.file_presence, FilePresence::Present);
    assert_eq!(row.error_message, None);
    let away = fx.dest.path().join("moved.bin");
    std::fs::rename(&file, &away).expect("move");
    let row = listed(&client, &id).await;
    assert_eq!(row.file_presence, FilePresence::Missing);
    std::fs::rename(&away, &file).expect("move back");
    let row = listed(&client, &id).await;
    assert_eq!(row.file_presence, FilePresence::Present);
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_that_is_resumed_says_when_it_has_to_wait() {
    let fx = Fixture::new().await;
    let (runtime, client) = fx.start().await;
    let one_at_a_time = SettingsPatch {
        max_concurrent_downloads: Some(1),
        ..SettingsPatch::default()
    };
    client.update_settings(&one_at_a_time).await.expect("patch");
    let waits = fx.add(&client, "/b/slow/second.bin", None).await;
    wait_for_bytes(&client, &waits).await;
    client.pause(&waits).await.expect("pause");
    wait_for(&client, &waits, DownloadState::Paused).await;
    let runs = fx.add(&client, "/a/slow/first.bin", None).await;
    wait_for_bytes(&client, &runs).await;

    client.resume(&waits, RESUME).await.expect("resume");
    assert_eq!(
        listed(&client, &waits).await.state,
        DownloadState::Queued,
        "it waits for the other one"
    );
    wait_for(&client, &runs, DownloadState::Completed).await;
    let done = wait_for(&client, &waits, DownloadState::Completed).await;
    assert_whole(&done, "/b/slow/second.bin");
    stop(runtime).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hidden_folder_of_older_versions_is_no_longer_the_default() {
    let fx = Fixture::new().await;
    let old = fx.dirs.root_dir.join("downloads");
    let chosen = fx.dirs.root_dir.join("chosen");
    for (saved, expected) in [(&old, fx.dest.path()), (&chosen, chosen.as_path())] {
        let (runtime, client) = fx.start().await;
        // Older versions stored the folder together with any other setting.
        let patch = SettingsPatch {
            default_dest_dir: Some(saved.to_string_lossy().into_owned()),
            ..SettingsPatch::default()
        };
        client.update_settings(&patch).await.expect("patch");
        stop(runtime).await;
        let (runtime, client) = fx.start().await;
        let settings = client.get_settings().await.expect("settings");
        assert_eq!(Path::new(&settings.default_dest_dir), expected);
        stop(runtime).await;
    }
}
