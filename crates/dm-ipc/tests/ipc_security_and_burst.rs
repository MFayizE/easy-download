#![cfg(all(feature = "client", feature = "server"))]

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use dm_ipc::{
    ApiError, BearerToken, BoxFuture, DaemonService, IpcClient, IpcEndpoint, IpcError,
    MAX_IPC_BODY_BYTES, serve_ipc,
};
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadEvent, DownloadState, DownloadStatsResponse,
    EnqueueRequest, EnqueueResponse, FilePresence, HealthResponse, ListDownloadsResponse,
    ListFilter, ProgressBatch, RefreshRequest, RefreshResponse, RelinkRequest, RelinkResponse,
    ResumeRequest, RoutingRuleSpec, SearchResponse, SettingsPatch, SettingsView, ShutdownRequest,
    VerifyRequest, VerifyResponse,
};
use http::{Method, StatusCode};
use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

struct MockDaemon {
    tx: broadcast::Sender<DownloadEvent>,
    portable: bool,
}

impl MockDaemon {
    fn new(portable: bool) -> Self {
        let (tx, _) = broadcast::channel(64);
        Self { tx, portable }
    }
}

impl DaemonService for MockDaemon {
    fn health(&self) -> BoxFuture<'_, Result<HealthResponse, ApiError>> {
        let portable = self.portable;
        Box::pin(async move {
            Ok(HealthResponse {
                api_version: 1,
                daemon_version: "0.1.0-test".to_owned(),
                pid: std::process::id(),
                portable,
                uptime_ms: 42,
                active_downloads: 0,
                insecure: false,
                supports_allowed_hosts: true,
                replaced: false,
                can_restart: Some(true),
            })
        })
    }

    fn stats(&self) -> BoxFuture<'_, Result<DownloadStatsResponse, ApiError>> {
        Box::pin(async { Ok(DownloadStatsResponse::default()) })
    }

    fn request_shutdown(&self, _req: ShutdownRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    fn enqueue(&self, _req: EnqueueRequest) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        Box::pin(async {
            Ok(EnqueueResponse {
                id: "mock-id".to_owned(),
                state: DownloadState::Queued,
                dedup_warning: None,
            })
        })
    }

    fn list_downloads(
        &self,
        _filter: ListFilter,
        _limit: u32,
        _cursor: Option<String>,
    ) -> BoxFuture<'_, Result<ListDownloadsResponse, ApiError>> {
        Box::pin(async {
            Ok(ListDownloadsResponse {
                items: Vec::new(),
                next_cursor: None,
            })
        })
    }

    fn get_download(&self, id: String) -> BoxFuture<'_, Result<DownloadDetail, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(format!("missing {id}"))) })
    }

    fn pause(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    fn pause_all(&self) -> BoxFuture<'_, Result<u32, ApiError>> {
        Box::pin(async { Ok(0) })
    }

    fn resume(&self, _id: String, _req: ResumeRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    fn resume_all(&self, _restart: bool) -> BoxFuture<'_, Result<u32, ApiError>> {
        Box::pin(async { Ok(0) })
    }

    fn cancel(&self, _id: String, _req: CancelRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    fn delete_download(
        &self,
        _id: String,
        _removal: dm_ipc::FileRemoval,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    fn refresh(
        &self,
        id: String,
        _req: RefreshRequest,
    ) -> BoxFuture<'_, Result<RefreshResponse, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(id)) })
    }

    fn relink(
        &self,
        id: String,
        _req: RelinkRequest,
    ) -> BoxFuture<'_, Result<RelinkResponse, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(id)) })
    }

    fn verify(
        &self,
        id: String,
        _req: VerifyRequest,
    ) -> BoxFuture<'_, Result<VerifyResponse, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(id)) })
    }

    fn search_history(
        &self,
        _query: String,
        _presence: Option<FilePresence>,
        _limit: u32,
        _offset: u32,
    ) -> BoxFuture<'_, Result<SearchResponse, ApiError>> {
        Box::pin(async {
            Ok(SearchResponse {
                items: Vec::new(),
                total_estimate: 0,
                elapsed_ms: 0,
            })
        })
    }

    fn get_settings(&self) -> BoxFuture<'_, Result<SettingsView, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("settings")) })
    }

    fn update_settings(
        &self,
        _patch: SettingsPatch,
    ) -> BoxFuture<'_, Result<SettingsView, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("settings")) })
    }

    fn list_rules(&self) -> BoxFuture<'_, Result<Vec<RoutingRuleSpec>, ApiError>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn create_rule(
        &self,
        rule: RoutingRuleSpec,
    ) -> BoxFuture<'_, Result<RoutingRuleSpec, ApiError>> {
        Box::pin(async move { Ok(rule) })
    }

    fn update_rule(
        &self,
        id: String,
        mut rule: RoutingRuleSpec,
    ) -> BoxFuture<'_, Result<RoutingRuleSpec, ApiError>> {
        rule.id = Some(id);
        Box::pin(async move { Ok(rule) })
    }

    fn delete_rule(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }

    fn test_rule(
        &self,
        _req: dm_protocol::v1::RuleTestRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::RuleTestResponse, ApiError>> {
        Box::pin(async {
            Ok(dm_protocol::v1::RuleTestResponse {
                matched: false,
                rule_id: None,
                rule_name: None,
                resolved_dest_dir: "/tmp".to_owned(),
                resolved_filename: "file.bin".to_owned(),
                category: "General".to_owned(),
                priority_mode: dm_protocol::v1::PriorityMode::NormalSegmented,
                validation_error: None,
            })
        })
    }

    fn get_schedule(&self) -> BoxFuture<'_, Result<dm_protocol::v1::ScheduleConfig, ApiError>> {
        Box::pin(async { Ok(dm_protocol::v1::ScheduleConfig::default()) })
    }

    fn update_schedule(
        &self,
        schedule: dm_protocol::v1::ScheduleConfig,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::ScheduleConfig, ApiError>> {
        Box::pin(async move { Ok(schedule) })
    }

    fn subscribe_events(&self) -> broadcast::Receiver<DownloadEvent> {
        self.tx.subscribe()
    }
}

async fn wait_for_health(client: &IpcClient) -> HealthResponse {
    for _ in 0..40 {
        if let Ok(h) = client.health().await {
            return h;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    client.health().await.expect("daemon health ready")
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn fifty_concurrent_clients_succeed_without_pipe_busy_and_security_guards_hold() {
    let dir = TempDir::new().expect("tempdir");
    let app_dirs = resolve_app_dirs(Some(dir.path()), None).expect("portable dirs");
    let endpoint = IpcEndpoint::from_app_dirs(&app_dirs).expect("endpoint");
    let token = BearerToken::generate().expect("generate token");
    token
        .write_to_file(&IpcEndpoint::token_path(&app_dirs))
        .expect("write token");

    let daemon = Arc::new(MockDaemon::new(true));
    let shutdown = CancellationToken::new();
    let srv_handle = tokio::spawn(serve_ipc(
        endpoint.clone(),
        token.clone(),
        Arc::clone(&daemon) as Arc<dyn DaemonService>,
        shutdown.clone(),
    ));

    let client = IpcClient::from_app_dirs(&app_dirs).expect("client from dirs");
    let health = wait_for_health(&client).await;
    assert_eq!(health.api_version, 1);
    assert!(health.portable);

    // 1. 50-Concurrent-Client Burst Test: 50/50 200 OK with zero ERROR_PIPE_BUSY.
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..50usize {
        let c = client.clone();
        set.spawn(async move { c.health().await });
    }
    let mut ok_count = 0usize;
    while let Some(res) = set.join_next().await {
        let h = res.expect("join").expect("concurrent health ok");
        assert_eq!(h.api_version, 1);
        ok_count += 1;
    }
    assert_eq!(ok_count, 50);

    // 2. Missing bearer token -> 401 Unauthorized.
    let (status_no_auth, _) = client
        .send_raw(Method::GET, "/v1/health", Bytes::new(), &[], false)
        .await
        .expect("no auth request");
    assert_eq!(status_no_auth, StatusCode::UNAUTHORIZED);

    // 3. Wrong bearer token -> 401 Unauthorized.
    let wrong_client = IpcClient::new(endpoint.clone(), "0".repeat(64));
    let err_wrong = wrong_client.health().await.expect_err("wrong token fails");
    assert!(matches!(err_wrong, IpcError::Unauthorized(_)));

    // 4. Unexpected browser Origin header -> 403 Forbidden.
    let (status_origin, _) = client
        .send_raw(
            Method::GET,
            "/v1/health",
            Bytes::new(),
            &[("origin", "https://evil.example")],
            true,
        )
        .await
        .expect("origin request");
    assert_eq!(status_origin, StatusCode::FORBIDDEN);

    // 5. > 2 MiB JSON body -> 413 Payload Too Large.
    let oversized = Bytes::from(vec![b'a'; MAX_IPC_BODY_BYTES + 1024]);
    let (status_413, _) = client
        .send_raw(
            Method::POST,
            "/v1/downloads",
            oversized,
            &[("content-type", "application/json")],
            true,
        )
        .await
        .expect("oversized request");
    assert_eq!(status_413, StatusCode::PAYLOAD_TOO_LARGE);

    // 6. WebSocket `/v1/events`: discrete events delivered + Lagged resync recovery.
    let mut ws = client
        .subscribe_events(Some(50))
        .await
        .expect("subscribe ws");
    let _ = daemon.tx.send(DownloadEvent::Completed {
        id: "dl-1".to_owned(),
        final_path: "/tmp/file.bin".to_owned(),
        total_bytes: 1234,
        blake3_hex: "abcd".to_owned(),
    });
    let evt = tokio::time::timeout(Duration::from_secs(2), ws.next_event())
        .await
        .expect("ws timeout")
        .expect("ws ok")
        .expect("ws event");
    assert!(matches!(evt, DownloadEvent::Completed { ref id, .. } if id == "dl-1"));

    // Overflow the 64-slot broadcast channel to trigger `Lagged`.
    for seq in 0..100u64 {
        let _ = daemon.tx.send(DownloadEvent::ProgressBatch(ProgressBatch {
            seq,
            ts_ms: 1,
            global_bps: 1000,
            items: Vec::new(),
        }));
    }
    let mut saw_lagged = false;
    for _ in 0..10 {
        if let Ok(Ok(Some(DownloadEvent::Lagged { missed }))) =
            tokio::time::timeout(Duration::from_secs(2), ws.next_event()).await
            && missed > 0
        {
            saw_lagged = true;
            break;
        }
    }
    assert!(saw_lagged, "expected DownloadEvent::Lagged after overflow");

    // 7. Second distinct portable instance on same user does not collide!
    let dir2 = TempDir::new().expect("tempdir 2");
    let app_dirs2 = resolve_app_dirs(Some(dir2.path()), None).expect("portable dirs 2");
    let endpoint2 = IpcEndpoint::from_app_dirs(&app_dirs2).expect("endpoint 2");
    assert_ne!(endpoint, endpoint2);
    let token2 = BearerToken::generate().expect("token 2");
    let shutdown2 = CancellationToken::new();
    let srv2 = tokio::spawn(serve_ipc(
        endpoint2.clone(),
        token2.clone(),
        Arc::new(MockDaemon::new(true)),
        shutdown2.clone(),
    ));
    let client2 = IpcClient::new(endpoint2, token2.expose_secret());
    let h2 = wait_for_health(&client2).await;
    assert!(h2.portable);

    shutdown.cancel();
    shutdown2.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(2), srv_handle).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), srv2).await;
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn g_p3_1_header_validation_blocks_dangerous_headers_and_allows_normal_headers() {
    let dir = TempDir::new().expect("tempdir");
    let app_dirs = resolve_app_dirs(Some(dir.path()), None).expect("portable dirs");
    let endpoint = IpcEndpoint::from_app_dirs(&app_dirs).expect("endpoint");
    let token = BearerToken::generate().expect("token");
    token
        .write_to_file(&IpcEndpoint::token_path(&app_dirs))
        .expect("write token");
    let shutdown = CancellationToken::new();
    let srv_handle = tokio::spawn(serve_ipc(
        endpoint.clone(),
        token.clone(),
        Arc::new(MockDaemon::new(true)),
        shutdown.clone(),
    ));
    let client = IpcClient::from_app_dirs(&app_dirs).expect("client");
    let _ = wait_for_health(&client).await;

    let denied_names = [
        "Host",
        "host",
        "Range",
        "If-Range",
        "Content-Length",
        "Transfer-Encoding",
        "Accept-Encoding",
        "Connection",
        "Upgrade",
        "TE",
        "Expect",
        "Proxy-Authorization",
        "Proxy-Connection",
        "proxy-custom",
    ];
    for name in denied_names {
        let payload = serde_json::json!({
            "url": "https://cdn.example.com/file.bin",
            "headers": { name: "val" }
        });
        let body = Bytes::from(serde_json::to_vec(&payload).expect("json"));
        let (status, resp_body) = client
            .send_raw(
                Method::POST,
                "/v1/downloads",
                body,
                &[("content-type", "application/json")],
                true,
            )
            .await
            .expect("enqueue denied");
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "enqueue must reject {name}"
        );
        let env: serde_json::Value = serde_json::from_slice(&resp_body).expect("error envelope");
        assert!(
            env["error"]["code"].is_string(),
            "missing error envelope for {name}"
        );

        let ref_payload = serde_json::json!({
            "new_url": "https://cdn.example.com/file.bin",
            "headers": { name: "val" }
        });
        let ref_body = Bytes::from(serde_json::to_vec(&ref_payload).expect("json"));
        let (ref_status, _) = client
            .send_raw(
                Method::POST,
                "/v1/downloads/dl-1/refresh",
                ref_body,
                &[("content-type", "application/json")],
                true,
            )
            .await
            .expect("refresh denied");
        assert_eq!(
            ref_status,
            StatusCode::BAD_REQUEST,
            "refresh must reject {name}"
        );
    }

    // Control bytes (CR, LF, NUL, non-ASCII).
    for bad_val in ["a\r\nb", "a\nb", "a\rb", "a\0b", "café"] {
        let payload = serde_json::json!({
            "url": "https://cdn.example.com/file.bin",
            "headers": { "X-Test": bad_val }
        });
        let (status, _) = client
            .send_raw(
                Method::POST,
                "/v1/downloads",
                Bytes::from(serde_json::to_vec(&payload).expect("json")),
                &[("content-type", "application/json")],
                true,
            )
            .await
            .expect("bad val");
        assert_eq!(status, StatusCode::BAD_REQUEST, "must reject {bad_val:?}");
    }

    // > 32 headers.
    let mut too_many = serde_json::Map::new();
    for i in 0..33 {
        too_many.insert(format!("X-H{i}"), serde_json::Value::String("v".to_owned()));
    }
    let (status_many, _) = client
        .send_raw(
            Method::POST,
            "/v1/downloads",
            Bytes::from(
                serde_json::to_vec(&serde_json::json!({
                    "url": "https://cdn.example.com/file.bin",
                    "headers": too_many
                }))
                .expect("json"),
            ),
            &[("content-type", "application/json")],
            true,
        )
        .await
        .expect("many headers");
    assert_eq!(status_many, StatusCode::BAD_REQUEST);

    // > 16 KiB aggregate bytes.
    let (status_big, _) = client
        .send_raw(
            Method::POST,
            "/v1/downloads",
            Bytes::from(
                serde_json::to_vec(&serde_json::json!({
                    "url": "https://cdn.example.com/file.bin",
                    "headers": { "X-Big": "a".repeat(16 * 1024) }
                }))
                .expect("json"),
            ),
            &[("content-type", "application/json")],
            true,
        )
        .await
        .expect("big headers");
    assert_eq!(status_big, StatusCode::BAD_REQUEST);

    // Case-insensitive duplicate headers rejected (`400 Bad Request`).
    let (status_dup, _) = client
        .send_raw(
            Method::POST,
            "/v1/downloads",
            Bytes::from(
                serde_json::to_vec(&serde_json::json!({
                    "url": "https://cdn.example.com/file.bin",
                    "headers": { "Cookie": "a=1", "cookie": "b=2" }
                }))
                .expect("json"),
            ),
            &[("content-type", "application/json")],
            true,
        )
        .await
        .expect("dup headers");
    assert_eq!(status_dup, StatusCode::BAD_REQUEST);

    // Positive regression: CLI / Desktop normal headers still accepted (`201 Created`).
    let (status_ok, _) = client
        .send_raw(
            Method::POST,
            "/v1/downloads",
            Bytes::from(
                serde_json::to_vec(&serde_json::json!({
                    "url": "https://cdn.example.com/file.bin",
                    "headers": {
                        "Cookie": "sid=abc",
                        "Authorization": "Bearer tok",
                        "Referer": "https://example.com/page",
                        "User-Agent": "downdeck/0.1",
                        "Accept": "*/*",
                        "X-Custom": "ok"
                    }
                }))
                .expect("json"),
            ),
            &[("content-type", "application/json")],
            true,
        )
        .await
        .expect("normal headers");
    assert_eq!(status_ok, StatusCode::CREATED);

    // Refresh with normal headers passes validation (reaches mock -> 404 Not Found).
    let (ref_ok, _) = client
        .send_raw(
            Method::POST,
            "/v1/downloads/dl-1/refresh",
            Bytes::from(
                serde_json::to_vec(&serde_json::json!({
                    "new_url": "https://cdn.example.com/file.bin",
                    "headers": { "Cookie": "sid=new" }
                }))
                .expect("json"),
            ),
            &[("content-type", "application/json")],
            true,
        )
        .await
        .expect("normal refresh");
    assert_eq!(ref_ok, StatusCode::NOT_FOUND);

    shutdown.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(2), srv_handle).await;
}
