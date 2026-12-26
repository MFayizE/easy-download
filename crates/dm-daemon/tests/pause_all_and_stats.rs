use std::collections::{BTreeMap, HashSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{
    DownloadEvent, DownloadState, EnqueueRequest, ListFilter, PriorityMode, SettingsPatch,
    ShutdownRequest,
};
use http::{Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use tempfile::TempDir;
use tokio::net::TcpListener;

async fn spawn_slow_mock(hit_order: Arc<Mutex<Vec<String>>>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("mock addr");
    let payload = Bytes::from(vec![0x5Au8; 64 * 1024]);

    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let hit_order = Arc::clone(&hit_order);
            let payload = payload.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let hit_order = Arc::clone(&hit_order);
                    let payload = payload.clone();
                    async move {
                        let path = req.uri().path().to_owned();
                        if *req.method() == Method::GET {
                            if let Ok(mut g) = hit_order.lock() {
                                g.push(path.clone());
                            }
                            // Hold GET open so the first 2 stay Running while the other 10 stay Queued.
                            tokio::time::sleep(Duration::from_secs(5)).await;
                        }
                        let resp = Response::builder()
                            .status(StatusCode::OK)
                            .header("accept-ranges", "bytes")
                            .header("content-length", payload.len().to_string())
                            .header("etag", "\"slow-etag\"")
                            .body(Full::new(if *req.method() == Method::HEAD {
                                Bytes::new()
                            } else {
                                payload
                            }))
                            .expect("build resp");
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

fn enqueue_req(url: String, dest_dir: String) -> EnqueueRequest {
    EnqueueRequest {
        url,
        referrer_url: None,
        source_title: None,
        headers: BTreeMap::new(),
        dest_dir: Some(dest_dir),
        filename: None,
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
    }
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

#[allow(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pause_all_persists_queued_and_running_and_resume_all_preserves_order() {
    let hit_order = Arc::new(Mutex::new(Vec::<String>::new()));
    let addr = spawn_slow_mock(Arc::clone(&hit_order)).await;

    let portable_dir = TempDir::new().expect("portable temp");
    let dest_dir = TempDir::new().expect("dest temp");
    let dest_str = dest_dir.path().to_string_lossy().into_owned();
    let dirs = resolve_app_dirs(Some(portable_dir.path()), None).expect("dirs");

    let mut cfg = DaemonConfig::from_app_dirs(dirs.clone());
    cfg.default_dest_dir = dest_dir.path().to_path_buf();
    let runtime = DaemonRuntime::start(cfg).await.expect("start daemon");

    let client = IpcClient::from_app_dirs(&dirs).expect("ipc client");
    wait_for_health(&client).await;

    // Cap concurrency to 2 so 2 stay Running and 10 stay Queued.
    client
        .update_settings(&SettingsPatch {
            max_concurrent_downloads: Some(2),
            ..SettingsPatch::default()
        })
        .await
        .expect("update max_concurrent_downloads");

    let mut events = client
        .subscribe_events(Some(100))
        .await
        .expect("subscribe ws");

    let mut ids = Vec::new();
    for i in 0..12u32 {
        let resp = client
            .enqueue(&enqueue_req(
                format!("http://{addr}/item-{i:02}.bin"),
                dest_str.clone(),
            ))
            .await
            .expect("enqueue");
        ids.push(resp.id);
    }

    // Wait briefly until 2 are actively running/probing and 10 are queued.
    let mut pre_stats = client.stats().await.expect("stats");
    for _ in 0..30 {
        if pre_stats.active == 2 && pre_stats.queued == 10 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        pre_stats = client.stats().await.expect("stats");
    }
    assert_eq!(pre_stats.active, 2, "expected 2 active, got {pre_stats:?}");
    assert_eq!(
        pre_stats.queued, 10,
        "expected 10 queued, got {pre_stats:?}"
    );
    assert_eq!(
        pre_stats.counts_by_category.get("General").copied(),
        Some(12)
    );

    // Pause all: must return 12 (2 running + 10 queued).
    let affected = client.pause_all().await.expect("pause_all");
    assert_eq!(affected, 12, "pause_all must report all 12 items");

    // Collect 12 StateChanged { to: Paused } events from the WS stream.
    let mut paused_events = HashSet::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while paused_events.len() < 12 && tokio::time::Instant::now() < deadline {
        if let Ok(Ok(Some(DownloadEvent::StateChanged { id, to, .. }))) =
            tokio::time::timeout(Duration::from_millis(250), events.next_event()).await
            && to == DownloadState::Paused
        {
            paused_events.insert(id);
        }
    }
    assert_eq!(
        paused_events.len(),
        12,
        "expected 12 Paused StateChanged events, got {}",
        paused_events.len()
    );

    // Every item must be Paused via GET /v1/downloads and GET /v1/stats.
    let list = client
        .list_downloads(&ListFilter::default(), Some(50), None)
        .await
        .expect("list");
    assert_eq!(list.items.len(), 12);
    for item in &list.items {
        assert_eq!(
            item.state,
            DownloadState::Paused,
            "item {} not Paused",
            item.id
        );
    }
    // The filter arrives through the route, and a page goes on under the same filter.
    let mut filter = ListFilter {
        states: vec![DownloadState::Running, DownloadState::Paused],
        category: Some("General".to_owned()),
        created_after_ms: list.items.last().map(|oldest| oldest.created_at),
        min_bytes: None,
    };
    let first = client.list_downloads(&filter, Some(7), None).await;
    let first = first.expect("first page");
    let next = first.next_cursor.as_deref();
    let rest = client.list_downloads(&filter, Some(7), next).await;
    let mut pages = first.items.clone();
    pages.extend(rest.expect("second page").items);
    assert_eq!(pages, list.items);
    filter.states = vec![DownloadState::Running];
    let running = client.list_downloads(&filter, None, None).await;
    assert_eq!(running.expect("running").items, []);
    filter.states.clear();
    filter.min_bytes = Some(u64::from(u32::MAX));
    let large = client.list_downloads(&filter, None, None).await;
    assert_eq!(large.expect("large").items, []);

    let paused_stats = client.stats().await.expect("paused stats");
    assert_eq!(
        paused_stats.counts_by_state.get("Paused").copied(),
        Some(12)
    );
    assert_eq!(paused_stats.active, 0);
    assert_eq!(paused_stats.queued, 0);

    // Restart daemon: all 12 MUST remain Paused (zero auto-start).
    client
        .shutdown(ShutdownRequest { timeout_ms: 2_000 })
        .await
        .expect("shutdown 1");
    runtime.wait_and_shutdown().await.expect("shutdown ok");

    hit_order.lock().expect("lock").clear();

    let mut cfg2 = DaemonConfig::from_app_dirs(dirs.clone());
    cfg2.default_dest_dir = dest_dir.path().to_path_buf();
    let runtime2 = DaemonRuntime::start(cfg2).await.expect("restart daemon");
    let client2 = IpcClient::from_app_dirs(&dirs).expect("ipc client 2");
    wait_for_health(&client2).await;

    tokio::time::sleep(Duration::from_millis(250)).await;
    let after_restart_stats = client2.stats().await.expect("stats after restart");
    assert_eq!(
        after_restart_stats.counts_by_state.get("Paused").copied(),
        Some(12),
        "all 12 must stay Paused after restart"
    );
    assert_eq!(after_restart_stats.active, 0);
    assert_eq!(after_restart_stats.queued, 0);
    assert!(
        hit_order.lock().expect("lock").is_empty(),
        "no download may auto-start on restart"
    );

    // resume_all must re-admit all 12 in original queue order (item-00 and item-01 first).
    let resumed = client2.resume_all(false).await.expect("resume_all");
    assert_eq!(resumed, 12);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while hit_order.lock().expect("lock").len() < 2 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let mut first_two: Vec<String> = hit_order
        .lock()
        .expect("lock")
        .iter()
        .take(2)
        .cloned()
        .collect();
    first_two.sort();
    assert_eq!(
        first_two,
        vec!["/item-00.bin".to_owned(), "/item-01.bin".to_owned()],
        "resume_all must preserve original queue order"
    );

    let _ = client2.pause_all().await;
    let _ = client2
        .shutdown(ShutdownRequest { timeout_ms: 2_000 })
        .await;
    runtime2.wait_and_shutdown().await.expect("shutdown 2 ok");
}
