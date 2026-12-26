use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{
    AdaptiveThrottleConfig, DownloadEvent, DownloadState, EnqueueRequest, PriorityMode,
    RoutingRuleSpec, RuleTestRequest, ScheduleConfig, ScheduleSlot, ShutdownRequest,
};
use http::{Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use tempfile::TempDir;
use tokio::net::TcpListener;

async fn spawn_iso_mock() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let payload = Bytes::from(vec![0x42u8; 64 * 1024]);
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                break;
            };
            let payload = payload.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let payload = payload.clone();
                    async move {
                        let resp = Response::builder()
                            .status(StatusCode::OK)
                            .header("accept-ranges", "bytes")
                            .header("content-length", payload.len().to_string())
                            .header("content-type", "application/x-iso9660-image")
                            .body(Full::new(if *req.method() == Method::HEAD {
                                Bytes::new()
                            } else {
                                payload
                            }))
                            .expect("resp");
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

#[allow(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rules_crud_dry_run_parity_hostile_rejection_and_schedule_persistence() {
    let addr = spawn_iso_mock().await;
    let portable = TempDir::new().expect("portable");
    let dest = TempDir::new().expect("dest");
    let iso_dir = dest.path().join("ISOs");
    std::fs::create_dir_all(&iso_dir).expect("iso dir");

    let dirs = resolve_app_dirs(Some(portable.path()), None).expect("dirs");
    let mut cfg = DaemonConfig::from_app_dirs(dirs.clone());
    cfg.default_dest_dir = dest.path().to_path_buf();
    let runtime = DaemonRuntime::start(cfg).await.expect("start daemon");
    let client = IpcClient::from_app_dirs(&dirs).expect("client");
    wait_for_health(&client).await;

    // 1. Oversized regex (> 512 bytes) MUST be rejected cleanly.
    let bad_regex = RoutingRuleSpec {
        id: None,
        priority: 1,
        enabled: true,
        name: "Huge Regex".into(),
        match_domain_glob: None,
        match_mime_glob: None,
        match_ext_glob: None,
        match_url_regex: Some("a".repeat(600)),
        min_size_bytes: None,
        max_size_bytes: None,
        target_dir: iso_dir.to_string_lossy().into_owned(),
        filename_template: "{name}.{ext}".into(),
        category: "Bad".into(),
        priority_mode: PriorityMode::NormalSegmented,
    };
    assert!(
        client.create_rule(&bad_regex).await.is_err(),
        "oversized regex must be rejected"
    );

    // 2. Hostile traversal template in dry-run test stays safely confined via SafeDestPath.
    let traversal_test = client
        .test_rule(&RuleTestRequest {
            url: format!("http://{addr}/evil.iso"),
            mime: None,
            filename: Some("../../evil.iso".into()),
            size_bytes: Some(1024),
            candidate_rule: Some(RoutingRuleSpec {
                id: None,
                priority: 1,
                enabled: true,
                name: "Traversal Test".into(),
                match_domain_glob: None,
                match_mime_glob: None,
                match_ext_glob: Some("iso".into()),
                match_url_regex: None,
                min_size_bytes: None,
                max_size_bytes: None,
                target_dir: iso_dir.to_string_lossy().into_owned(),
                filename_template: "../../{name}.{ext}".into(),
                category: "ISOs".into(),
                priority_mode: PriorityMode::NormalSegmented,
            }),
        })
        .await
        .expect("dry run traversal");
    assert!(
        !traversal_test.resolved_filename.contains(".."),
        "SafeDestPath must neutralize .. in template: {traversal_test:?}"
    );

    // 3. Create + update rule, verify dry-run preview matches real enqueue RuleApplied event.
    let created = client
        .create_rule(&RoutingRuleSpec {
            id: None,
            priority: 10,
            enabled: true,
            name: "ISO Rule".into(),
            match_domain_glob: None,
            match_mime_glob: None,
            match_ext_glob: Some("iso".into()),
            match_url_regex: None,
            min_size_bytes: None,
            max_size_bytes: None,
            target_dir: iso_dir.to_string_lossy().into_owned(),
            filename_template: "{name}.{ext}".into(),
            category: "ISOs".into(),
            priority_mode: PriorityMode::NormalSegmented,
        })
        .await
        .expect("create rule");
    let rule_id = created.id.clone().expect("rule id");

    let mut updated_spec = created.clone();
    updated_spec.name = "Updated ISO Rule".into();
    updated_spec.priority = 5;
    let updated = client
        .update_rule(&rule_id, &updated_spec)
        .await
        .expect("update rule");
    assert_eq!(updated.name, "Updated ISO Rule");
    assert_eq!(updated.priority, 5);

    let dry_run = client
        .test_rule(&RuleTestRequest {
            url: format!("http://{addr}/ubuntu-24.04.iso"),
            mime: Some("application/x-iso9660-image".into()),
            filename: Some("ubuntu-24.04.iso".into()),
            size_bytes: Some(64 * 1024),
            candidate_rule: None,
        })
        .await
        .expect("dry run match");
    assert!(dry_run.matched);
    assert_eq!(dry_run.rule_id.as_deref(), Some(rule_id.as_str()));
    assert_eq!(dry_run.category, "ISOs");

    let mut events = client.subscribe_events(Some(100)).await.expect("ws");
    let enq = client
        .enqueue(&EnqueueRequest {
            url: format!("http://{addr}/ubuntu-24.04.iso"),
            referrer_url: None,
            source_title: None,
            headers: BTreeMap::new(),
            dest_dir: None,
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
        })
        .await
        .expect("enqueue iso");

    let mut saw_rule_applied = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(Some(DownloadEvent::RuleApplied {
            id,
            rule_id: applied_id,
            category,
            ..
        }))) = tokio::time::timeout(Duration::from_millis(250), events.next_event()).await
            && id == enq.id
        {
            assert_eq!(applied_id.as_deref(), Some(rule_id.as_str()));
            assert_eq!(category, "ISOs");
            saw_rule_applied = true;
            break;
        }
    }
    assert!(
        saw_rule_applied,
        "expected RuleApplied event on matching enqueue"
    );

    // Wait for completion so test cleanup doesn't race active IO.
    for _ in 0..80 {
        let d = client.get_download(&enq.id).await.expect("get");
        if d.summary.state == DownloadState::Completed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // 4. Delete rule cleanly.
    client.delete_rule(&rule_id).await.expect("delete rule");
    assert_eq!(client.list_rules().await.expect("list rules").len(), 0);

    // 5. Schedule round-trip + stats additive throttle fields.
    let mut sched = ScheduleConfig {
        enabled: true,
        slots: vec![ScheduleSlot::CapBps { bps: 3_000_000 }; 168],
        adaptive: AdaptiveThrottleConfig {
            enabled: true,
            spike_threshold_ms: 80,
            min_floor_bps: 512 * 1024,
            detect_fullscreen: false,
        },
    };
    sched.slots[0] = ScheduleSlot::Paused;
    let saved_sched = client
        .update_schedule(&sched)
        .await
        .expect("update schedule");
    assert!(saved_sched.enabled);
    assert_eq!(saved_sched.adaptive.spike_threshold_ms, 80);
    let loaded_sched = client.get_schedule().await.expect("get schedule");
    assert_eq!(loaded_sched, saved_sched);

    let stats = client.stats().await.expect("stats");
    assert!(stats.throttle_reason.is_some());

    let _ = client.shutdown(ShutdownRequest { timeout_ms: 2_000 }).await;
    runtime.wait_and_shutdown().await.expect("shutdown");
}
