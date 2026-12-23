use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_db::NewDownloadRecord;
use dm_ipc::{IpcClient, IpcError};
use dm_platform::resolve_app_dirs;
use dm_postproc::checksum::fetch_sibling_checksum;
use dm_postproc::vault::{SecretKind, VaultError};
use dm_postproc::virustotal::{VtLookupResult, VtRateLimiter, lookup_sha256};
use dm_postproc::webhooks::{
    WebhookConfig, WebhookEventPayload, WebhookResult, WebhookTemplate, send_webhook,
};
use dm_protocol::Redacted;
use dm_protocol::v1::{
    ChecksumAlgo, DownloadState, MediaInspectRequest, PriorityMode, VaultWriteRequest,
};
use http::{Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

async fn spawn_mock_server<F, Fut>(handler: F) -> (SocketAddr, CancellationToken)
where
    F: Fn(Request<Incoming>) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Response<Full<Bytes>>> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = CancellationToken::new();
    let stop_c = stop.clone();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = stop_c.cancelled() => break,
                res = listener.accept() => {
                    let Ok((stream, _)) = res else { break; };
                    let h = Arc::clone(&handler);
                    tokio::spawn(async move {
                        let svc = service_fn(move |req| {
                            let h = Arc::clone(&h);
                            async move { Ok::<_, Infallible>(h(req).await) }
                        });
                        let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), svc).await;
                    });
                }
            }
        }
    });
    (addr, stop)
}

#[tokio::test]
async fn m43_daemon_flows_vault_preview_media_checksum_vt_webhook() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dirs = resolve_app_dirs(Some(tmp.path()), None).expect("dirs");
    let runtime = DaemonRuntime::start(DaemonConfig::from_app_dirs(dirs.clone()))
        .await
        .expect("start daemon");
    let client = IpcClient::new(runtime.endpoint.clone(), runtime.token.expose_secret());
    for attempt in 0..50 {
        if client.health().await.is_ok() {
            break;
        }
        assert!(attempt < 49, "daemon IPC endpoint did not become ready");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // 1. Write-only vault: GET MUST return 405 Method Not Allowed (or 404).
    let vt_secret = "SUPER_SECRET_VT_KEY_DO_NOT_LEAK_9988";
    client
        .vault_set(
            "virustotal_api_key",
            &VaultWriteRequest {
                secret: Redacted::new(vt_secret.to_owned()),
                label: None,
            },
        )
        .await
        .expect("vault set");
    let (get_status, _body) = client
        .raw_request(Method::GET, "/v1/vault/virustotal_api_key", Bytes::new())
        .await
        .expect("raw GET vault");
    assert!(
        matches!(
            get_status,
            StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_FOUND
        ),
        "expected 405/404 on GET /v1/vault/*, got {get_status}"
    );
    let pp_view = client.get_postproc_settings().await.expect("get postproc");
    assert!(pp_view.vault_configured.virustotal_api_key);
    assert!(
        pp_view.vault_configured.memory_only,
        "portable mode MUST use MemoryVault"
    );

    // 2. Preview security gate: refuse .exe with 400, accept .mp4.
    let exe_id = runtime
        .manager
        .store()
        .insert_download(NewDownloadRecord {
            id: None,
            state: DownloadState::Completed,
            scheme: "https".to_owned(),
            original_url: "https://example.com/setup.exe".to_owned(),
            referrer_url: None,
            source_title: None,
            filename: "setup.exe".to_owned(),
            dest_dir: tmp.path().to_string_lossy().into_owned(),
            final_path: Some(tmp.path().join("setup.exe").to_string_lossy().into_owned()),
            temp_path: None,
            total_bytes: Some(10),
            priority_mode: PriorityMode::NormalSegmented,
            expected_checksum: None,
            category: "Programs".to_owned(),
            tags: Vec::new(),
            notes: String::new(),
        })
        .await
        .expect("insert exe");
    let exe_err = client
        .preview_download(&exe_id)
        .await
        .expect_err("preview .exe must fail");
    assert!(matches!(exe_err, IpcError::Api { status: 400, .. }));

    let mp4_id = runtime
        .manager
        .store()
        .insert_download(NewDownloadRecord {
            id: None,
            state: DownloadState::Completed,
            scheme: "https".to_owned(),
            original_url: "https://example.com/clip.mp4".to_owned(),
            referrer_url: None,
            source_title: None,
            filename: "clip.mp4".to_owned(),
            dest_dir: tmp.path().to_string_lossy().into_owned(),
            final_path: Some(tmp.path().join("clip.mp4").to_string_lossy().into_owned()),
            temp_path: None,
            total_bytes: Some(10),
            priority_mode: PriorityMode::NormalSegmented,
            expected_checksum: None,
            category: "Video".to_owned(),
            tags: Vec::new(),
            notes: String::new(),
        })
        .await
        .expect("insert mp4");
    let prev = client.preview_download(&mp4_id).await.expect("preview mp4");
    assert!(!prev.is_partial);

    // 3. Mock HTTP server covering media inspect, sibling checksum, VT hash-only, & webhook.
    let valid_sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let vt_calls = Arc::new(AtomicUsize::new(0));
    let vt_calls_srv = Arc::clone(&vt_calls);
    let hook_hits = Arc::new(AtomicUsize::new(0));
    let hook_hits_srv = Arc::clone(&hook_hits);
    let (addr, stop) = spawn_mock_server(move |req| {
        let path = req.uri().path().to_owned();
        let method = req.method().clone();
        let auth = req
            .headers()
            .get("authorization")
            .or_else(|| req.headers().get("cookie"))
            .is_some();
        let x_apikey = req
            .headers()
            .get("x-apikey")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let vt_calls_srv = Arc::clone(&vt_calls_srv);
        let hook_hits_srv = Arc::clone(&hook_hits_srv);
        async move {
            match (method, path.as_str()) {
                (Method::GET, "/fairplay.m3u8") => Response::new(Full::new(Bytes::from(
                    "#EXTM3U\n#EXT-X-SESSION-KEY:METHOD=SAMPLE-AES,KEYFORMAT=\"com.apple.streamingkeydelivery\",URI=\"skd://x\"\n",
                ))),
                (Method::GET, "/widevine.mpd") => Response::new(Full::new(Bytes::from(
                    "<MPD><ContentProtection schemeIdUri=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\"/></MPD>",
                ))),
                (Method::GET, "/clear.m3u8") => Response::new(Full::new(Bytes::from(
                    "#EXTM3U\n#EXT-X-ENDLIST\nseg0.ts\n",
                ))),
                (Method::GET, "/file.iso.sha256") => {
                    assert!(!auth, "sibling checksum probe MUST send zero auth/cookies!");
                    Response::new(Full::new(Bytes::from(format!("{valid_sha256}  file.iso\n"))))
                }
                (Method::GET, "/redirect.iso.sha256") => Response::builder()
                    .status(StatusCode::FOUND)
                    .header("location", "https://evil.example/evil.sha256")
                    .body(Full::new(Bytes::new()))
                    .expect("redirect response"),
                (Method::GET, "/huge.iso.sha256") => Response::new(Full::new(Bytes::from(
                    vec![b'a'; 70 * 1024],
                ))),
                (Method::GET, p) if p.starts_with("/api/v3/files/") => {
                    vt_calls_srv.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(x_apikey.as_deref(), Some(vt_secret));
                    Response::new(Full::new(Bytes::from(
                        r#"{"data":{"attributes":{"last_analysis_stats":{"malicious":0,"suspicious":0,"undetected":60,"harmless":10}}}}"#,
                    )))
                }
                (Method::POST, "/webhook") => {
                    hook_hits_srv.fetch_add(1, Ordering::SeqCst);
                    Response::builder()
                        .status(StatusCode::NO_CONTENT)
                        .body(Full::new(Bytes::new()))
                        .expect("webhook response")
                }
                _ => Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Full::new(Bytes::new()))
                    .expect("404 response"),
            }
        }
    })
    .await;

    // Media inspect (FairPlay HLS, Widevine DASH, Clear HLS).
    let fp = client
        .inspect_media(&MediaInspectRequest {
            url: format!("http://{addr}/fairplay.m3u8"),
            referrer_url: None,
            headers: BTreeMap::default(),
            allow_private_network: true,
        })
        .await
        .expect("inspect fairplay");
    assert_eq!(fp.drm_status, "drm_unsupported");
    assert!(fp.drm_systems.contains(&"FairPlay".to_owned()));

    let wv = client
        .inspect_media(&MediaInspectRequest {
            url: format!("http://{addr}/widevine.mpd"),
            referrer_url: None,
            headers: BTreeMap::default(),
            allow_private_network: true,
        })
        .await
        .expect("inspect widevine");
    assert_eq!(wv.drm_status, "drm_unsupported");
    assert!(wv.drm_systems.contains(&"Widevine".to_owned()));

    let clear = client
        .inspect_media(&MediaInspectRequest {
            url: format!("http://{addr}/clear.m3u8"),
            referrer_url: None,
            headers: BTreeMap::default(),
            allow_private_network: true,
        })
        .await
        .expect("inspect clear");
    assert_eq!(clear.drm_status, "clear");

    // Loopback SSRF blocked fail-closed when allow_private_network = false (native-host path).
    let ssrf_err = client
        .inspect_media(&MediaInspectRequest {
            url: format!("http://{addr}/clear.m3u8"),
            referrer_url: None,
            headers: BTreeMap::default(),
            allow_private_network: false,
        })
        .await
        .expect_err("loopback media inspect must be SSRF-blocked");
    assert!(
        ssrf_err.to_string().to_ascii_lowercase().contains("ssrf"),
        "expected SSRF error, got: {ssrf_err}"
    );

    // Sibling checksum auto-fetch: match, cross-origin redirect refused, >64 KiB refused.
    let pp = &runtime.manager.postproc.processor;
    let sibling = dm_postproc::checksum::SiblingAccess {
        transport: pp.transport.clone(),
        proxy: None,
        allow_private_network: true,
    };
    let found = fetch_sibling_checksum(
        &sibling,
        &format!("http://{addr}/file.iso"),
        "file.iso",
        CancellationToken::new(),
    )
    .await
    .expect("sibling checksum match");
    assert_eq!(found.algo, ChecksumAlgo::Sha256);
    assert_eq!(found.expected_hex, valid_sha256);

    assert!(
        fetch_sibling_checksum(
            &sibling,
            &format!("http://{addr}/redirect.iso"),
            "redirect.iso",
            CancellationToken::new(),
        )
        .await
        .is_none(),
        "cross-origin redirect must be rejected"
    );
    assert!(
        fetch_sibling_checksum(
            &sibling,
            &format!("http://{addr}/huge.iso"),
            "huge.iso",
            CancellationToken::new(),
        )
        .await
        .is_none(),
        "> 64 KiB checksum file must be rejected"
    );

    // Hash-only VT v3: GET only, 4 req/min rate limit enforced on 5th call.
    let limiter = VtRateLimiter::new();
    let vt_base = format!("http://{addr}/api/v3");
    for _ in 0..4 {
        let res = lookup_sha256(
            &pp.transport,
            pp.vault.as_ref(),
            &limiter,
            valid_sha256,
            Some(&vt_base),
            CancellationToken::new(),
        )
        .await;
        assert!(matches!(res, VtLookupResult::Found { summary, .. } if summary.malicious == 0));
    }
    let fifth = lookup_sha256(
        &pp.transport,
        pp.vault.as_ref(),
        &limiter,
        valid_sha256,
        Some(&vt_base),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(fifth, VtLookupResult::RateLimited { .. }));
    assert_eq!(vt_calls.load(Ordering::SeqCst), 4);

    // Webhook: SSRF blocks loopback by default, succeeds when allowed in test mock.
    let hook_secret_url = format!("http://{addr}/webhook");
    pp.vault
        .set(
            &SecretKind::WebhookSecret("test".to_owned()),
            &Redacted::new(hook_secret_url.clone()),
        )
        .expect("set webhook secret");
    let wh_cfg = WebhookConfig {
        name: "test".to_owned(),
        enabled: true,
        template: WebhookTemplate::GenericJson,
        bearer_secret_label: None,
        telegram_chat_id: None,
    };
    let wh_evt = WebhookEventPayload {
        download_id: mp4_id,
        filename: "clip.mp4".to_owned(),
        total_bytes: Some(10),
        sha256: Some(valid_sha256.to_owned()),
        blake3: None,
        postproc_status: "ok".to_owned(),
    };
    let blocked = send_webhook(
        &pp.transport,
        pp.vault.as_ref(),
        &wh_cfg,
        &wh_evt,
        false,
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(blocked, WebhookResult::Failed { .. }));
    assert_eq!(hook_hits.load(Ordering::SeqCst), 0);

    let delivered = send_webhook(
        &pp.transport,
        pp.vault.as_ref(),
        &wh_cfg,
        &wh_evt,
        true,
        CancellationToken::new(),
    )
    .await;
    assert_eq!(delivered, WebhookResult::Delivered { http_status: 204 });
    assert_eq!(hook_hits.load(Ordering::SeqCst), 1);

    // Secret-leak proof: neither VT API key nor webhook URL exists in SQLite database bytes!
    stop.cancel();
    runtime.shutdown.cancel();
    runtime.wait_and_shutdown().await.expect("shutdown");
    let db_bytes = std::fs::read(dirs.db_path()).expect("read sqlite db");
    let db_text = String::from_utf8_lossy(&db_bytes);
    assert!(
        !db_text.contains(vt_secret),
        "VT API key leaked into SQLite!"
    );
    assert!(
        !db_text.contains(&hook_secret_url),
        "webhook URL leaked into SQLite!"
    );
    let _ = VaultError::NotFound;
}
