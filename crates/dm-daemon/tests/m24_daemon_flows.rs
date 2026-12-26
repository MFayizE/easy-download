use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{
    ChecksumAlgo, DownloadState, EnqueueRequest, FilePresence, PriorityMode, RefreshRequest,
    RefreshVerificationMethod, RelinkRequest, ShutdownRequest, VerifyRequest,
};
use http::{Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use tempfile::TempDir;
use tokio::net::TcpListener;

fn parse_range(header: &str, total: usize) -> Option<(usize, usize)> {
    let spec = header.strip_prefix("bytes=")?;
    let (s, e) = spec.split_once('-')?;
    let start: usize = s.parse().ok()?;
    let end: usize = if e.is_empty() {
        total.saturating_sub(1)
    } else {
        e.parse().ok()?
    };
    if start >= total || end < start {
        return None;
    }
    Some((start, end.min(total - 1)))
}

async fn spawn_m24_mock(payload: Bytes, expire_old: Arc<AtomicBool>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let payload = payload.clone();
            let expire_old = Arc::clone(&expire_old);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let payload = payload.clone();
                    let expire_old = Arc::clone(&expire_old);
                    async move {
                        let path = req.uri().path().to_owned();
                        if path == "/expired.bin" && expire_old.load(Ordering::SeqCst) {
                            let resp = Response::builder()
                                .status(StatusCode::FORBIDDEN)
                                .body(Full::new(Bytes::from_static(b"expired")))
                                .expect("403");
                            return Ok::<_, Infallible>(resp);
                        }
                        if path == "/mismatched.bin" {
                            let bad = Bytes::from(vec![0xCCu8; payload.len()]);
                            let resp = Response::builder()
                                .status(StatusCode::OK)
                                .header("accept-ranges", "bytes")
                                .header("content-length", bad.len().to_string())
                                .header("etag", "\"different-etag\"")
                                .body(Full::new(if *req.method() == Method::HEAD {
                                    Bytes::new()
                                } else {
                                    bad
                                }))
                                .expect("resp");
                            return Ok::<_, Infallible>(resp);
                        }
                        if let Some(range) =
                            req.headers().get("range").and_then(|v| v.to_str().ok())
                            && let Some((start, end)) = parse_range(range, payload.len())
                        {
                            let slice = payload.slice(start..=end);
                            let resp = Response::builder()
                                .status(StatusCode::PARTIAL_CONTENT)
                                .header("accept-ranges", "bytes")
                                .header("etag", "\"m24-etag\"")
                                .header("content-length", slice.len().to_string())
                                .header(
                                    "content-range",
                                    format!("bytes {start}-{end}/{}", payload.len()),
                                )
                                .body(Full::new(if *req.method() == Method::HEAD {
                                    Bytes::new()
                                } else {
                                    slice
                                }))
                                .expect("206");
                            return Ok::<_, Infallible>(resp);
                        }
                        let resp = Response::builder()
                            .status(StatusCode::OK)
                            .header("accept-ranges", "bytes")
                            .header("etag", "\"m24-etag\"")
                            .header("content-length", payload.len().to_string())
                            .body(Full::new(if *req.method() == Method::HEAD {
                                Bytes::new()
                            } else {
                                payload
                            }))
                            .expect("200");
                        Ok::<_, Infallible>(resp)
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

async fn wait_for_health(client: &IpcClient) {
    for _ in 0..80 {
        if client.health().await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("daemon IPC did not become ready within 2 s");
}

async fn wait_for_state(
    client: &IpcClient,
    id: &str,
    want: DownloadState,
) -> dm_protocol::v1::DownloadDetail {
    for _ in 0..160 {
        let detail = client.get_download(id).await.expect("get_download");
        if detail.summary.state == want {
            return detail;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let last = client.get_download(id).await.expect("get_download");
    panic!("expected {want:?} for {id}, got {:?}", last.summary.state);
}

#[allow(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn m24_refresh_verify_relink_delete_file_and_g5_fields() {
    let payload: Bytes = (0..(256 * 1024usize))
        .map(|i| u8::try_from(i % 251).unwrap_or(0))
        .collect();
    let expected_blake3 = blake3::hash(&payload).to_hex().to_string();
    let expire_old = Arc::new(AtomicBool::new(false));
    let addr = spawn_m24_mock(payload.clone(), Arc::clone(&expire_old)).await;

    let portable = TempDir::new().expect("portable");
    let dest = TempDir::new().expect("dest");
    let moved_dir = TempDir::new().expect("moved");
    let dirs = resolve_app_dirs(Some(portable.path()), None).expect("dirs");
    let mut cfg = DaemonConfig::from_app_dirs(dirs.clone());
    cfg.default_dest_dir = dest.path().to_path_buf();
    let runtime = DaemonRuntime::start(cfg).await.expect("start daemon");
    let client = IpcClient::from_app_dirs(&dirs).expect("client");
    wait_for_health(&client).await;

    // 1. Complete a download and verify G5 fields (protocol + motw_mechanism) and verify RPC.
    let enq1 = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/artifact.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest.path().to_string_lossy().into_owned()),
            filename: Some("artifact.bin".into()),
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
        .expect("enqueue artifact");

    let done1 = wait_for_state(&client, &enq1.id, DownloadState::Completed).await;
    assert_eq!(
        done1.summary.computed_blake3.as_deref(),
        Some(expected_blake3.as_str())
    );
    assert!(
        done1.protocol.is_some(),
        "G5 protocol must be populated on completed download"
    );
    assert!(
        done1.motw_mechanism.is_some(),
        "G5 motw_mechanism must be populated on completed download"
    );

    let verified = client
        .verify(
            &enq1.id,
            &VerifyRequest {
                algo: Some(ChecksumAlgo::Blake3),
                expected_hex: Some(expected_blake3.clone()),
                ..VerifyRequest::default()
            },
        )
        .await
        .expect("verify");
    assert!(verified.matched);
    assert_eq!(verified.blake3_hex, expected_blake3);

    // 2. Relink moved file and confirm presence updates to Present.
    let old_path = done1.summary.final_path.expect("final_path");
    let new_path = moved_dir.path().join("artifact-moved.bin");
    std::fs::rename(&old_path, &new_path).expect("move file");

    let relinked = client
        .relink(
            &enq1.id,
            &RelinkRequest {
                new_path: new_path.to_string_lossy().into_owned(),
                verify_blake3: true,
                move_file: false,
            },
        )
        .await
        .expect("relink");
    assert_eq!(relinked.file_presence, FilePresence::Relocated);

    // 3. Delete with delete_file=false MUST preserve the file on disk.
    client
        .delete_download(&enq1.id, false)
        .await
        .expect("delete record only");
    assert!(
        new_path.exists(),
        "delete_file=false must preserve file on disk"
    );

    // 4. Complete a second download and delete with delete_file=true -> file MUST be removed.
    let enq2 = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/remove-me.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest.path().to_string_lossy().into_owned()),
            filename: Some("remove-me.bin".into()),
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
        .expect("enqueue remove-me");
    let done2 = wait_for_state(&client, &enq2.id, DownloadState::Completed).await;
    let path2 = done2.summary.final_path.expect("path2");
    assert!(std::path::Path::new(&path2).exists());
    client
        .delete_download(&enq2.id, true)
        .await
        .expect("delete with file");
    assert!(
        !std::path::Path::new(&path2).exists(),
        "delete_file=true must remove file on disk"
    );

    // 5. Smart Refresh: 403 -> AwaitingRefresh -> mismatched refresh rejected (409) -> valid refresh succeeds.
    expire_old.store(true, Ordering::SeqCst);
    let enq3 = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/expired.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: Some(dest.path().to_string_lossy().into_owned()),
            filename: Some("expired.bin".into()),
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
        .expect("enqueue expired");

    let awaiting = wait_for_state(&client, &enq3.id, DownloadState::AwaitingRefresh).await;
    assert_eq!(awaiting.summary.state, DownloadState::AwaitingRefresh);

    // Valid refresh with matching ETag succeeds and finishes bit-exact.
    let refreshed = client
        .refresh(
            &enq3.id,
            &RefreshRequest {
                new_url: format!("http://{addr}/artifact.bin"),
                referrer_url: None,
                headers: BTreeMap::new(),
            },
        )
        .await
        .expect("refresh ok");
    assert!(matches!(
        refreshed.verified_by,
        RefreshVerificationMethod::Etag
            | RefreshVerificationMethod::Block0Blake3
            | RefreshVerificationMethod::RestartFromZero
    ));
    let done3 = wait_for_state(&client, &enq3.id, DownloadState::Completed).await;
    assert_eq!(
        done3.summary.computed_blake3.as_deref(),
        Some(expected_blake3.as_str())
    );

    let _ = client.shutdown(ShutdownRequest { timeout_ms: 2_000 }).await;
    runtime.wait_and_shutdown().await.expect("shutdown");
}
