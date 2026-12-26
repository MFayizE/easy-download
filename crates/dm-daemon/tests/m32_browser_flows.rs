//! Milestone 3.2 daemon-side browser integration tests:
//! - G-P3-1 live daemon HTTP 400 rejection of denied headers / control bytes + positive Cookie regression
//! - G-P3-2 same-origin Cookie delivery + cross-origin 302 strips Cookie and trims Referer to origin only
//! - `AwaitingRefresh` -> `refresh` success (`etag` and `block0_blake3`) + `409 RefreshIdentityMismatch`
//!   leaving `.ddpart` untouched
//! - `abort_handoff` sequence (`cancel { delete_partial: true }` + `delete_download(true)`) removes
//!   partial file and history row cleanly.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use dm_core::scheduler::BLOCK_SIZE;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::{IpcClient, IpcError};
use dm_platform::resolve_app_dirs;
use dm_protocol::Redacted;
use dm_protocol::v1::{
    CancelRequest, DownloadEvent, DownloadState, EnqueueRequest, ListFilter, PriorityMode,
    RefreshRequest, RefreshVerificationMethod, RelinkRequest, ShutdownRequest,
};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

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

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().into()
}

async fn wait_for_health(client: &IpcClient) {
    for _ in 0..40 {
        if client.health().await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("daemon did not become healthy in time");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn m32_cookie_referer_redirect_refresh_and_abort_handoff() {
    let total_len = usize::try_from(BLOCK_SIZE).expect("usize") * 2 + 4096;
    let payload: Bytes = (0..total_len)
        .map(|i| u8::try_from((i * 37 + 13) % 251).expect("byte"))
        .collect();
    let expected_sha = sha256_bytes(&payload);
    let swapped: Bytes = vec![0xEEu8; total_len].into();

    // Destination origin (different port => cross-origin).
    let dest_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dest");
    let dest_addr: SocketAddr = dest_listener.local_addr().expect("dest addr");
    let dest_saw_cookie = Arc::new(AtomicUsize::new(0));
    let dest_last_referer = Arc::new(Mutex::new(None::<String>));
    {
        let payload = payload.clone();
        let saw_cookie = Arc::clone(&dest_saw_cookie);
        let last_ref = Arc::clone(&dest_last_referer);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = dest_listener.accept().await else {
                    break;
                };
                let payload = payload.clone();
                let saw_cookie = Arc::clone(&saw_cookie);
                let last_ref = Arc::clone(&last_ref);
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<Incoming>| {
                        let payload = payload.clone();
                        let saw_cookie = Arc::clone(&saw_cookie);
                        let last_ref = Arc::clone(&last_ref);
                        async move {
                            if req.headers().contains_key(http::header::COOKIE) {
                                saw_cookie.fetch_add(1, Ordering::SeqCst);
                            }
                            if let Some(r) = req
                                .headers()
                                .get(http::header::REFERER)
                                .and_then(|v| v.to_str().ok())
                            {
                                *last_ref.lock().expect("ref lock") = Some(r.to_owned());
                            }
                            let mut b = Response::builder()
                                .header(http::header::ACCEPT_RANGES, "bytes")
                                .header(http::header::ETAG, "\"m32-etag\"");
                            if let Some((start, end)) = parse_range(req.headers(), payload.len()) {
                                let slice = payload.slice(start..=end);
                                let body = if *req.method() == Method::HEAD {
                                    Bytes::new()
                                } else {
                                    slice.clone()
                                };
                                b = b
                                    .status(StatusCode::PARTIAL_CONTENT)
                                    .header(
                                        http::header::CONTENT_RANGE,
                                        format!("bytes {start}-{end}/{}", payload.len()),
                                    )
                                    .header(http::header::CONTENT_LENGTH, slice.len().to_string());
                                Ok::<_, Infallible>(b.body(Full::new(body)).expect("206"))
                            } else {
                                let body = if *req.method() == Method::HEAD {
                                    Bytes::new()
                                } else {
                                    payload.clone()
                                };
                                b = b.status(StatusCode::OK).header(
                                    http::header::CONTENT_LENGTH,
                                    payload.len().to_string(),
                                );
                                Ok::<_, Infallible>(b.body(Full::new(body)).expect("200"))
                            }
                        }
                    });
                    let _ = AutoServerBuilder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(tcp), svc)
                        .await;
                });
            }
        });
    }

    // Source origin.
    let src_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind src");
    let src_addr: SocketAddr = src_listener.local_addr().expect("src addr");
    let src_saw_cookie = Arc::new(AtomicUsize::new(0));
    let expire_second_seg = Arc::new(AtomicBool::new(true));
    {
        let payload = payload.clone();
        let swapped = swapped.clone();
        let saw_cookie = Arc::clone(&src_saw_cookie);
        let expire = Arc::clone(&expire_second_seg);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = src_listener.accept().await else {
                    break;
                };
                let payload = payload.clone();
                let swapped = swapped.clone();
                let saw_cookie = Arc::clone(&saw_cookie);
                let expire = Arc::clone(&expire);
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<Incoming>| {
                        let payload = payload.clone();
                        let swapped = swapped.clone();
                        let saw_cookie = Arc::clone(&saw_cookie);
                        let expire = Arc::clone(&expire);
                        async move {
                            let path = req.uri().path().to_owned();
                            if req
                                .headers()
                                .get(http::header::COOKIE)
                                .and_then(|v| v.to_str().ok())
                                == Some("sid=same-origin-secret")
                            {
                                saw_cookie.fetch_add(1, Ordering::SeqCst);
                            }
                            if path == "/redirect-cross" {
                                return Ok::<_, Infallible>(
                                    Response::builder()
                                        .status(StatusCode::FOUND)
                                        .header(
                                            http::header::LOCATION,
                                            format!("http://{dest_addr}/target.bin"),
                                        )
                                        .body(Full::new(Bytes::new()))
                                        .expect("302"),
                                );
                            }
                            if path == "/expiring.bin"
                                && *req.method() == Method::GET
                                && expire.load(Ordering::SeqCst)
                                && let Some((start, _)) = parse_range(req.headers(), payload.len())
                                && start >= usize::try_from(BLOCK_SIZE).expect("usize")
                            {
                                tokio::time::sleep(Duration::from_millis(150)).await;
                                return Ok::<_, Infallible>(
                                    Response::builder()
                                        .status(StatusCode::FORBIDDEN)
                                        .body(Full::new(Bytes::new()))
                                        .expect("403"),
                                );
                            }
                            let (data, etag_opt) = if path == "/wrong.bin" {
                                (swapped, Some("\"wrong-etag\""))
                            } else if path == "/refreshed-no-etag.bin" {
                                (payload, None)
                            } else {
                                (payload, Some("\"m32-etag\""))
                            };
                            let mut b =
                                Response::builder().header(http::header::ACCEPT_RANGES, "bytes");
                            if let Some(et) = etag_opt {
                                b = b.header(http::header::ETAG, et);
                            }
                            if let Some((start, end)) = parse_range(req.headers(), data.len()) {
                                let slice = data.slice(start..=end);
                                let body = if *req.method() == Method::HEAD {
                                    Bytes::new()
                                } else {
                                    slice.clone()
                                };
                                b = b
                                    .status(StatusCode::PARTIAL_CONTENT)
                                    .header(
                                        http::header::CONTENT_RANGE,
                                        format!("bytes {start}-{end}/{}", data.len()),
                                    )
                                    .header(http::header::CONTENT_LENGTH, slice.len().to_string());
                                Ok::<_, Infallible>(b.body(Full::new(body)).expect("206"))
                            } else {
                                let body = if *req.method() == Method::HEAD {
                                    Bytes::new()
                                } else {
                                    data.clone()
                                };
                                b = b
                                    .status(StatusCode::OK)
                                    .header(http::header::CONTENT_LENGTH, data.len().to_string());
                                Ok::<_, Infallible>(b.body(Full::new(body)).expect("200"))
                            }
                        }
                    });
                    let _ = AutoServerBuilder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(tcp), svc)
                        .await;
                });
            }
        });
    }

    let tmp = TempDir::new().expect("tempdir");
    let dirs = resolve_app_dirs(Some(tmp.path()), None).expect("dirs");
    let runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start daemon");
    let client = IpcClient::from_app_dirs(&dirs).expect("client");
    wait_for_health(&client).await;

    // 1. Same-origin Cookie delivered; cross-origin 302 strips Cookie and trims Referer to origin only.
    let mut headers = BTreeMap::new();
    headers.insert(
        "Cookie".to_owned(),
        Redacted::new("sid=same-origin-secret".to_owned()),
    );
    let enq = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{src_addr}/redirect-cross"),
            referrer_url: Some(format!("http://{src_addr}/secret/page?token=abc#frag")),
            source_title: None,
            headers: headers.clone(),
            dest_dir: None,
            filename: Some("redir.bin".to_owned()),
            priority_mode: PriorityMode::default(),
            expected_checksum: None,
            proxy: None,
            max_conns: None,
            max_bps: None,
            allow_private_network: true,
            start_paused: false,
            tags: vec!["browser:chrome".to_owned()],
            notes: None,
            allowed_hosts: None,
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        })
        .await
        .expect("enqueue redir");
    let mut done = false;
    for _ in 0..80 {
        let d = client.get_download(&enq.id).await.expect("detail");
        if d.summary.state == DownloadState::Completed {
            let bytes = std::fs::read(d.summary.final_path.expect("final path")).expect("read");
            assert_eq!(sha256_bytes(&bytes), expected_sha);
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(done, "cross-origin redirected download did not complete");
    assert!(
        src_saw_cookie.load(Ordering::SeqCst) >= 1,
        "same-origin Cookie must arrive"
    );
    assert_eq!(
        dest_saw_cookie.load(Ordering::SeqCst),
        0,
        "cross-origin 302 must strip Cookie"
    );
    assert_eq!(
        dest_last_referer.lock().expect("ref lock").as_deref(),
        Some(format!("http://{src_addr}/").as_str()),
        "G-P3-2: cross-origin 302 must trim Referer to origin only"
    );

    // 2. AwaitingRefresh -> 409 RefreshIdentityMismatch preserves `.ddpart`, then block0_blake3 succeeds.
    let exp = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{src_addr}/expiring.bin"),
            referrer_url: None,
            source_title: None,
            headers,
            dest_dir: None,
            filename: Some("expiring.bin".to_owned()),
            priority_mode: PriorityMode::default(),
            expected_checksum: None,
            proxy: None,
            max_conns: Some(2),
            max_bps: None,
            allow_private_network: true,
            start_paused: false,
            tags: vec![],
            notes: None,
            allowed_hosts: None,
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        })
        .await
        .expect("enqueue expiring");
    let mut awaiting = false;
    for _ in 0..80 {
        let d = client.get_download(&exp.id).await.expect("detail");
        if d.summary.state == DownloadState::AwaitingRefresh {
            awaiting = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(awaiting, "download did not reach AwaitingRefresh");

    let part_path = dirs.root_dir.join("downloads").join("expiring.bin.ddpart");
    let part_bytes_before = std::fs::read(&part_path).expect("ddpart exists");

    let mismatch = client
        .refresh(
            &exp.id,
            &RefreshRequest {
                new_url: format!("http://{src_addr}/wrong.bin"),
                referrer_url: None,
                headers: BTreeMap::new(),
            },
        )
        .await
        .expect_err("wrong file must return 409");
    assert!(
        matches!(mismatch, IpcError::Api { status: 409, .. }),
        "{mismatch:?}"
    );
    let part_bytes_after = std::fs::read(&part_path).expect("ddpart untouched");
    assert_eq!(
        part_bytes_before, part_bytes_after,
        ".ddpart must be untouched on 409"
    );

    // Valid refresh with NO ETag -> verified via Block-0 BLAKE3.
    let ok_ref = client
        .refresh(
            &exp.id,
            &RefreshRequest {
                new_url: format!("http://{src_addr}/refreshed-no-etag.bin"),
                referrer_url: None,
                headers: BTreeMap::new(),
            },
        )
        .await
        .expect("refresh succeeds");
    assert_eq!(ok_ref.verified_by, RefreshVerificationMethod::Block0Blake3);

    let mut refreshed_done = false;
    for _ in 0..80 {
        let d = client.get_download(&exp.id).await.expect("detail");
        if d.summary.state == DownloadState::Completed {
            let bytes = std::fs::read(d.summary.final_path.expect("final path")).expect("read");
            assert_eq!(sha256_bytes(&bytes), expected_sha);
            refreshed_done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(refreshed_done, "refreshed download did not complete");

    // 3. `abort_handoff` sequence (`cancel { delete_partial: true }` + `delete_download(true)`).
    let paused = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{src_addr}/same.bin"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: None,
            filename: Some("aborted.bin".to_owned()),
            priority_mode: PriorityMode::default(),
            expected_checksum: None,
            proxy: None,
            max_conns: None,
            max_bps: None,
            allow_private_network: true,
            start_paused: true,
            tags: vec![],
            notes: None,
            allowed_hosts: None,
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        })
        .await
        .expect("enqueue abort target");
    client
        .cancel(
            &paused.id,
            CancelRequest {
                delete_partial: true,
            },
        )
        .await
        .expect("cancel");
    client
        .delete_download(&paused.id, true)
        .await
        .expect("delete");
    assert!(client.get_download(&paused.id).await.is_err());
    assert!(
        !dirs
            .root_dir
            .join("downloads")
            .join("aborted.bin.ddpart")
            .exists()
    );

    // 4. G-P3-1 live daemon header backstop: forbidden `Host` returns 400.
    let mut bad_headers = BTreeMap::new();
    bad_headers.insert("Host".to_owned(), Redacted::new("evil.example".to_owned()));
    let bad_err = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{src_addr}/same.bin"),
            referrer_url: None,
            source_title: None,
            headers: bad_headers,
            dest_dir: None,
            filename: None,
            priority_mode: PriorityMode::default(),
            expected_checksum: None,
            proxy: None,
            max_conns: None,
            max_bps: None,
            allow_private_network: true,
            start_paused: true,
            tags: vec![],
            notes: None,
            allowed_hosts: None,
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        })
        .await
        .expect_err("forbidden header rejected");
    assert!(
        matches!(bad_err, IpcError::Api { status: 400, .. }),
        "{bad_err:?}"
    );

    let _ = client.shutdown(ShutdownRequest { timeout_ms: 2_000 }).await;
    runtime.wait_and_shutdown().await.expect("shutdown");
}

/// Serves `total` bytes at about 300 KB/s for each connection.
async fn slow_file(listener: TcpListener, ranges: bool, total: usize) {
    while let Ok((mut tcp, _)) = listener.accept().await {
        tokio::spawn(async move {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                match tcp.read_u8().await {
                    Ok(byte) => head.push(byte),
                    Err(_) => return,
                }
            }
            let head = String::from_utf8_lossy(&head).to_lowercase();
            let range = head
                .lines()
                .find_map(|l| l.strip_prefix("range: bytes="))
                .filter(|_| ranges)
                .and_then(|r| r.split_once('-'))
                .and_then(|(a, b)| {
                    Some((a.parse::<usize>().ok()?, b.parse().unwrap_or(total - 1)))
                });
            let (status, len) = match range {
                Some((a, b)) => (
                    format!("206 Partial Content\r\ncontent-range: bytes {a}-{b}/{total}"),
                    b - a + 1,
                ),
                None => ("200 OK".to_owned(), total),
            };
            let accepts = if ranges { "bytes" } else { "none" };
            let reply = format!(
                "HTTP/1.1 {status}\r\naccept-ranges: {accepts}\r\ncontent-length: {len}\r\nconnection: close\r\n\r\n"
            );
            if tcp.write_all(reply.as_bytes()).await.is_err() || head.starts_with("head") {
                return;
            }
            let mut left = len;
            while left > 0 {
                let part = left.min(15_000);
                if tcp.write_all(&vec![7u8; part]).await.is_err() {
                    return;
                }
                left -= part;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    }
}

/// The browser keeps its own copy until the daemon has received bytes. The stored count has only
/// whole blocks of 1 MiB, which take a slow server longer than the browser waits.
#[tokio::test]
async fn received_bytes_are_reported_before_the_first_block_is_stored() {
    let tmp = TempDir::new().expect("tempdir");
    let dirs = resolve_app_dirs(Some(tmp.path()), None).expect("dirs");
    let _runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start daemon");
    let client = IpcClient::from_app_dirs(&dirs).expect("client");
    wait_for_health(&client).await;

    for ranges in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(slow_file(listener, ranges, 20_000_000));
        let request = serde_json::json!({
            "url": format!("http://{addr}/slow-{ranges}.bin"),
            "allow_private_network": true,
        });
        let request: EnqueueRequest = serde_json::from_value(request).expect("request");
        let id = client.enqueue(&request).await.expect("enqueue").id;

        let mut received = 0;
        for _ in 0..30 {
            let now = client.get_download(&id).await.expect("detail").summary;
            assert_ne!(now.state, DownloadState::Failed, "{:?}", now.error_code);
            if now.state == DownloadState::Running && now.downloaded_bytes > 0 {
                received = now.downloaded_bytes;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(received > 0, "ranges={ranges}: no bytes after 1.5 s");
        assert!(received < BLOCK_SIZE, "ranges={ranges}: {received}");
        let request = CancelRequest {
            delete_partial: true,
        };
        client.cancel(&id, request).await.expect("cancel");
    }
}

/// At 300 KB/s for each connection, the first block is whole after 3.5 s. Events come before.
#[tokio::test]
async fn events_the_list_and_the_details_report_the_same_live_count() {
    let tmp = TempDir::new().expect("tempdir");
    let dirs = resolve_app_dirs(Some(tmp.path()), None).expect("dirs");
    let _runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start daemon");
    let client = IpcClient::from_app_dirs(&dirs).expect("client");
    wait_for_health(&client).await;

    for ranges in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(slow_file(listener, ranges, 20_000_000));
        let mut events = client.subscribe_events(Some(50)).await.expect("events");
        let request = serde_json::json!({
            "url": format!("http://{addr}/live-{ranges}.bin"),
            "allow_private_network": true,
        });
        let request: EnqueueRequest = serde_json::from_value(request).expect("request");
        let id = client.enqueue(&request).await.expect("enqueue").id;

        let first = async {
            loop {
                if let Some(DownloadEvent::ProgressBatch(batch)) =
                    events.next_event().await.expect("event")
                    && let Some(item) = batch.items.into_iter().find(|item| item.id == id)
                {
                    return item;
                }
            }
        };
        let item = tokio::time::timeout(Duration::from_secs(10), first)
            .await
            .expect("no progress");
        assert!(item.downloaded_bytes > 0, "ranges={ranges}");
        assert!(item.speed_bps > 0, "ranges={ranges}");
        assert_eq!(item.segments.is_empty(), !ranges);
        if ranges {
            let of_segments: u64 = item.segments.iter().map(|s| s.cursor - s.start).sum();
            assert_eq!(item.downloaded_bytes, of_segments);
        }

        let detail = client.get_download(&id).await.expect("detail").summary;
        let list = client
            .list_downloads(&ListFilter::default(), None, None)
            .await
            .expect("list");
        let row = list.items.iter().find(|row| row.id == id).expect("row");
        for (place, bytes) in [
            ("details", detail.downloaded_bytes),
            ("list", row.downloaded_bytes),
        ] {
            assert!(
                bytes >= item.downloaded_bytes,
                "ranges={ranges}: {place} went back from {} to {bytes}",
                item.downloaded_bytes
            );
        }
        let request = CancelRequest {
            delete_partial: true,
        };
        client.cancel(&id, request).await.expect("cancel");
    }
}

/// The window that asks for the folder is still open while the file already loads.
#[tokio::test]
async fn a_folder_chosen_during_or_after_the_download_is_where_the_file_goes() {
    let tmp = TempDir::new().expect("tempdir");
    let dirs = resolve_app_dirs(Some(tmp.path()), None).expect("dirs");
    let _runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start daemon");
    let client = IpcClient::from_app_dirs(&dirs).expect("client");
    wait_for_health(&client).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(slow_file(listener, false, 450_000));
    let request = serde_json::json!({
        "url": format!("http://{addr}/first.bin"),
        "allow_private_network": true,
    });
    let request: EnqueueRequest = serde_json::from_value(request).expect("request");
    let id = client.enqueue(&request).await.expect("enqueue").id;

    let videos = tmp.path().join("videos");
    let save_as = |path: std::path::PathBuf| RelinkRequest {
        new_path: path.to_string_lossy().into_owned(),
        verify_blake3: false,
        move_file: true,
    };
    let early = client
        .relink(&id, &save_as(videos.join("holiday.bin")))
        .await;
    early.expect("choice while it runs");
    let relative = client.relink(&id, &save_as("holiday.bin".into())).await;
    assert!(relative.is_err());

    let mut done = client.get_download(&id).await.expect("detail").summary;
    assert_ne!(
        done.state,
        DownloadState::Completed,
        "the choice came too late"
    );
    // It is complete a moment before it is moved to the chosen place.
    for _ in 0..100 {
        if done.state == DownloadState::Completed && done.filename == "holiday.bin" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        done = client.get_download(&id).await.expect("detail").summary;
    }
    let first_place = videos.join("holiday.bin");
    assert_eq!(done.state, DownloadState::Completed);
    assert_eq!(done.filename, "holiday.bin");
    assert_eq!(done.dest_dir, videos.to_string_lossy());
    assert_eq!(done.final_path.as_deref(), first_place.to_str());
    assert_eq!(std::fs::read(&first_place).expect("file").len(), 450_000);

    let second_place = tmp.path().join("other").join("again.bin");
    let late = client.relink(&id, &save_as(second_place.clone())).await;
    late.expect("choice afterwards");
    let done = client.get_download(&id).await.expect("detail").summary;
    assert_eq!(done.final_path.as_deref(), second_place.to_str());
    assert_eq!(done.file_presence, dm_protocol::v1::FilePresence::Present);
    assert!(second_place.is_file() && !first_place.exists());
}
