//! Phase 7 M7.1: native stream jobs through a real daemon process: keys never reach disk, a
//! killed daemon fetches only what is missing, and refused streams create nothing.

use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aws_lc_rs::cipher::{AES_128, EncryptionContext, PaddedBlockEncryptingKey, UnboundCipherKey};
use aws_lc_rs::iv::FixedLength;
use bytes::Bytes;
use dm_ipc::{IpcClient, IpcError};
use dm_platform::resolve_app_dirs;
use dm_postproc::sidecars::{SidecarKind, SidecarManager, SidecarVariant};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadState, EnqueueRequest, ListFilter, MediaEnqueueRequest,
    ResumeRequest, StreamEnqueueRequest, StreamInspectRequest,
};
use http::{Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use tempfile::TempDir;
use tokio::net::TcpListener;

const KEY_ONE: &[u8; 16] = b"DOWNDECKMARKER01";
const KEY_TWO: &[u8; 16] = b"DOWNDECKMARKER02";
const SEGMENTS: usize = 40;

// ---------------------------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------------------------

/// `frames` ADTS frames (`48 kHz` stereo `AAC-LC`) of `payload` bytes each.
fn audio_segment(index: usize, frames: usize, payload: usize) -> Vec<u8> {
    let length = payload + 7;
    let mut frame = vec![0xFF, 0xF1, 0x4C, 0x80, 0, 0x1F, 0xFC];
    frame[3] |= u8::try_from((length >> 11) & 0x3).expect("length");
    frame[4] = u8::try_from((length >> 3) & 0xFF).expect("length");
    frame[5] |= u8::try_from((length & 0x7) << 5).expect("length");
    frame.resize(length, u8::try_from(index % 251).expect("fill"));
    frame.repeat(frames)
}

fn encrypt(key: &[u8; 16], iv: [u8; 16], data: &[u8]) -> Vec<u8> {
    let unbound = UnboundCipherKey::new(&AES_128, key).expect("key");
    let key = PaddedBlockEncryptingKey::cbc_pkcs7(unbound).expect("cbc");
    let mut buffer = data.to_vec();
    key.less_safe_encrypt(&mut buffer, EncryptionContext::Iv128(FixedLength::from(iv)))
        .expect("encrypt");
    buffer
}

fn playlist(tag_before: impl Fn(usize) -> String, ended: bool) -> String {
    let mut out = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n".to_owned();
    for i in 0..SEGMENTS {
        out.push_str(&tag_before(i));
        let _ = write!(out, "#EXTINF:4.0,\ns{i}.aac\n");
    }
    if ended {
        out.push_str("#EXT-X-ENDLIST\n");
    }
    out
}

#[derive(Default)]
struct Site {
    files: Mutex<HashMap<String, Bytes>>,
    requests: Mutex<HashMap<String, usize>>,
    /// Segments from [`SEGMENTS`]` / 2` on do not answer while this is set.
    stall: AtomicBool,
}

impl Site {
    fn put(&self, path: &str, body: impl Into<Bytes>) {
        self.files
            .lock()
            .expect("files")
            .insert(path.to_owned(), body.into());
    }

    fn requests(&self, path: &str) -> usize {
        self.requests
            .lock()
            .expect("requests")
            .get(path)
            .copied()
            .unwrap_or(0)
    }

    async fn answer(&self, path: String, range: Option<String>) -> Response<Full<Bytes>> {
        *self
            .requests
            .lock()
            .expect("requests")
            .entry(path.clone())
            .or_default() += 1;
        let late = path
            .strip_prefix("/s")
            .and_then(|p| p.strip_suffix(".aac"))
            .and_then(|n| n.parse::<usize>().ok())
            .is_some_and(|n| n >= SEGMENTS / 2);
        while late && self.stall.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let body = self.files.lock().expect("files").get(&path).cloned();
        let Some(body) = body else {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Full::new(Bytes::new()))
                .expect("response");
        };
        // `bytes=a-b` and `bytes=a-`, so that a plain download of the same site can use ranges.
        let asked = range
            .as_deref()
            .and_then(|r| r.strip_prefix("bytes="))
            .and_then(|r| r.split_once('-'))
            .and_then(|(a, b)| {
                let last = body.len().checked_sub(1)?;
                let start = a.parse::<usize>().ok()?;
                let end = b.parse::<usize>().map_or(last, |e| e.min(last));
                (start <= end).then_some((start, end))
            });
        let response = Response::builder()
            .header("accept-ranges", "bytes")
            .header("etag", "\"fixture\"");
        match asked {
            Some((start, end)) => response
                .status(StatusCode::PARTIAL_CONTENT)
                .header(
                    "content-range",
                    format!("bytes {start}-{end}/{}", body.len()),
                )
                .body(Full::new(body.slice(start..=end))),
            None => response.body(Full::new(body)),
        }
        .expect("response")
    }
}

async fn serve(site: Arc<Site>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let site = Arc::clone(&site);
            tokio::spawn(async move {
                let service = service_fn(move |request: Request<Incoming>| {
                    let site = Arc::clone(&site);
                    async move {
                        let path = request.uri().path().to_owned();
                        let range = request
                            .headers()
                            .get("range")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        Ok::<_, Infallible>(site.answer(path, range).await)
                    }
                });
                let _ = Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tcp), service)
                    .await;
            });
        }
    });
    address
}

/// A clear audio-only stream of `SEGMENTS` segments; returns the media bytes of one.
fn clear_stream(site: &Site, frames: usize, payload: usize) -> usize {
    site.put("/index.m3u8", playlist(|_| String::new(), true));
    for i in 0..SEGMENTS {
        site.put(&format!("/s{i}.aac"), audio_segment(i, frames, payload));
    }
    (payload + 7) * frames
}

struct Daemon {
    child: Child,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn start_daemon(portable: &Path, log: &Path) -> (Daemon, IpcClient) {
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .expect("log file");
    let child = Command::new(PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon")))
        .arg("--portable")
        .arg(portable)
        .env("RUST_LOG", "debug")
        .stdin(Stdio::null())
        .stdout(log.try_clone().expect("log"))
        .stderr(log)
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

async fn wait_for(
    client: &IpcClient,
    id: &str,
    what: &str,
    ready: impl Fn(&DownloadDetail) -> bool,
) -> DownloadDetail {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let detail = client.get_download(id).await.expect("get_download");
        if ready(&detail) {
            return detail;
        }
        assert!(
            detail.summary.state != DownloadState::Failed,
            "failed while waiting for {what}: {:?}",
            detail.error_message
        );
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn completed(client: &IpcClient, id: &str) -> DownloadDetail {
    wait_for(client, id, "completion", |d| {
        d.summary.state == DownloadState::Completed
    })
    .await
}

struct Bed {
    root: TempDir,
    portable: PathBuf,
    dest: PathBuf,
    log: PathBuf,
    site: Arc<Site>,
    address: SocketAddr,
}

impl Bed {
    /// The bytes of the segments that the database calls complete.
    fn stored_bytes(&self, id: &str) -> i64 {
        let dirs = resolve_app_dirs(Some(&self.portable), None).expect("dirs");
        let db = rusqlite::Connection::open_with_flags(
            dirs.db_path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("open the database");
        db.busy_timeout(Duration::from_secs(5)).expect("busy");
        db.query_row(
            "SELECT COALESCE(SUM(bytes), 0) FROM stream_segments WHERE download_id = ?1",
            [id],
            |row| row.get::<_, i64>(0),
        )
        .expect("sum")
    }

    async fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        let portable = dir.path().join("portable");
        let dest = dir.path().join("out");
        std::fs::create_dir_all(&dest).expect("dest");
        let site = Arc::new(Site::default());
        let address = serve(Arc::clone(&site)).await;
        Self {
            portable,
            dest,
            log: dir.path().join("daemon.log"),
            root: dir,
            site,
            address,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    fn request(&self, url: String, name: &str) -> StreamEnqueueRequest {
        StreamEnqueueRequest {
            url,
            allow_private_network: true,
            dest_dir: Some(self.dest.to_string_lossy().into_owned()),
            filename: Some(name.to_owned()),
            ..StreamEnqueueRequest::default()
        }
    }

    fn staging_folders(&self) -> usize {
        std::fs::read_dir(&self.dest)
            .expect("dest")
            .filter(|e| {
                let name = e.as_ref().expect("entry").file_name();
                name.to_string_lossy().ends_with(".stream")
            })
            .count()
    }
}

/// Every file below `folder` that holds `needle`.
fn files_holding(folder: &Path, needle: &[u8]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).expect("read_dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            found.extend(files_holding(&path, needle));
        } else if let Ok(data) = std::fs::read(&path)
            && data.windows(needle.len()).any(|w| w == needle)
        {
            found.push(path);
        }
    }
    found
}

fn box_order(file: &[u8]) -> Vec<[u8; 4]> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while let Some(head) = file.get(at..at + 8) {
        let mut size = u64::from(u32::from_be_bytes(head[..4].try_into().expect("size")));
        out.push(head[4..].try_into().expect("type"));
        if size == 1 {
            let large = file.get(at + 8..at + 16).expect("64-bit size");
            size = u64::from_be_bytes(large.try_into().expect("size"));
        }
        assert!(size >= 8, "unexpected box size {size}");
        at += usize::try_from(size).expect("size");
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn an_encrypted_stream_is_saved_and_leaves_no_key_behind() {
    let bed = Bed::new().await;
    let tag = |i: usize| match i {
        0 => "#EXT-X-KEY:METHOD=AES-128,URI=\"one.key\",IV=0x00000000000000000000000000000001\n"
            .to_owned(),
        // No IV: the media sequence number is used.
        20 => "#EXT-X-KEY:METHOD=AES-128,URI=\"two.key\"\n".to_owned(),
        _ => String::new(),
    };
    bed.site.put("/index.m3u8", playlist(tag, true));
    bed.site.put("/one.key", &KEY_ONE[..]);
    bed.site.put("/two.key", &KEY_TWO[..]);
    for i in 0..SEGMENTS {
        let clear = audio_segment(i, 50, 200);
        let body = if i < 20 {
            encrypt(KEY_ONE, 1u128.to_be_bytes(), &clear)
        } else {
            encrypt(KEY_TWO, (i as u128).to_be_bytes(), &clear)
        };
        bed.site.put(&format!("/s{i}.aac"), body);
    }
    // Stall half way so that the job is interrupted and resumed once.
    bed.site.stall.store(true, Ordering::SeqCst);
    let (_daemon, client) = start_daemon(&bed.portable, &bed.log).await;
    let url = bed.url("/index.m3u8?token=QUERYSECRET");

    let inspection = client
        .inspect_stream(&StreamInspectRequest {
            url: url.clone(),
            allow_private_network: true,
            ..StreamInspectRequest::default()
        })
        .await
        .expect("inspect");
    assert!(inspection.supported, "{:?}", inspection.reason);
    assert_eq!(inspection.duration_ms, Some(160_000));

    // Created paused: nothing is downloaded until it is resumed.
    let mut request = bed.request(url, "saved.mp4");
    request.start_paused = true;
    let created = client.enqueue_stream(&request).await.expect("enqueue");
    assert_eq!(created.state, DownloadState::Paused);
    let id = created.id;
    assert_eq!(bed.site.requests("/s0.aac"), 0);
    client
        .resume(&id, ResumeRequest::default())
        .await
        .expect("start");
    wait_for(&client, &id, "half the segments", |d| {
        d.summary.downloaded_bytes > 0 && bed.site.requests("/s20.aac") > 0
    })
    .await;
    client.pause(&id).await.expect("pause");
    // The answer comes after 3 s at the latest. A slow disk may still be busy then.
    wait_for(&client, &id, "the pause", |d| {
        d.summary.state == DownloadState::Paused
    })
    .await;
    bed.site.stall.store(false, Ordering::SeqCst);
    client
        .resume(&id, ResumeRequest::default())
        .await
        .expect("resume");
    let done = completed(&client, &id).await;

    let path = bed.dest.join("saved.mp4");
    let file = std::fs::read(&path).expect("output");
    let order = box_order(&file);
    let position = |kind: &[u8; 4]| order.iter().position(|b| b == kind);
    assert!(position(b"moov") < position(b"mdat"), "{order:?}");
    assert_eq!(done.summary.total_bytes, Some(file.len() as u64));
    assert_eq!(
        done.summary.computed_blake3.as_deref(),
        Some(blake3::hash(&file).to_hex().as_str())
    );
    assert_eq!(bed.staging_folders(), 0);
    #[cfg(windows)]
    {
        let mut mark = path.into_os_string();
        mark.push(":Zone.Identifier");
        let mark = std::fs::read_to_string(mark).expect("download mark");
        assert!(mark.contains("ZoneId=3"), "{mark}");
        assert!(mark.contains("/index.m3u8"), "{mark}");
        assert!(!mark.contains("QUERYSECRET"), "{mark}");
    }

    // Database, journal, shared memory, daemon log (at debug level) and the output folder.
    for key in [KEY_ONE, KEY_TWO] {
        assert_eq!(files_holding(bed.root.path(), key), Vec::<PathBuf>::new());
        let mut hex = String::new();
        for byte in key {
            let _ = write!(hex, "{byte:02x}");
        }
        assert_eq!(
            files_holding(bed.root.path(), hex.as_bytes()),
            Vec::<PathBuf>::new()
        );
    }
    assert!(std::fs::metadata(&bed.log).expect("log").len() > 0);
}

#[tokio::test]
async fn a_daemon_killed_while_downloading_fetches_only_the_missing_segments() {
    let bed = Bed::new().await;
    let segment = clear_stream(&bed.site, 20, 500);
    bed.site.stall.store(true, Ordering::SeqCst);
    let (daemon, client) = start_daemon(&bed.portable, &bed.log).await;
    let id = client
        .enqueue_stream(&bed.request(bed.url("/index.m3u8"), "resumed.mp4"))
        .await
        .expect("enqueue")
        .id;
    let half = (segment * SEGMENTS / 2) as u64;
    wait_for(&client, &id, "the first half", |d| {
        d.summary.downloaded_bytes == half
    })
    .await;
    // Bytes count as soon as they arrive. The database has only what is safe on the disk.
    let deadline = Instant::now() + Duration::from_secs(20);
    while bed.stored_bytes(&id).cast_unsigned() < half {
        assert!(Instant::now() < deadline, "the first half was not stored");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(daemon);

    bed.site.stall.store(false, Ordering::SeqCst);
    let (_daemon, client) = start_daemon(&bed.portable, &bed.log).await;
    let recovered = client.get_download(&id).await.expect("row");
    assert!(recovered.summary.downloaded_bytes >= half);
    completed(&client, &id).await;

    for i in 0..SEGMENTS / 2 {
        assert_eq!(bed.site.requests(&format!("/s{i}.aac")), 1, "segment {i}");
    }
    assert!(bed.dest.join("resumed.mp4").is_file());
    assert_eq!(bed.staging_folders(), 0);
}

#[tokio::test]
async fn a_daemon_killed_while_assembling_finishes_without_downloading_again() {
    let bed = Bed::new().await;
    // About 96 MB, so that assembly lasts long enough to be interrupted.
    clear_stream(&bed.site, 300, 8_000);
    let (daemon, client) = start_daemon(&bed.portable, &bed.log).await;
    let id = client
        .enqueue_stream(&bed.request(bed.url("/index.m3u8"), "assembled.mp4"))
        .await
        .expect("enqueue")
        .id;
    wait_for(&client, &id, "assembly", |d| {
        d.summary.state == DownloadState::Finalizing
    })
    .await;
    drop(daemon);
    let target = bed.dest.join("assembled.mp4");
    assert!(!target.exists(), "no file may appear under the target name");

    let (_daemon, client) = start_daemon(&bed.portable, &bed.log).await;
    let done = completed(&client, &id).await;

    for i in 0..SEGMENTS {
        assert_eq!(bed.site.requests(&format!("/s{i}.aac")), 1, "segment {i}");
    }
    let file = std::fs::read(&target).expect("output");
    assert_eq!(
        done.summary.computed_blake3.as_deref(),
        Some(blake3::hash(&file).to_hex().as_str())
    );
    assert_eq!(bed.staging_folders(), 0);
}

#[tokio::test]
async fn cancel_and_delete_remove_the_staging_folder() {
    let bed = Bed::new().await;
    clear_stream(&bed.site, 20, 500);
    bed.site.stall.store(true, Ordering::SeqCst);
    let (_daemon, client) = start_daemon(&bed.portable, &bed.log).await;
    for delete in [false, true] {
        let id = client
            .enqueue_stream(&bed.request(bed.url("/index.m3u8"), "gone.mp4"))
            .await
            .expect("enqueue")
            .id;
        wait_for(&client, &id, "a segment", |d| {
            d.summary.downloaded_bytes > 0
        })
        .await;
        assert_eq!(bed.staging_folders(), 1);
        if delete {
            client.delete_download(&id, false).await.expect("delete");
        } else {
            client
                .cancel(
                    &id,
                    CancelRequest {
                        delete_partial: true,
                    },
                )
                .await
                .expect("cancel");
        }
        // With a slow disk, the last write ends after the answer, and the folder goes then.
        let deadline = Instant::now() + Duration::from_secs(60);
        while bed.staging_folders() > 0 {
            assert!(
                Instant::now() < deadline,
                "the folder stayed, delete={delete}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    assert!(!bed.dest.join("gone.mp4").exists());
}

#[tokio::test]
async fn refused_streams_create_no_download() {
    let bed = Bed::new().await;
    bed.site.put(
        "/drm.m3u8",
        playlist(
            |i| {
                if i == 0 {
                    "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://k\",KEYFORMAT=\"com.apple.streamingkeydelivery\"\n"
                        .to_owned()
                } else {
                    String::new()
                }
            },
            true,
        ),
    );
    bed.site
        .put("/live.m3u8", playlist(|_| String::new(), false));
    bed.site.put(
        "/huge.m3u8",
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000000000000\nindex.m3u8\n",
    );
    clear_stream(&bed.site, 2, 100);
    let (_daemon, client) = start_daemon(&bed.portable, &bed.log).await;

    for path in ["/drm.m3u8", "/live.m3u8"] {
        let inspection = client
            .inspect_stream(&StreamInspectRequest {
                url: bed.url(path),
                allow_private_network: true,
                ..StreamInspectRequest::default()
            })
            .await
            .expect("inspect");
        assert!(!inspection.supported, "{path}");
        assert!(inspection.reason.is_some(), "{path}");
        assert_eq!(inspection.drm_protected, path == "/drm.m3u8", "{path}");
        let refused = client
            .enqueue_stream(&bed.request(bed.url(path), "no.mp4"))
            .await;
        assert!(
            matches!(&refused, Err(IpcError::Api { status: 422, .. })),
            "{path}: {refused:?}"
        );
    }
    let refused = client
        .enqueue_stream(&bed.request(bed.url("/huge.m3u8"), "huge.mp4"))
        .await;
    assert!(
        matches!(
            &refused,
            Err(IpcError::Api {
                code: ErrorCode::InsufficientDiskSpace,
                ..
            })
        ),
        "{refused:?}"
    );
    // Without the opt-in the loopback address is refused like for any download.
    let mut request = bed.request(bed.url("/index.m3u8"), "private.mp4");
    request.allow_private_network = false;
    let refused = client.enqueue_stream(&request).await;
    assert!(
        matches!(
            &refused,
            Err(IpcError::Api {
                code: ErrorCode::SsrfBlocked,
                ..
            })
        ),
        "{refused:?}"
    );

    let list = client
        .list_downloads(&ListFilter::default(), Some(10), None)
        .await
        .expect("list");
    assert_eq!(list.items.len(), 0);
    assert_eq!(bed.site.requests("/s0.aac"), 0);
}

/// Task 2.7: neither stream route starts an approved program. The last part shows that the
/// approved stand-in does leave its mark when something starts it.
#[tokio::test]
async fn stream_routes_start_no_program() {
    let bed = Bed::new().await;
    clear_stream(&bed.site, 2, 100);
    let mark = bed.root.path().join("program-was-started");
    let program = bed.root.path().join(if cfg!(windows) {
        "yt-dlp.cmd"
    } else {
        "yt-dlp"
    });
    std::fs::write(
        &program,
        if cfg!(windows) {
            format!("@echo x> \"{}\"\r\n", mark.display())
        } else {
            format!("#!/bin/sh\necho x > '{}'\n", mark.display())
        },
    )
    .expect("program");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }
    let dirs = resolve_app_dirs(Some(&bed.portable), None).expect("dirs");
    let sidecars = SidecarManager::new(dirs.root_dir.join("sidecars"));
    for (kind, version) in [
        (SidecarKind::YtDlp, Some("2026.12.12")),
        (SidecarKind::Ffmpeg, None),
    ] {
        sidecars
            .approve_system_path(
                kind,
                &program,
                SidecarVariant::Upstream,
                version.map(str::to_owned),
            )
            .expect("approve");
    }
    let (_daemon, client) = start_daemon(&bed.portable, &bed.log).await;

    let url = bed.url("/index.m3u8");
    let inspection = client
        .inspect_stream(&StreamInspectRequest {
            url: url.clone(),
            allow_private_network: true,
            ..StreamInspectRequest::default()
        })
        .await
        .expect("inspect");
    assert!(inspection.supported, "{:?}", inspection.reason);
    let created = client
        .enqueue_stream(&bed.request(url.clone(), "saved.mp4"))
        .await
        .expect("enqueue");
    completed(&client, &created.id).await;
    // Neither does a stream that cannot be saved: it is refused with the reason.
    bed.site
        .put("/live.m3u8", playlist(|_| String::new(), false));
    let live = bed.url("/live.m3u8");
    let inspection = client
        .inspect_stream(&StreamInspectRequest {
            url: live.clone(),
            allow_private_network: true,
            ..StreamInspectRequest::default()
        })
        .await
        .expect("inspect");
    assert!(!inspection.supported && inspection.reason.is_some());
    let refused = client.enqueue_stream(&bed.request(live, "live.mp4")).await;
    assert!(
        matches!(&refused, Err(IpcError::Api { status: 422, .. })),
        "{refused:?}"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!mark.exists(), "a stream route started a program");

    client
        .enqueue_media(&MediaEnqueueRequest {
            url: "https://example.com/video".to_owned(),
            dest_dir: Some(bed.dest.to_string_lossy().into_owned()),
            filename: Some("other.mp4".to_owned()),
            format_selector: None,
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
        .expect("media job");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !mark.exists() {
        assert!(Instant::now() < deadline, "the stand-in never ran");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Task 1.11: fetching a stream is at least 90 % as fast as a plain download of the same bytes
/// from the same server. Ignored by default because it writes about 3.6 GB; run it in release:
/// `cargo test -p dm-daemon --release --test m71_streams throughput -- --ignored --nocapture`
#[tokio::test]
#[ignore = "writes 3.6 GB"]
async fn throughput_is_close_to_a_plain_download() {
    const ROUNDS: usize = 7;
    let bed = Bed::new().await;
    let segment = clear_stream(&bed.site, 800, 8_000);
    let whole: Vec<u8> = (0..SEGMENTS)
        .flat_map(|i| audio_segment(i, 800, 8_000))
        .collect();
    let total = whole.len();
    assert_eq!(total, segment * SEGMENTS);
    bed.site.put("/plain.bin", whole);
    let (_daemon, client) = start_daemon(&bed.portable, &bed.log).await;
    let fetched = |d: &DownloadDetail| {
        matches!(
            d.summary.state,
            DownloadState::Verifying | DownloadState::Finalizing | DownloadState::Completed
        )
    };

    let (mut plain, mut stream) = (Vec::new(), Vec::new());
    // One round takes about half a second, and single rounds differ by more than 10 %.
    for round in 0..ROUNDS {
        let request: EnqueueRequest = serde_json::from_value(serde_json::json!({
            "url": bed.url("/plain.bin"),
            "dest_dir": bed.dest.to_string_lossy(),
            "filename": format!("plain{round}.bin"),
            "allow_private_network": true,
        }))
        .expect("request");
        let started = Instant::now();
        let id = client.enqueue(&request).await.expect("enqueue").id;
        wait_for(&client, &id, "the plain download", fetched).await;
        plain.push(started.elapsed());
        completed(&client, &id).await;
        client.delete_download(&id, true).await.expect("delete");

        let request = bed.request(bed.url("/index.m3u8"), &format!("stream{round}.mp4"));
        let started = Instant::now();
        let id = client.enqueue_stream(&request).await.expect("enqueue").id;
        wait_for(&client, &id, "the segments", fetched).await;
        stream.push(started.elapsed());
        completed(&client, &id).await;
        client.delete_download(&id, true).await.expect("delete");
    }
    plain.sort();
    stream.sort();
    #[allow(clippy::cast_precision_loss)] // a speed for a report
    let speed = |d: Duration| total as f64 / 1e6 / d.as_secs_f64();
    let (plain, stream) = (speed(plain[ROUNDS / 2]), speed(stream[ROUNDS / 2]));
    println!(
        "{total} bytes, median of {ROUNDS}: plain {plain:.0} MB/s, stream {stream:.0} MB/s = {:.0} %",
        100.0 * stream / plain
    );
    assert!(stream >= 0.9 * plain, "stream fetching is too slow");
}

/// The ids that an inspection returns select what is saved; without one it is the best quality.
#[tokio::test]
async fn the_chosen_quality_is_saved_and_the_best_one_without_a_choice() {
    let bed = Bed::new().await;
    clear_stream(&bed.site, 2, 100);
    bed.site.put(
        "/better.m3u8",
        "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\nbetter.aac\n#EXT-X-ENDLIST\n",
    );
    bed.site.put("/better.aac", audio_segment(0, 2, 200));
    bed.site.put(
        "/master.m3u8",
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=64000\nindex.m3u8\n\
         #EXT-X-STREAM-INF:BANDWIDTH=256000\nbetter.m3u8\n",
    );
    let (_daemon, client) = start_daemon(&bed.portable, &bed.log).await;
    let url = bed.url("/master.m3u8");
    let inspection = client
        .inspect_stream(&StreamInspectRequest {
            url: url.clone(),
            allow_private_network: true,
            ..StreamInspectRequest::default()
        })
        .await
        .expect("inspect");
    let small = inspection
        .variants
        .iter()
        .find(|v| v.bandwidth == Some(64_000))
        .expect("the small one");

    let mut request = bed.request(url.clone(), "chosen.mp4");
    request.variant_id = Some(small.id);
    let created = client.enqueue_stream(&request).await.expect("enqueue");
    completed(&client, &created.id).await;
    assert_eq!(bed.site.requests("/s0.aac"), 1);
    assert_eq!(bed.site.requests("/better.aac"), 0);

    let created = client
        .enqueue_stream(&bed.request(url.clone(), "best.mp4"))
        .await
        .expect("enqueue");
    completed(&client, &created.id).await;
    assert_eq!(bed.site.requests("/s0.aac"), 1);
    assert_eq!(bed.site.requests("/better.aac"), 1);

    request.variant_id = Some(99);
    let refused = client.enqueue_stream(&request).await;
    assert!(
        matches!(
            &refused,
            Err(IpcError::Api {
                status: 400..=422,
                ..
            })
        ),
        "{refused:?}"
    );
}
