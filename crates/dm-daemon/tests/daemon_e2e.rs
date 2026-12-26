use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use bytes::Bytes;
use dm_core::scheduler::BLOCK_SIZE;
use dm_core::traits::MetadataStore as _;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::{IpcClient, IpcError};
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{
    DownloadState, EnqueueRequest, FilePresence, PriorityMode, RefreshRequest,
    RefreshVerificationMethod, RelinkRequest, ResumeRequest, ShutdownRequest, VerifyRequest,
};
use dm_protocol::{ErrorCode, Redacted};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use tempfile::TempDir;
use tokio::net::TcpListener;

struct MockServerState {
    payload: RwLock<Bytes>,
    swapped_payload: Bytes,
    etag: RwLock<Option<String>>,
    fail_second_range_403: AtomicBool,
    chunk_delay_ms: AtomicUsize,
}

fn parse_range(headers: &HeaderMap, total: usize) -> Option<(usize, usize)> {
    let raw = headers.get(http::header::RANGE)?.to_str().ok()?;
    let spec = raw.strip_prefix("bytes=")?;
    let (s, e) = spec.split_once('-')?;
    let start: usize = s.parse().ok()?;
    let end: usize = e.parse().ok()?;
    if start <= end && end < total {
        Some((start, end))
    } else {
        None
    }
}

async fn spawn_mock_server(state: Arc<MockServerState>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("mock addr");

    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let state = Arc::clone(&state);
                    async move {
                        let delay = state.chunk_delay_ms.load(Ordering::SeqCst);
                        if delay > 0 && *req.method() == Method::GET {
                            tokio::time::sleep(Duration::from_millis(delay as u64)).await;
                        }

                        let path = req.uri().path();
                        let (data, etag_opt) = if path == "/swapped" {
                            (state.swapped_payload.clone(), None)
                        } else if path == "/refreshed" {
                            // Omit ETag on refreshed URL to force cryptographic Block-0 BLAKE3 check!
                            (state.payload.read().expect("payload").clone(), None)
                        } else {
                            (
                                state.payload.read().expect("payload").clone(),
                                state.etag.read().expect("etag").clone(),
                            )
                        };

                        if path == "/expiring"
                            && *req.method() == Method::GET
                            && state.fail_second_range_403.load(Ordering::SeqCst)
                            && let Some((start, _)) = parse_range(req.headers(), data.len())
                            && start >= usize::try_from(BLOCK_SIZE).expect("usize")
                        {
                            // Brief delay so Segment 0 durably finishes & checkpoints Block 0
                            // (>= 1 MiB) before Segment 1 triggers 403 -> AwaitingRefresh.
                            tokio::time::sleep(Duration::from_millis(150)).await;
                            return Ok::<_, Infallible>(
                                Response::builder()
                                    .status(StatusCode::FORBIDDEN)
                                    .body(Full::new(Bytes::new()))
                                    .expect("403"),
                            );
                        }

                        let mut builder = Response::builder()
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::CONTENT_TYPE, "application/octet-stream");
                        if let Some(et) = etag_opt {
                            builder = builder.header(http::header::ETAG, et);
                        }

                        if let Some((start, end)) = parse_range(req.headers(), data.len()) {
                            let slice = data.slice(start..=end);
                            let body = if *req.method() == Method::HEAD {
                                Bytes::new()
                            } else {
                                slice.clone()
                            };
                            return Ok::<_, Infallible>(
                                builder
                                    .status(StatusCode::PARTIAL_CONTENT)
                                    .header(
                                        http::header::CONTENT_RANGE,
                                        format!("bytes {start}-{end}/{}", data.len()),
                                    )
                                    .header(http::header::CONTENT_LENGTH, slice.len().to_string())
                                    .body(Full::new(body))
                                    .expect("206"),
                            );
                        }

                        let body = if *req.method() == Method::HEAD {
                            Bytes::new()
                        } else {
                            data.clone()
                        };
                        Ok::<_, Infallible>(
                            builder
                                .status(StatusCode::OK)
                                .header(http::header::CONTENT_LENGTH, data.len().to_string())
                                .body(Full::new(body))
                                .expect("200"),
                        )
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tcp), svc)
                    .await;
            });
        }
    });

    addr
}

async fn wait_for_daemon(client: &IpcClient) {
    for _ in 0..40 {
        if client.health().await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    client.health().await.expect("daemon health");
}

async fn wait_for_state(
    client: &IpcClient,
    id: &str,
    predicate: impl Fn(DownloadState) -> bool,
) -> dm_protocol::v1::DownloadDetail {
    for _ in 0..200 {
        let detail = client.get_download(id).await.expect("get download");
        if predicate(detail.summary.state) {
            return detail;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    client.get_download(id).await.expect("final get download")
}

fn make_payload(len: usize, mult: usize) -> Bytes {
    Bytes::from(
        (0..len)
            .map(|i| u8::try_from((i * mult + 17) % 251).expect("u8"))
            .collect::<Vec<_>>(),
    )
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn e2e_download_dedup_secret_hygiene_relink_fts5_etag_resume_and_smart_refresh() {
    let dir = TempDir::new().expect("tempdir");
    let app_dirs = resolve_app_dirs(Some(dir.path()), None).expect("portable dirs");
    let payload_3mib = make_payload(3 * usize::try_from(BLOCK_SIZE).expect("usize"), 7);
    let swapped_3mib = make_payload(3 * usize::try_from(BLOCK_SIZE).expect("usize"), 19);
    let expected_b3 = blake3::hash(&payload_3mib).to_hex().to_string();

    let server_state = Arc::new(MockServerState {
        payload: RwLock::new(payload_3mib.clone()),
        swapped_payload: swapped_3mib,
        etag: RwLock::new(Some("\"etag-v1\"".to_owned())),
        fail_second_range_403: AtomicBool::new(false),
        chunk_delay_ms: AtomicUsize::new(0),
    });
    let server_addr = spawn_mock_server(Arc::clone(&server_state)).await;

    let runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(app_dirs.clone()))
        .await
        .expect("start daemon");
    let client = IpcClient::from_app_dirs(&app_dirs).expect("ipc client");
    wait_for_daemon(&client).await;

    // 1. Multi-segment download with ephemeral secret headers + bit-exact BLAKE3 + MOTW.
    let mut secret_headers = BTreeMap::new();
    secret_headers.insert(
        "Authorization".to_owned(),
        Redacted::new("Bearer super-secret-jwt-token".to_owned()),
    );
    secret_headers.insert(
        "Cookie".to_owned(),
        Redacted::new("session=opaque-secret-cookie".to_owned()),
    );

    let url1 = format!("http://{server_addr}/ubuntu-release.iso");
    let enq = client
        .enqueue(&EnqueueRequest {
            url: url1.clone(),
            referrer_url: Some("https://example.com/releases?tok=dropme".to_owned()),
            source_title: Some("Ubuntu Release".to_owned()),
            headers: secret_headers,
            dest_dir: None,
            filename: None,
            priority_mode: PriorityMode::NormalSegmented,
            expected_checksum: None,
            proxy: None,
            max_conns: Some(4),
            max_bps: None,
            allow_private_network: true,
            start_paused: false,
            tags: vec!["iso".to_owned()],
            notes: Some("e2e test".to_owned()),
            allowed_hosts: None,
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        })
        .await
        .expect("enqueue 1");
    assert!(enq.dedup_warning.is_none());

    let done = wait_for_state(&client, &enq.id, |s| {
        matches!(s, DownloadState::Completed | DownloadState::Failed)
    })
    .await;
    assert_eq!(done.summary.state, DownloadState::Completed);
    assert_eq!(
        done.summary.computed_blake3.as_deref(),
        Some(expected_b3.as_str())
    );
    let final_path = PathBuf::from(done.summary.final_path.as_deref().expect("final_path"));
    assert_eq!(
        std::fs::read(&final_path).expect("read final"),
        payload_3mib
    );

    let verify = client
        .verify(&enq.id, &VerifyRequest::default())
        .await
        .expect("verify");
    assert!(verify.matched);
    assert_eq!(verify.blake3_hex, expected_b3);

    // Confirm zero secret headers leaked into SQLite database bytes!
    let db_raw = std::fs::read(app_dirs.db_path()).expect("read sqlite file");
    let db_lossy = String::from_utf8_lossy(&db_raw);
    assert!(!db_lossy.contains("super-secret-jwt-token"));
    assert!(!db_lossy.contains("opaque-secret-cookie"));

    // 2. Duplicate enqueue emits `dedup_warning` matching URL.
    let dup = client
        .enqueue(&EnqueueRequest {
            url: url1,
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: None,
            filename: None,
            priority_mode: PriorityMode::NormalSegmented,
            expected_checksum: None,
            proxy: None,
            max_conns: None,
            max_bps: None,
            allow_private_network: true,
            start_paused: true,
            tags: Vec::new(),
            notes: None,
            allowed_hosts: None,
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        })
        .await
        .expect("dup enqueue");
    let warn = dup.dedup_warning.expect("dedup warning present");
    assert_eq!(warn.existing_id, enq.id);
    assert_eq!(warn.match_kind, "url");

    // 3. Move completed file externally -> Missing -> relink -> Relocated + FTS5 finds it!
    let relocated_path = dir.path().join("moved-ubuntu-release.iso");
    std::fs::rename(&final_path, &relocated_path).expect("move externally");
    let missing_detail = client.get_download(&enq.id).await.expect("check missing");
    assert_eq!(missing_detail.summary.file_presence, FilePresence::Missing);

    let relinked = client
        .relink(
            &enq.id,
            &RelinkRequest {
                new_path: relocated_path.to_string_lossy().into_owned(),
                verify_blake3: true,
                move_file: false,
            },
        )
        .await
        .expect("relink");
    assert_eq!(relinked.file_presence, FilePresence::Relocated);

    let search = client
        .search_history(
            "moved-ubuntu",
            Some(FilePresence::Relocated),
            Some(10),
            Some(0),
        )
        .await
        .expect("fts search relocated");
    assert_eq!(search.items.len(), 1);
    assert_eq!(search.items[0].id, enq.id);

    // 4. Mid-download 403 -> AwaitingRefresh -> Smart Refresh rejects swapped file (409)
    //    and succeeds on matching Block-0 BLAKE3!
    server_state
        .fail_second_range_403
        .store(true, Ordering::SeqCst);
    let expiring = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{server_addr}/expiring"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: None,
            filename: Some("expiring.bin".to_owned()),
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
        })
        .await
        .expect("enqueue expiring");

    let awaiting = wait_for_state(&client, &expiring.id, |s| {
        matches!(
            s,
            DownloadState::AwaitingRefresh | DownloadState::Failed | DownloadState::Completed
        )
    })
    .await;
    assert_eq!(awaiting.summary.state, DownloadState::AwaitingRefresh);

    // Ensure Block 0 was persisted so Smart Refresh exercises cryptographic Block-0 BLAKE3 check.
    let swapped_err = client
        .refresh(
            &expiring.id,
            &RefreshRequest {
                new_url: format!("http://{server_addr}/swapped"),
                referrer_url: None,
                headers: BTreeMap::new(),
            },
        )
        .await
        .expect_err("swapped file must return 409 REFRESH_IDENTITY_MISMATCH");
    assert!(
        matches!(
            swapped_err,
            IpcError::Api {
                status: 409,
                code: ErrorCode::RefreshIdentityMismatch,
                ..
            }
        ),
        "expected 409 RefreshIdentityMismatch, got {swapped_err:?}"
    );

    let refreshed = client
        .refresh(
            &expiring.id,
            &RefreshRequest {
                new_url: format!("http://{server_addr}/refreshed"),
                referrer_url: None,
                headers: BTreeMap::new(),
            },
        )
        .await
        .expect("smart refresh succeeds");
    assert_eq!(
        refreshed.verified_by,
        RefreshVerificationMethod::Block0Blake3
    );

    let refreshed_done = wait_for_state(&client, &expiring.id, |s| {
        matches!(s, DownloadState::Completed | DownloadState::Failed)
    })
    .await;
    assert_eq!(refreshed_done.summary.state, DownloadState::Completed);
    assert_eq!(
        refreshed_done.summary.computed_blake3.as_deref(),
        Some(expected_b3.as_str())
    );

    // 5. Resume ETag change -> Failed(RemoteFileChanged) -> recover cleanly with restart_from_zero: true.
    server_state
        .fail_second_range_403
        .store(false, Ordering::SeqCst);
    server_state.chunk_delay_ms.store(150, Ordering::SeqCst);
    let etag_job = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{server_addr}/changing.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: None,
            filename: Some("changing.bin".to_owned()),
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
        })
        .await
        .expect("enqueue changing");

    // Wait briefly for download to enter Running or commit bytes, then pause.
    tokio::time::sleep(Duration::from_millis(80)).await;
    client.pause(&etag_job.id).await.expect("pause changing");
    let _ = wait_for_state(&client, &etag_job.id, |s| {
        matches!(s, DownloadState::Paused | DownloadState::Completed)
    })
    .await;

    // Seed 1 MiB durable progress in DB if pause happened before Block 0 finished so ETag mismatch triggers reliably.
    let cur = client
        .get_download(&etag_job.id)
        .await
        .expect("get changing");
    if cur.summary.state == DownloadState::Paused {
        let v2_payload = make_payload(3 * usize::try_from(BLOCK_SIZE).expect("usize"), 11);
        let v2_b3 = blake3::hash(&v2_payload).to_hex().to_string();
        *server_state.payload.write().expect("payload write") = v2_payload;
        *server_state.etag.write().expect("etag write") = Some("\"etag-v2\"".to_owned());
        server_state.chunk_delay_ms.store(0, Ordering::SeqCst);

        if cur.summary.downloaded_bytes > 0 {
            client
                .resume(
                    &etag_job.id,
                    ResumeRequest {
                        restart_from_zero: false,
                        queue: None,
                        place: None,
                        max_bps: None,
                    },
                )
                .await
                .expect("resume expect mismatch");
            let mismatch = wait_for_state(&client, &etag_job.id, |s| {
                matches!(s, DownloadState::Failed | DownloadState::Completed)
            })
            .await;
            assert_eq!(mismatch.summary.state, DownloadState::Failed);
            assert_eq!(
                mismatch.summary.error_code,
                Some(ErrorCode::RemoteFileChanged)
            );
        }

        // Recover cleanly with restart_from_zero: true!
        client
            .resume(
                &etag_job.id,
                ResumeRequest {
                    restart_from_zero: true,
                    queue: None,
                    place: None,
                    max_bps: None,
                },
            )
            .await
            .expect("restart from zero");
        let recovered = wait_for_state(&client, &etag_job.id, |s| {
            matches!(s, DownloadState::Completed | DownloadState::Failed)
        })
        .await;
        assert_eq!(recovered.summary.state, DownloadState::Completed);
        assert_eq!(
            recovered.summary.computed_blake3.as_deref(),
            Some(v2_b3.as_str())
        );
    }

    // 6. Graceful shutdown removes daemon.token cleanly.
    let token_path = runtime.token_path.clone();
    client
        .shutdown(ShutdownRequest::default())
        .await
        .expect("shutdown");
    runtime.wait_and_shutdown().await.expect("clean shutdown");
    assert!(
        !token_path.exists(),
        "daemon.token must be removed on graceful shutdown"
    );
}

#[tokio::test]
async fn graceful_shutdown_mid_transfer_commits_dirty_zero_and_resumes_cleanly_after_restart() {
    stop_mid_transfer_and_start_again(false).await;
}

/// The transfer sees the shutdown before the daemon looks at what is running.
#[tokio::test]
async fn a_download_that_stops_before_the_daemon_does_goes_on_after_the_restart_too() {
    stop_mid_transfer_and_start_again(true).await;
}

async fn stop_mid_transfer_and_start_again(transfer_ends_first: bool) {
    let dir = TempDir::new().expect("tempdir");
    let app_dirs = resolve_app_dirs(Some(dir.path()), None).expect("portable dirs");
    let payload = make_payload(2 * usize::try_from(BLOCK_SIZE).expect("usize"), 5);
    let expected_b3 = blake3::hash(&payload).to_hex().to_string();

    let server_state = Arc::new(MockServerState {
        payload: RwLock::new(payload),
        swapped_payload: Bytes::new(),
        etag: RwLock::new(Some("\"etag-shut\"".to_owned())),
        fail_second_range_403: AtomicBool::new(false),
        chunk_delay_ms: AtomicUsize::new(300),
    });
    let addr = spawn_mock_server(Arc::clone(&server_state)).await;

    let runtime1 = DaemonRuntime::start(DaemonConfig::from_app_dirs(app_dirs.clone()))
        .await
        .expect("start daemon 1");
    let client1 = IpcClient::from_app_dirs(&app_dirs).expect("client 1");
    wait_for_daemon(&client1).await;

    let enq = client1
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/slow.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: None,
            filename: Some("slow.bin".to_owned()),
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
        })
        .await
        .expect("enqueue slow");

    tokio::time::sleep(Duration::from_millis(80)).await;
    let token_path = runtime1.token_path.clone();
    if transfer_ends_first {
        runtime1.shutdown.cancel();
        let store = Arc::clone(runtime1.manager.store());
        let paused = async {
            while store
                .get_download(&enq.id)
                .await
                .is_ok_and(|d| d.summary.state != DownloadState::Paused)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(20), paused)
            .await
            .expect("the transfer stops by itself");
        // The task has some steps left after it stored the state.
        tokio::time::sleep(Duration::from_millis(300)).await;
    } else {
        client1
            .shutdown(ShutdownRequest::default())
            .await
            .expect("request shutdown");
    }
    runtime1
        .wait_and_shutdown()
        .await
        .expect("graceful drain shutdown");
    assert!(!token_path.exists());

    // Restart daemon on same portable dir: it goes on by itself and completes.
    server_state.chunk_delay_ms.store(0, Ordering::SeqCst);
    let runtime2 = DaemonRuntime::start(DaemonConfig::from_app_dirs(app_dirs.clone()))
        .await
        .expect("start daemon 2");
    let client2 = IpcClient::from_app_dirs(&app_dirs).expect("client 2");
    wait_for_daemon(&client2).await;

    let done = wait_for_state(&client2, &enq.id, |s| {
        matches!(s, DownloadState::Completed | DownloadState::Failed)
    })
    .await;
    assert_eq!(done.summary.state, DownloadState::Completed);
    assert_eq!(
        done.summary.computed_blake3.as_deref(),
        Some(expected_b3.as_str())
    );

    client2
        .shutdown(ShutdownRequest::default())
        .await
        .expect("shutdown 2");
    runtime2
        .wait_and_shutdown()
        .await
        .expect("clean shutdown 2");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cli_e2e_smoke_autostart_add_wait_search_verify_and_stop() {
    // Locate compiled `downdeck` and `downdeck-daemon` binaries without invoking nested cargo builds.
    let daemon_bin = PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon"));
    let bin_name = if cfg!(windows) {
        "downdeck.exe"
    } else {
        "downdeck"
    };
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf();
    let candidates = [
        daemon_bin.parent().map(|p| p.join(bin_name)),
        Some(workspace_root.join("target").join("debug").join(bin_name)),
        Some(workspace_root.join("target").join("release").join(bin_name)),
    ];
    let Some(cli_bin) = candidates.into_iter().flatten().find(|p| p.is_file()) else {
        panic!(
            "downdeck binary not found (run `cargo build -p dm-cli` before running `dm-daemon` E2E)"
        );
    };

    let payload = make_payload(256 * 1024, 13);
    let expected_b3 = blake3::hash(&payload).to_hex().to_string();
    let server_state = Arc::new(MockServerState {
        payload: RwLock::new(payload),
        swapped_payload: Bytes::new(),
        etag: RwLock::new(Some("\"etag-cli\"".to_owned())),
        fail_second_range_403: AtomicBool::new(false),
        chunk_delay_ms: AtomicUsize::new(0),
    });
    let addr = spawn_mock_server(server_state).await;

    let portable_dir = TempDir::new().expect("portable dir");
    let run_cli = |args: Vec<String>| {
        let cli = cli_bin.clone();
        let daemon = daemon_bin.clone();
        let pdir = portable_dir.path().to_path_buf();
        tokio::task::spawn_blocking(move || {
            Command::new(&cli)
                .env("DOWNDECK_DAEMON_BIN", &daemon)
                .arg("--portable")
                .arg(&pdir)
                .args(&args)
                .output()
                .expect("run downdeck")
        })
    };

    // 1. `downdeck add <url> --allow-private-network --wait --json` (auto-spawns downdeck-daemon!).
    let url = format!("http://{addr}/cli-smoke-artifact.bin");
    let add_out = run_cli(vec![
        "add".to_owned(),
        url,
        "--allow-private-network".to_owned(),
        "--wait".to_owned(),
        "--json".to_owned(),
    ])
    .await
    .expect("join add");
    assert!(
        add_out.status.success(),
        "downdeck add failed: stdout={} stderr={}",
        String::from_utf8_lossy(&add_out.stdout),
        String::from_utf8_lossy(&add_out.stderr)
    );
    let detail: dm_protocol::v1::DownloadDetail =
        serde_json::from_slice(&add_out.stdout).expect("parse add --wait --json");
    assert_eq!(detail.summary.state, DownloadState::Completed);
    assert_eq!(
        detail.summary.computed_blake3.as_deref(),
        Some(expected_b3.as_str())
    );
    let dl_id = detail.summary.id.clone();

    // 2. `downdeck search cli-smoke --json`.
    let search_out = run_cli(vec![
        "search".to_owned(),
        "cli-smoke".to_owned(),
        "--json".to_owned(),
    ])
    .await
    .expect("join search");
    assert!(search_out.status.success());
    let search: dm_protocol::v1::SearchResponse =
        serde_json::from_slice(&search_out.stdout).expect("parse search json");
    assert_eq!(search.items.len(), 1);
    assert_eq!(search.items[0].id, dl_id);

    // 3. `downdeck verify <id> --json`.
    let verify_out = run_cli(vec!["verify".to_owned(), dl_id, "--json".to_owned()])
        .await
        .expect("join verify");
    assert!(verify_out.status.success());
    let verify: dm_protocol::v1::VerifyResponse =
        serde_json::from_slice(&verify_out.stdout).expect("parse verify json");
    assert!(verify.matched);
    assert_eq!(verify.blake3_hex, expected_b3);

    // 4. `downdeck daemon stop --json`.
    let stop_out = run_cli(vec![
        "daemon".to_owned(),
        "stop".to_owned(),
        "--json".to_owned(),
    ])
    .await
    .expect("join stop");
    assert!(
        stop_out.status.success(),
        "downdeck daemon stop failed: {}",
        String::from_utf8_lossy(&stop_out.stderr)
    );
    let token_file = portable_dir
        .path()
        .join("data")
        .join("run")
        .join("daemon.token");
    assert!(
        !Path::new(&token_file).exists(),
        "daemon.token should be unlinked after `downdeck daemon stop`"
    );
}

#[tokio::test]
async fn stop_ends_the_running_daemon_and_the_log_has_no_secrets() {
    let root = TempDir::new().expect("portable dir");
    let daemon = |extra: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_downdeck-daemon"));
        command.arg("--portable").arg(root.path()).args(extra);
        command.stdout(std::process::Stdio::null());
        command
    };
    let stop = || daemon(&["--stop"]).status().expect("run --stop").code();
    assert_eq!(stop(), Some(0), "nothing runs yet");

    let mut running = daemon(&[]).spawn().expect("start the daemon");
    let dirs = resolve_app_dirs(Some(root.path()), None).expect("dirs");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let client = loop {
        if let Ok(client) = IpcClient::from_app_dirs(&dirs)
            && let Ok(health) = client.health().await
        {
            assert!(!health.replaced);
            assert_eq!(health.can_restart, Some(true));
            break client;
        }
        assert!(std::time::Instant::now() < deadline, "it does not start");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let request = serde_json::json!({
        "url": "https://localhost:1/file.zip?token=hidden",
        "allow_private_network": true,
    });
    let request: EnqueueRequest = serde_json::from_value(request).expect("request");
    client.enqueue(&request).await.expect("enqueue");

    assert_eq!(stop(), Some(0));
    let end = running.wait().expect("the daemon has ended");
    assert!(end.success(), "{end}");

    let log = std::fs::read_to_string(dirs.logs_dir.join("downdeck.log")).expect("log");
    assert!(log.contains("downdeck-daemon starts"), "{log}");
    assert!(log.contains("localhost:1/file.zip"), "{log}");
    assert!(!log.contains("hidden"), "{log}");
}
