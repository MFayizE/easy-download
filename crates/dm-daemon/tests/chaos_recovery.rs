use std::collections::BTreeMap;
use std::convert::Infallible;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use dm_core::error::StorageError;
use dm_core::scheduler::BLOCK_SIZE;
use dm_core::traits::StorageBackend;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::IpcClient;
use dm_platform::{FileSystemKind, PlatformError, VolumeInfo, resolve_app_dirs};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    DownloadState, EnqueueRequest, PriorityMode, ResumeRequest, ShutdownRequest,
};
use dm_storage::OsFinalizeHooks;
use dm_storage::storage::{CoalescedPositionedStorage, VolumeProber};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[allow(clippy::cast_possible_truncation)]
fn make_fixture(len: usize, seed: u64) -> Bytes {
    let mut state = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut buf = Vec::with_capacity(len);
    for i in 0..len {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        buf.push(((state >> 33) as u8) ^ ((i as u8).wrapping_mul(31)));
    }
    Bytes::from(buf)
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn file_hashes(path: &Path) -> (String, String) {
    let mut file = std::fs::File::open(path).expect("open finalized file");
    let mut blake = blake3::Hasher::new();
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf).expect("read finalized file");
        if n == 0 {
            break;
        }
        blake.update(&buf[..n]);
        sha.update(&buf[..n]);
    }
    let sha_digest = sha.finalize();
    let mut sha_hex = String::with_capacity(sha_digest.len() * 2);
    for b in sha_digest {
        use std::fmt::Write as _;
        let _ = write!(&mut sha_hex, "{b:02x}");
    }
    (blake.finalize().to_hex().to_string(), sha_hex)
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

struct ActiveGuard(Option<Arc<AtomicUsize>>);
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        if let Some(ref c) = self.0 {
            c.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

fn streamed_body(
    slice: Bytes,
    chunk_size: usize,
    chunk_delay: Duration,
    guard: Option<ActiveGuard>,
) -> http_body_util::combinators::BoxBody<Bytes, Infallible> {
    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(4);
    tokio::spawn(async move {
        let _guard = guard;
        let mut off = 0usize;
        while off < slice.len() {
            let end = (off + chunk_size).min(slice.len());
            let frame = Frame::data(slice.slice(off..end));
            if tx.send(Ok(frame)).await.is_err() {
                break;
            }
            off = end;
            if !chunk_delay.is_zero() && off < slice.len() {
                tokio::time::sleep(chunk_delay).await;
            }
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        let item = rx.recv().await?;
        Some((item, rx))
    });
    StreamBody::new(stream).boxed()
}

fn spawn_daemon_proc(portable_dir: &Path) -> Child {
    let daemon_bin = PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon"));
    Command::new(daemon_bin)
        .arg("--portable")
        .arg(portable_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn downdeck-daemon subprocess")
}

async fn wait_for_daemon_client(portable_dir: &Path) -> IpcClient {
    let dirs = resolve_app_dirs(Some(portable_dir), None).expect("resolve portable dirs");
    // The first start of a new program can take many seconds on a busy computer.
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if let Ok(client) = IpcClient::from_app_dirs(&dirs)
            && client.health().await.is_ok()
        {
            return client;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "downdeck-daemon did not become healthy in time for {}",
        portable_dir.display()
    );
}

async fn wait_for_state(
    client: &IpcClient,
    id: &str,
    expected: &[DownloadState],
    timeout: Duration,
) -> dm_protocol::v1::DownloadDetail {
    let deadline = Instant::now() + timeout;
    loop {
        let detail = client.get_download(id).await.expect("get_download");
        if expected.contains(&detail.summary.state) {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {expected:?}, last state={:?}, error={:?}, bytes={}/{}",
            detail.summary.state,
            detail.error_message,
            detail.summary.downloaded_bytes,
            detail.summary.total_bytes.unwrap_or(0)
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn wait_for_daemon_stop(client: &IpcClient, token_path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !token_path.exists() && client.health().await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[derive(Clone)]
struct ChaosServerCfg {
    payload: Bytes,
    etag: Option<String>,
    chunk_size: usize,
    chunk_delay: Duration,
    max_concurrent_gets: usize,
    active_gets: Arc<AtomicUsize>,
    rate_limit_hits: Arc<AtomicUsize>,
    hedge_segment_start: Option<usize>,
    hedge_segment_gets: Arc<AtomicUsize>,
}

#[allow(clippy::too_many_lines)]
async fn spawn_chaos_server(cfg: ChaosServerCfg) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind chaos");
    let addr = listener.local_addr().expect("chaos addr");
    let cfg = Arc::new(cfg);

    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let cfg = Arc::clone(&cfg);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let cfg = Arc::clone(&cfg);
                    async move {
                        let is_get = *req.method() == Method::GET;
                        if is_get && cfg.max_concurrent_gets > 0 {
                            let active = cfg.active_gets.fetch_add(1, Ordering::SeqCst) + 1;
                            if active > cfg.max_concurrent_gets {
                                cfg.active_gets.fetch_sub(1, Ordering::SeqCst);
                                cfg.rate_limit_hits.fetch_add(1, Ordering::SeqCst);
                                return Ok::<_, Infallible>(
                                    Response::builder()
                                        .status(StatusCode::TOO_MANY_REQUESTS)
                                        .header(http::header::RETRY_AFTER, "1")
                                        .header(http::header::CONTENT_LENGTH, "0")
                                        .body(Full::new(Bytes::new()).boxed())
                                        .expect("429"),
                                );
                            }
                        }

                        let guard = if is_get && cfg.max_concurrent_gets > 0 {
                            Some(ActiveGuard(Some(Arc::clone(&cfg.active_gets))))
                        } else {
                            None
                        };

                        let mut builder = Response::builder()
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::CONTENT_TYPE, "application/octet-stream");
                        if let Some(ref et) = cfg.etag {
                            builder = builder.header(http::header::ETAG, et);
                        }

                        let total = cfg.payload.len();
                        if let Some((start, end)) = parse_range(req.headers(), total) {
                            let slice = cfg.payload.slice(start..=end);
                            let mut chunk_size = cfg.chunk_size;
                            let mut chunk_delay = cfg.chunk_delay;

                            if is_get
                                && let Some(hstart) = cfg.hedge_segment_start
                                && start >= hstart
                            {
                                let n = cfg.hedge_segment_gets.fetch_add(1, Ordering::SeqCst) + 1;
                                if n == 1 {
                                    // Artificially stall the primary connection at < 10 KB/s.
                                    chunk_size = 4 * 1024;
                                    chunk_delay = Duration::from_millis(500);
                                } else {
                                    // Hedged replacement serves full speed immediately.
                                    chunk_size = 256 * 1024;
                                    chunk_delay = Duration::ZERO;
                                }
                            }

                            let body = if *req.method() == Method::HEAD {
                                Full::new(Bytes::new()).boxed()
                            } else {
                                streamed_body(slice.clone(), chunk_size, chunk_delay, guard)
                            };
                            return Ok::<_, Infallible>(
                                builder
                                    .status(StatusCode::PARTIAL_CONTENT)
                                    .header(
                                        http::header::CONTENT_RANGE,
                                        format!("bytes {start}-{end}/{total}"),
                                    )
                                    .header(http::header::CONTENT_LENGTH, slice.len().to_string())
                                    .body(body)
                                    .expect("206"),
                            );
                        }

                        let body = if *req.method() == Method::HEAD {
                            Full::new(Bytes::new()).boxed()
                        } else {
                            streamed_body(
                                cfg.payload.clone(),
                                cfg.chunk_size,
                                cfg.chunk_delay,
                                guard,
                            )
                        };
                        Ok::<_, Infallible>(
                            builder
                                .status(StatusCode::OK)
                                .header(http::header::CONTENT_LENGTH, total.to_string())
                                .body(body)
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

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn real_hard_kill_crash_loop_recovers_bit_exact_across_multiple_kills() {
    let tmp = TempDir::new().expect("tempdir");
    let portable = tmp.path().join("portable");
    let dest = tmp.path().join("downloads");
    std::fs::create_dir_all(&dest).expect("dest dir");

    let fixture_len = 20 * 1024 * 1024; // 20 MiB (> 2 checkpoints at 8 MiB)
    let payload = make_fixture(fixture_len, 0xCAFE_BABE_1234_5678);
    let expected_blake3 = blake3::hash(&payload).to_hex().to_string();
    let expected_sha256 = sha256_hex(&payload);

    let addr = spawn_chaos_server(ChaosServerCfg {
        payload,
        etag: Some("\"chaos-v1\"".to_owned()),
        chunk_size: 128 * 1024,
        chunk_delay: Duration::from_millis(12),
        max_concurrent_gets: 0,
        active_gets: Arc::new(AtomicUsize::new(0)),
        rate_limit_hits: Arc::new(AtomicUsize::new(0)),
        hedge_segment_start: None,
        hedge_segment_gets: Arc::new(AtomicUsize::new(0)),
    })
    .await;

    // 1. Boot real downdeck-daemon subprocess and enqueue transfer.
    let mut child = spawn_daemon_proc(&portable);
    let client = wait_for_daemon_client(&portable).await;

    let enq = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/crash-test.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest.to_string_lossy().into_owned()),
            filename: Some("crash-test.bin".to_owned()),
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
        .expect("enqueue");

    // 2. Repeatedly hard-kill (`TerminateProcess` / `SIGKILL`) across 3 mid-transfer points!
    let mut prev_checkpoint_bytes: u64 = 0;
    let mut completed = false;
    for kill_round in 0..3 {
        let mut last_seen = prev_checkpoint_bytes;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(d) = client.get_download(&enq.id).await {
                if d.summary.state == DownloadState::Completed {
                    completed = true;
                    break;
                }
                last_seen = d.summary.downloaded_bytes;
                if last_seen > prev_checkpoint_bytes + (BLOCK_SIZE * 2) {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        if completed {
            break;
        }

        // Wait a tiny staggered beat so kills land at distinct mid-write offsets.
        tokio::time::sleep(Duration::from_millis(40 + kill_round * 55)).await;
        let _ = child.kill();
        let _ = child.wait();

        // Restart real downdeck-daemon and verify W1-W6 crash recovery reconciles cleanly.
        child = spawn_daemon_proc(&portable);
        let client_after = wait_for_daemon_client(&portable).await;
        let recovered = client_after
            .get_download(&enq.id)
            .await
            .expect("detail after hard kill");

        assert!(
            matches!(
                recovered.summary.state,
                DownloadState::Queued
                    | DownloadState::Probing
                    | DownloadState::Running
                    | DownloadState::Verifying
                    | DownloadState::Finalizing
                    | DownloadState::Completed
            ),
            "unexpected state after hard-kill recovery round {kill_round}: {:?}",
            recovered.summary.state
        );

        let rollback = last_seen.saturating_sub(recovered.summary.downloaded_bytes);
        assert!(
            rollback <= 16 * 1024 * 1024,
            "uncheckpointed rollback delta exceeded 16 MiB SLO: {rollback} bytes"
        );
        prev_checkpoint_bytes = recovered.summary.downloaded_bytes;

        if recovered.summary.state == DownloadState::Completed {
            break;
        }
    }

    // 3. It has gone on by itself after every kill: completion and bit-exact verification.
    let final_client = wait_for_daemon_client(&portable).await;
    let done = wait_for_state(
        &final_client,
        &enq.id,
        &[DownloadState::Completed],
        Duration::from_secs(30),
    )
    .await;

    let final_path = PathBuf::from(done.summary.final_path.expect("final path"));
    assert_eq!(
        std::fs::metadata(&final_path).expect("metadata").len(),
        fixture_len as u64
    );
    let (got_blake3, got_sha256) = file_hashes(&final_path);
    assert_eq!(
        got_blake3, expected_blake3,
        "BLAKE3 mismatch after crash loop"
    );
    assert_eq!(
        got_sha256, expected_sha256,
        "SHA-256 mismatch after crash loop"
    );

    let dirs = resolve_app_dirs(Some(&portable), None).expect("dirs");
    let _ = final_client.shutdown(ShutdownRequest::default()).await;
    wait_for_daemon_stop(&final_client, &dirs.token_path()).await;
    let _ = child.wait();
}

#[tokio::test]
async fn rate_limit_429_retry_after_halves_concurrency_persists_host_policy_and_completes() {
    let tmp = TempDir::new().expect("tempdir");
    let portable = tmp.path().join("portable");
    let dest = tmp.path().join("downloads");
    std::fs::create_dir_all(&dest).expect("dest dir");

    let payload = make_fixture(4 * 1024 * 1024, 0x4290_4290);
    let expected_blake3 = blake3::hash(&payload).to_hex().to_string();
    let hits = Arc::new(AtomicUsize::new(0));

    let addr = spawn_chaos_server(ChaosServerCfg {
        payload,
        etag: Some("\"rl-v1\"".to_owned()),
        chunk_size: 128 * 1024,
        chunk_delay: Duration::from_millis(25),
        max_concurrent_gets: 1, // >1 concurrent stream immediately triggers 429 Retry-After: 1
        active_gets: Arc::new(AtomicUsize::new(0)),
        rate_limit_hits: Arc::clone(&hits),
        hedge_segment_start: None,
        hedge_segment_gets: Arc::new(AtomicUsize::new(0)),
    })
    .await;

    let dirs = resolve_app_dirs(Some(&portable), None).expect("dirs");
    let runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start daemon");
    let store = Arc::clone(runtime.manager.store());
    let client = wait_for_daemon_client(&portable).await;

    let start = Instant::now();
    let enq = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/ratelimited.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest.to_string_lossy().into_owned()),
            filename: Some("ratelimited.bin".to_owned()),
            priority_mode: PriorityMode::NormalSegmented,
            expected_checksum: None,
            proxy: None,
            max_conns: Some(8),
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
        .expect("enqueue");

    let done = wait_for_state(
        &client,
        &enq.id,
        &[DownloadState::Completed],
        Duration::from_secs(20),
    )
    .await;
    let elapsed = start.elapsed();

    assert!(
        hits.load(Ordering::SeqCst) >= 1,
        "mock server should have returned at least one HTTP 429"
    );
    assert!(
        elapsed >= Duration::from_millis(900),
        "daemon must honor Retry-After: 1 backoff (elapsed={elapsed:?})"
    );
    let learned = store
        .get_host_max_conns(&addr.to_string())
        .await
        .expect("read host_policies");
    assert_eq!(
        learned,
        Some(1),
        "learned lower concurrency cap must be persisted in host_policies"
    );

    let final_path = PathBuf::from(done.summary.final_path.expect("final path"));
    let (got_blake3, _) = file_hashes(&final_path);
    assert_eq!(got_blake3, expected_blake3);

    let _ = client.shutdown(ShutdownRequest::default()).await;
    runtime.wait_and_shutdown().await.expect("clean shutdown");
}

#[tokio::test]
async fn slow_tail_straggler_triggers_hedging_and_writes_bit_exact_output() {
    let tmp = TempDir::new().expect("tempdir");
    let portable = tmp.path().join("portable");
    let dest = tmp.path().join("downloads");
    std::fs::create_dir_all(&dest).expect("dest dir");

    let fixture_len = 6 * 1024 * 1024; // 2 segments of 3 MiB each (<= 4 MiB hedge cap)
    let payload = make_fixture(fixture_len, 0xFEED_FACE_C0DE);
    let expected_blake3 = blake3::hash(&payload).to_hex().to_string();
    let expected_sha256 = sha256_hex(&payload);
    let seg1_gets = Arc::new(AtomicUsize::new(0));

    let addr = spawn_chaos_server(ChaosServerCfg {
        payload,
        etag: Some("\"hedge-v1\"".to_owned()),
        chunk_size: 256 * 1024,
        chunk_delay: Duration::ZERO,
        max_concurrent_gets: 0,
        active_gets: Arc::new(AtomicUsize::new(0)),
        rate_limit_hits: Arc::new(AtomicUsize::new(0)),
        hedge_segment_start: Some(3 * 1024 * 1024),
        hedge_segment_gets: Arc::clone(&seg1_gets),
    })
    .await;

    let dirs = resolve_app_dirs(Some(&portable), None).expect("dirs");
    let runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start daemon");
    let client = wait_for_daemon_client(&portable).await;

    let start = Instant::now();
    let enq = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/straggler.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest.to_string_lossy().into_owned()),
            filename: Some("straggler.bin".to_owned()),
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
        .expect("enqueue");

    let done = wait_for_state(
        &client,
        &enq.id,
        &[DownloadState::Completed],
        Duration::from_secs(15),
    )
    .await;
    let elapsed = start.elapsed();

    assert!(
        seg1_gets.load(Ordering::SeqCst) >= 2,
        "slow tail segment must trigger a speculative hedged range request"
    );
    assert!(
        elapsed < Duration::from_secs(12),
        "hedging should rescue stalled tail quickly (elapsed={elapsed:?})"
    );
    let final_path = PathBuf::from(done.summary.final_path.expect("final path"));
    let (got_blake3, got_sha256) = file_hashes(&final_path);
    assert_eq!(got_blake3, expected_blake3);
    assert_eq!(got_sha256, expected_sha256);

    let _ = client.shutdown(ShutdownRequest::default()).await;
    runtime.wait_and_shutdown().await.expect("clean shutdown");
}

struct TinyDiskProber;
impl VolumeProber for TinyDiskProber {
    fn probe_volume(&self, _dir: &Path) -> Result<VolumeInfo, PlatformError> {
        Ok(VolumeInfo {
            fs_kind: FileSystemKind::Ntfs,
            available_bytes: 512 * 1024, // 512 KiB available -> triggers ENOSPC!
            max_file_size: None,
            supports_sparse_or_prealloc: true,
            supports_motw: true,
        })
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn simulated_enospc_and_external_ddpart_corruption_are_handled_safely() {
    let tmp = TempDir::new().expect("tempdir");
    let portable_a = tmp.path().join("portable_enospc");
    let dest_a = tmp.path().join("downloads_enospc");
    std::fs::create_dir_all(&dest_a).expect("dest a");

    // Two paced connections need about 5 s, so the 2 s checkpoint always falls inside the transfer.
    let payload = make_fixture(32 * 1024 * 1024, 0xBAD0_F00D);
    let expected_blake3 = blake3::hash(&payload).to_hex().to_string();
    let slow_flag = Arc::new(AtomicBool::new(false));
    let addr = spawn_chaos_server(ChaosServerCfg {
        payload,
        etag: Some("\"corrupt-v1\"".to_owned()),
        chunk_size: 128 * 1024,
        chunk_delay: Duration::from_millis(40),
        max_concurrent_gets: 0,
        active_gets: Arc::new(AtomicUsize::new(0)),
        rate_limit_hits: Arc::new(AtomicUsize::new(0)),
        hedge_segment_start: None,
        hedge_segment_gets: Arc::new(AtomicUsize::new(0)),
    })
    .await;
    let _ = slow_flag;

    // A) Simulated ENOSPC fails fast with InsufficientDiskSpace.
    let dirs_a = resolve_app_dirs(Some(&portable_a), None).expect("dirs a");
    let tiny_storage = Arc::new(CoalescedPositionedStorage::with_test_hooks(
        Arc::new(TinyDiskProber),
        Arc::new(OsFinalizeHooks),
        0,
        None,
    ));
    let runtime_a = DaemonRuntime::start_with_storage(
        DaemonConfig::from_app_dirs(dirs_a.clone()),
        tiny_storage,
    )
    .await
    .expect("start enospc daemon");
    let client_a = wait_for_daemon_client(&portable_a).await;

    let enq_a = client_a
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/enospc.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest_a.to_string_lossy().into_owned()),
            filename: Some("enospc.bin".to_owned()),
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
        .expect("enqueue enospc");

    let failed_a = wait_for_state(
        &client_a,
        &enq_a.id,
        &[DownloadState::Failed],
        Duration::from_secs(10),
    )
    .await;
    assert_eq!(
        failed_a.summary.error_code,
        Some(ErrorCode::InsufficientDiskSpace)
    );
    assert!(!dest_a.join("enospc.bin").exists());

    let _ = client_a.shutdown(ShutdownRequest::default()).await;
    runtime_a.wait_and_shutdown().await.expect("shutdown a");

    // B) External .ddpart corruption detected cleanly on resume, recovered via --restart.
    let portable_b = tmp.path().join("portable_corrupt");
    let dest_b = tmp.path().join("downloads_corrupt");
    std::fs::create_dir_all(&dest_b).expect("dest b");
    let dirs_b = resolve_app_dirs(Some(&portable_b), None).expect("dirs b");
    let runtime_b = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs_b.clone()))
        .await
        .expect("start corrupt daemon");
    let client_b = wait_for_daemon_client(&portable_b).await;

    let mut events_b = client_b
        .subscribe_events(Some(50))
        .await
        .expect("subscribe ws");
    let enq_b = client_b
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/corrupt.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest_b.to_string_lossy().into_owned()),
            filename: Some("corrupt.bin".to_owned()),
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
        .expect("enqueue corrupt");

    // Wait for a checkpoint that holds Block 0 (1 MiB), then pause cleanly.
    let block0_verified = async {
        loop {
            let event = events_b.next_event().await.expect("event stream");
            if let dm_protocol::v1::DownloadEvent::ProgressBatch(batch) =
                event.expect("stream stays open")
                && batch
                    .items
                    .iter()
                    .filter(|item| item.id == enq_b.id)
                    .flat_map(|item| &item.segments)
                    .any(|seg| seg.start == 0 && seg.cursor >= BLOCK_SIZE)
            {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), block0_verified)
        .await
        .expect("Block 0 was never checkpointed");
    client_b.pause(&enq_b.id).await.expect("pause");
    let paused = wait_for_state(
        &client_b,
        &enq_b.id,
        &[DownloadState::Paused],
        Duration::from_secs(10),
    )
    .await;
    assert!(
        paused.summary.downloaded_bytes >= BLOCK_SIZE,
        "expected >= 1 MiB checkpointed before flipping bytes (got {})",
        paused.summary.downloaded_bytes
    );

    // Flip bytes inside Block 0 of the paused `.ddpart` file.
    let part_path = dest_b.join("corrupt.bin.ddpart");
    assert!(part_path.exists(), ".ddpart must exist while paused");
    {
        let mut f = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&part_path)
            .expect("open ddpart");
        f.seek(SeekFrom::Start(4096)).expect("seek");
        f.write_all(&[0xFF, 0x00, 0xAA, 0x55]).expect("flip bytes");
        f.sync_all().expect("sync corrupt");
    }

    // Resume must detect corruption cleanly and preserve `.ddpart`.
    client_b
        .resume(&enq_b.id, ResumeRequest::default())
        .await
        .expect("resume corrupt");
    let failed_b = wait_for_state(
        &client_b,
        &enq_b.id,
        &[DownloadState::Failed],
        Duration::from_secs(10),
    )
    .await;
    assert_eq!(
        failed_b.summary.error_code,
        Some(ErrorCode::LocalFileCorrupted),
        "corrupted .ddpart block must fail with LocalFileCorrupted, got {:?}",
        failed_b.summary.error_code
    );
    assert!(
        part_path.exists(),
        ".ddpart must be preserved on corruption"
    );

    // Verify clean recovery with restart_from_zero: true.
    client_b
        .resume(
            &enq_b.id,
            ResumeRequest {
                restart_from_zero: true,
                queue: None,
                place: None,
                max_bps: None,
            },
        )
        .await
        .expect("restart from zero");
    let done_b = wait_for_state(
        &client_b,
        &enq_b.id,
        &[DownloadState::Completed],
        Duration::from_secs(30),
    )
    .await;
    let final_b = PathBuf::from(done_b.summary.final_path.expect("final b"));
    let (got_blake3, _) = file_hashes(&final_b);
    assert_eq!(got_blake3, expected_blake3);

    let _ = client_b.shutdown(ShutdownRequest::default()).await;
    runtime_b.wait_and_shutdown().await.expect("shutdown b");
}

// Keep StorageBackend trait import used for compile check clarity.
#[allow(dead_code)]
fn _assert_storage_trait<T: StorageBackend>() {}
#[allow(dead_code)]
fn _assert_storage_err(_: StorageError) {}

fn streamed_paced_pattern_body(
    pattern: Bytes,
    total_len: usize,
    start_offset: usize,
    chunk_bytes: usize,
    per_stream_bps: u64,
    active_counter: Arc<AtomicUsize>,
    peak_counter: &AtomicUsize,
) -> http_body_util::combinators::BoxBody<Bytes, Infallible> {
    struct PeakActiveGuard(Arc<AtomicUsize>);
    impl Drop for PeakActiveGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    let cur = active_counter.fetch_add(1, Ordering::SeqCst) + 1;
    let mut prev = peak_counter.load(Ordering::SeqCst);
    while cur > prev {
        match peak_counter.compare_exchange_weak(prev, cur, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => break,
            Err(v) => prev = v,
        }
    }
    let guard = PeakActiveGuard(active_counter);

    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(8);
    tokio::spawn(async move {
        let _guard = guard;
        let mut sent = 0usize;
        let t0 = Instant::now();
        while sent < total_len {
            let take = chunk_bytes.min(total_len - sent);
            let pat_off = (start_offset + sent) % pattern.len();
            let slice = if pat_off + take <= pattern.len() {
                pattern.slice(pat_off..pat_off + take)
            } else {
                let mut tmp = Vec::with_capacity(take);
                let first = pattern.len() - pat_off;
                tmp.extend_from_slice(&pattern[pat_off..]);
                tmp.extend_from_slice(&pattern[..take - first]);
                Bytes::from(tmp)
            };
            if tx.send(Ok(Frame::data(slice))).await.is_err() {
                break;
            }
            sent += take;
            if per_stream_bps > 0 {
                #[allow(clippy::cast_precision_loss)]
                let expected = Duration::from_secs_f64((sent as f64) / (per_stream_bps as f64));
                let elapsed = t0.elapsed();
                if expected > elapsed {
                    tokio::time::sleep(expected.saturating_sub(elapsed)).await;
                }
            }
        }
    });
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        let item = rx.recv().await?;
        Some((item, rx))
    });
    StreamBody::new(stream).boxed()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn adaptive_dynamic_split_ramps_above_n2_on_per_stream_throttled_server() {
    let tmp = TempDir::new().expect("tempdir");
    let portable = tmp.path().join("portable_ramp");
    let dest = tmp.path().join("downloads_ramp");
    std::fs::create_dir_all(&dest).expect("dest ramp");

    let total_len = 128 * 1024 * 1024; // 128 MiB -> ramps 2->3->4->5->6->7->8
    let mut pat = vec![0u8; 4 * 1024 * 1024];
    for (i, b) in pat.iter_mut().enumerate() {
        #[allow(clippy::cast_possible_truncation)]
        {
            *b = ((i.wrapping_mul(131)) ^ (i >> 8)) as u8;
        }
    }
    let pattern = Bytes::from(pat);
    let active_gets = Arc::new(AtomicUsize::new(0));
    let peak_gets = Arc::new(AtomicUsize::new(0));

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ramp");
    let addr = listener.local_addr().expect("addr ramp");
    let active_srv = Arc::clone(&active_gets);
    let peak_srv = Arc::clone(&peak_gets);

    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let _ = tcp.set_nodelay(true);
            let pattern = pattern.clone();
            let active_srv = Arc::clone(&active_srv);
            let peak_srv = Arc::clone(&peak_srv);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let pattern = pattern.clone();
                    let active_srv = Arc::clone(&active_srv);
                    let peak_srv = Arc::clone(&peak_srv);
                    async move {
                        let builder = Response::builder()
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::CONTENT_TYPE, "application/octet-stream")
                            .header(http::header::ETAG, "\"ramp-v1\"");
                        if let Some((start, end)) = parse_range(req.headers(), total_len) {
                            let len = end - start + 1;
                            let body = if *req.method() == Method::HEAD {
                                Full::new(Bytes::new()).boxed()
                            } else {
                                streamed_paced_pattern_body(
                                    pattern,
                                    len,
                                    start,
                                    128 * 1024,
                                    2_000_000, // 2 MB/s per TCP stream
                                    active_srv,
                                    &peak_srv,
                                )
                            };
                            return Ok::<_, Infallible>(
                                builder
                                    .status(StatusCode::PARTIAL_CONTENT)
                                    .header(
                                        http::header::CONTENT_RANGE,
                                        format!("bytes {start}-{end}/{total_len}"),
                                    )
                                    .header(http::header::CONTENT_LENGTH, len.to_string())
                                    .body(body)
                                    .expect("206"),
                            );
                        }
                        let body = if *req.method() == Method::HEAD {
                            Full::new(Bytes::new()).boxed()
                        } else {
                            streamed_paced_pattern_body(
                                pattern,
                                total_len,
                                0,
                                128 * 1024,
                                2_000_000,
                                active_srv,
                                &peak_srv,
                            )
                        };
                        Ok::<_, Infallible>(
                            builder
                                .status(StatusCode::OK)
                                .header(http::header::CONTENT_LENGTH, total_len.to_string())
                                .body(body)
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

    let dirs = resolve_app_dirs(Some(&portable), None).expect("dirs ramp");
    let runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start ramp daemon");
    let client = wait_for_daemon_client(&portable).await;

    let enq = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/ramp.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest.to_string_lossy().into_owned()),
            filename: Some("ramp.bin".to_owned()),
            priority_mode: PriorityMode::NormalSegmented,
            expected_checksum: None,
            proxy: None,
            max_conns: Some(8),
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
        .expect("enqueue ramp");

    let done = wait_for_state(
        &client,
        &enq.id,
        &[DownloadState::Completed],
        Duration::from_secs(40),
    )
    .await;

    let peak = peak_gets.load(Ordering::SeqCst);
    assert!(
        peak >= 6,
        "adaptive controller + dynamic split must ramp well above N=2 (observed peak_concurrent={peak})"
    );
    let final_path = PathBuf::from(done.summary.final_path.expect("final ramp path"));
    assert_eq!(
        std::fs::metadata(&final_path).expect("meta ramp").len(),
        total_len as u64
    );

    let _ = client.shutdown(ShutdownRequest::default()).await;
    runtime.wait_and_shutdown().await.expect("shutdown ramp");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn head_tail_preview_emits_media_preview_ready_before_middle_finishes() {
    let tmp = TempDir::new().expect("tempdir");
    let portable = tmp.path().join("portable_preview");
    let dest = tmp.path().join("downloads_preview");
    std::fs::create_dir_all(&dest).expect("dest preview");

    let total_len = 16 * 1024 * 1024; // 16 MiB: head [0,1M), mid [1M,15M), tail [15M,16M)
    let payload = make_fixture(total_len, 0x0102_0304_0506_0708);
    let expected_blake3 = blake3::hash(&payload).to_hex().to_string();

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind preview");
    let addr = listener.local_addr().expect("addr preview");
    let srv_payload = payload.clone();

    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let p = srv_payload.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let p = p.clone();
                    async move {
                        let builder = Response::builder()
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::CONTENT_TYPE, "video/mp4")
                            .header(http::header::ETAG, "\"video-v1\"");
                        if let Some((start, end)) = parse_range(req.headers(), p.len()) {
                            let slice = p.slice(start..=end);
                            let is_middle = start >= 1024 * 1024 && end < 15 * 1024 * 1024;
                            let delay = if is_middle {
                                Duration::from_millis(25)
                            } else {
                                Duration::ZERO
                            };
                            let body = if *req.method() == Method::HEAD {
                                Full::new(Bytes::new()).boxed()
                            } else {
                                streamed_body(slice.clone(), 256 * 1024, delay, None)
                            };
                            return Ok::<_, Infallible>(
                                builder
                                    .status(StatusCode::PARTIAL_CONTENT)
                                    .header(
                                        http::header::CONTENT_RANGE,
                                        format!("bytes {start}-{end}/{}", p.len()),
                                    )
                                    .header(http::header::CONTENT_LENGTH, slice.len().to_string())
                                    .body(body)
                                    .expect("206"),
                            );
                        }
                        let body = if *req.method() == Method::HEAD {
                            Full::new(Bytes::new()).boxed()
                        } else {
                            Full::new(p.clone()).boxed()
                        };
                        Ok::<_, Infallible>(
                            builder
                                .status(StatusCode::OK)
                                .header(http::header::CONTENT_LENGTH, p.len().to_string())
                                .body(body)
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

    let dirs = resolve_app_dirs(Some(&portable), None).expect("dirs preview");
    let runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start preview daemon");
    let client = wait_for_daemon_client(&portable).await;
    let mut events = client
        .subscribe_events(Some(50))
        .await
        .expect("subscribe ws");

    let enq = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/clip.mp4"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest.to_string_lossy().into_owned()),
            filename: Some("clip.mp4".to_owned()),
            priority_mode: PriorityMode::HeadTailPreview,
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
        .expect("enqueue preview");

    let mut saw_preview_before_done = false;
    let mut completed_seen = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline && !completed_seen {
        let Ok(Ok(Some(ev))) =
            tokio::time::timeout(Duration::from_millis(500), events.next_event()).await
        else {
            continue;
        };
        match ev {
            dm_protocol::v1::DownloadEvent::MediaPreviewReady { id, .. } if id == enq.id => {
                if !completed_seen {
                    saw_preview_before_done = true;
                }
            }
            dm_protocol::v1::DownloadEvent::Completed { id, .. } if id == enq.id => {
                completed_seen = true;
            }
            _ => {}
        }
    }

    assert!(completed_seen, "HeadTailPreview download must complete");
    assert!(
        saw_preview_before_done,
        "MediaPreviewReady must fire before middle segment finishes"
    );

    let done = client.get_download(&enq.id).await.expect("get detail");
    let final_path = PathBuf::from(done.summary.final_path.expect("final preview path"));
    let (got_blake3, _) = file_hashes(&final_path);
    assert_eq!(got_blake3, expected_blake3);

    let _ = client.shutdown(ShutdownRequest::default()).await;
    runtime.wait_and_shutdown().await.expect("shutdown preview");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn max_concurrent_downloads_keeps_excess_downloads_queued() {
    let tmp = TempDir::new().expect("tempdir");
    let portable = tmp.path().join("portable_queue");
    let dest = tmp.path().join("downloads_queue");
    std::fs::create_dir_all(&dest).expect("dest queue");

    let payload = make_fixture(2 * 1024 * 1024, 0xABCD_EF01);
    let addr = spawn_chaos_server(ChaosServerCfg {
        payload,
        etag: Some("\"q-v1\"".to_owned()),
        chunk_size: 128 * 1024,
        chunk_delay: Duration::from_millis(60),
        max_concurrent_gets: 0,
        active_gets: Arc::new(AtomicUsize::new(0)),
        rate_limit_hits: Arc::new(AtomicUsize::new(0)),
        hedge_segment_start: None,
        hedge_segment_gets: Arc::new(AtomicUsize::new(0)),
    })
    .await;

    let dirs = resolve_app_dirs(Some(&portable), None).expect("dirs queue");
    let runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start queue daemon");
    let client = wait_for_daemon_client(&portable).await;

    // Restrict daemon concurrency to 1 active download.
    client
        .update_settings(&dm_protocol::v1::SettingsPatch {
            default_dest_dir: None,
            max_concurrent_downloads: Some(1),
            default_max_conns_per_download: Some(1),
            write_buffer_mb: None,
            global_max_bps: None,
            http3_mode: None,
            overwrite_existing: None,
            sqlite_synchronous_full: None,
            pause_on_metered: None,
            overflow_dir: None,
            queues: None,
            watch_dir: None,
            keep_awake: Some(false),
        })
        .await
        .expect("set max_concurrent_downloads=1");

    let mut ids = Vec::new();
    for i in 0..3 {
        let enq = client
            .enqueue(&EnqueueRequest {
                url: format!("http://{addr}/q-{i}.bin"),
                referrer_url: None,
                source_title: None,
                headers: BTreeMap::new(),
                dest_dir: Some(dest.to_string_lossy().into_owned()),
                filename: Some(format!("q-{i}.bin")),
                priority_mode: PriorityMode::NormalSegmented,
                expected_checksum: None,
                proxy: None,
                max_conns: Some(1),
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
            .expect("enqueue queue item");
        ids.push(enq.id);
    }

    // Immediately after enqueueing 3 downloads with max_concurrent_downloads = 1,
    // the 3rd download MUST still be Queued.
    let third = client.get_download(&ids[2]).await.expect("get third");
    assert_eq!(
        third.summary.state,
        DownloadState::Queued,
        "excess download must remain Queued while concurrency slot is occupied"
    );

    // All 3 must eventually drain and complete cleanly once slots free up.
    for id in &ids {
        wait_for_state(
            &client,
            id,
            &[DownloadState::Completed],
            Duration::from_secs(20),
        )
        .await;
    }

    let _ = client.shutdown(ShutdownRequest::default()).await;
    runtime.wait_and_shutdown().await.expect("shutdown queue");
}
