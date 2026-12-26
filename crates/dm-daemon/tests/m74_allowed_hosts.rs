//! Phase 7 M7.4, task 4.5: a download with `allowed_hosts` against a running daemon.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::{IpcClient, IpcError};
use dm_platform::resolve_app_dirs;
use dm_protocol::ErrorCode;
use dm_protocol::v1::{DownloadState, EnqueueRequest, ListFilter, RefreshRequest, ResumeRequest};
use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

/// Counts connections. `/file` is a small file; anything else redirects to `elsewhere`.
async fn serve(elsewhere: Option<String>) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&connections);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            let mut request = vec![0u8; 4096];
            let n = socket.read(&mut request).await.unwrap_or(0);
            let text = String::from_utf8_lossy(&request[..n]).into_owned();
            let body = if text.starts_with("GET ") { "data" } else { "" };
            let answer = match &elsewhere {
                Some(url) if text.split(' ').nth(1) != Some("/file") => {
                    format!("302 Found\r\nLocation: {url}\r\nContent-Length: 0\r\n\r\n")
                }
                _ => format!("200 OK\r\nContent-Length: 4\r\n\r\n{body}"),
            };
            let answer = format!(
                "HTTP/1.1 {}",
                answer.replacen("\r\n", "\r\nConnection: close\r\n", 1)
            );
            let _ = socket.write_all(answer.as_bytes()).await;
        }
    });
    (address, connections)
}

async fn boot(root: &TempDir) -> (DaemonRuntime, IpcClient) {
    let dirs = resolve_app_dirs(Some(&root.path().join("portable")), None).unwrap();
    let mut config = DaemonConfig::from_app_dirs(dirs.clone());
    config.default_dest_dir = root.path().join("files");
    let runtime = DaemonRuntime::start(config).await.expect("daemon");
    let client = IpcClient::from_app_dirs(&dirs).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while client.health().await.is_err() {
        assert!(Instant::now() < deadline, "the daemon never answered");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (runtime, client)
}

fn request(url: &str, hosts: &[&str], paused: bool) -> EnqueueRequest {
    serde_json::from_value(json!({
        "url": url,
        "allow_private_network": true,
        "start_paused": paused,
        "allowed_hosts": hosts,
    }))
    .unwrap()
}

async fn finished(client: &IpcClient, id: &str) -> (DownloadState, Option<ErrorCode>, String) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let detail = client.get_download(id).await.expect("get");
        let summary = detail.summary;
        if matches!(
            summary.state,
            DownloadState::Completed | DownloadState::Failed
        ) {
            let message = detail.error_message.unwrap_or_default();
            return (summary.state, summary.error_code, message);
        }
        assert!(Instant::now() < deadline, "still {:?}", summary.state);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Settings rows that belong to single downloads.
fn stored_job_settings(root: &TempDir) -> Vec<String> {
    let dirs = resolve_app_dirs(Some(&root.path().join("portable")), None).unwrap();
    let db = rusqlite::Connection::open(dirs.db_path()).unwrap();
    let mut query = db
        .prepare("SELECT key FROM settings WHERE key LIKE 'dl\\_%' ESCAPE '\\' ORDER BY key")
        .unwrap();
    let keys = query.query_map([], |row| row.get(0)).unwrap();
    keys.map(Result::unwrap).collect()
}

fn refusal(result: Result<impl std::fmt::Debug, IpcError>) -> (u16, ErrorCode) {
    match result.expect_err("must be refused") {
        IpcError::Api { status, code, .. } => (status, code),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_download_never_leaves_its_allowed_hosts() {
    let root = TempDir::new().unwrap();
    let (other, contacts) = serve(None).await;
    // `127.0.0.1` and `localhost` are the same machine, but not the same host.
    let outside = format!("http://localhost:{}/file", other.port());
    let (listed, _) = serve(Some(outside.clone())).await;
    let (runtime, client) = boot(&root).await;
    let direct = format!("http://{listed}/file");
    let leaves = format!("http://{listed}/leaves");

    // The first URL is checked before the job exists.
    let refused = client
        .enqueue(&request(&outside, &["127.0.0.1"], false))
        .await;
    assert_eq!(refusal(refused), (400, ErrorCode::SsrfBlocked));
    // A list that cannot be honoured is refused, not ignored.
    for (url, hosts) in [
        (direct.as_str(), &[] as &[&str]),
        (&direct, &["*.example.com"]),
        (&direct, &["127.0.0.1:80"]),
        (&direct, &["127.0.0.1"; 17]),
        ("sftp://127.0.0.1/file", &["127.0.0.1"]),
        ("gh://owner/repo", &["github.com"]),
    ] {
        let refused = client.enqueue(&request(url, hosts, false)).await;
        assert_eq!(
            refusal(refused),
            (400, ErrorCode::InvalidUrl),
            "{url} {hosts:?}"
        );
    }
    let known = client
        .list_downloads(&ListFilter::default(), None, None)
        .await
        .unwrap();
    assert!(known.items.is_empty(), "a refused request left a job");

    let allowed = client
        .enqueue(&request(&direct, &["127.0.0.1"], false))
        .await;
    let (state, _, message) = finished(&client, &allowed.unwrap().id).await;
    assert_eq!(state, DownloadState::Completed, "{message}");

    let redirected = client
        .enqueue(&request(&leaves, &["127.0.0.1"], false))
        .await;
    let (state, code, message) = finished(&client, &redirected.unwrap().id).await;
    assert_eq!(state, DownloadState::Failed);
    assert_eq!(code, Some(ErrorCode::SsrfBlocked));
    assert!(message.contains("allowed hosts"), "{message}");

    // The list survives a restart and a new URL.
    let paused = client
        .enqueue(&request(&leaves, &["127.0.0.1"], true))
        .await;
    let id = paused.unwrap().id;
    runtime.shutdown.cancel();
    runtime.wait_and_shutdown().await.expect("shutdown");
    let (runtime, client) = boot(&root).await;
    let refresh = RefreshRequest {
        new_url: outside.clone(),
        referrer_url: None,
        headers: std::collections::BTreeMap::new(),
    };
    let refused = client.refresh(&id, &refresh).await;
    assert_eq!(refusal(refused), (400, ErrorCode::SsrfBlocked));
    // An allowed new URL that redirects to the other host is refused as well.
    let refresh = RefreshRequest {
        new_url: format!("http://{listed}/moved"),
        ..refresh
    };
    let refused = client.refresh(&id, &refresh).await;
    assert_eq!(refusal(refused), (400, ErrorCode::SsrfBlocked));
    let detail = client.get_download(&id).await.unwrap();
    assert_eq!(
        detail.summary.original_url, leaves,
        "the refused URL was kept"
    );
    let resume = ResumeRequest {
        restart_from_zero: false,
        queue: None,
        place: None,
        max_bps: None,
    };
    client.resume(&id, resume).await.expect("resume");
    let (state, code, _) = finished(&client, &id).await;
    assert_eq!(
        (state, code),
        (DownloadState::Failed, Some(ErrorCode::SsrfBlocked))
    );
    assert_eq!(
        contacts.load(Ordering::SeqCst),
        0,
        "the other host was contacted"
    );

    // Without a list the same redirect is followed.
    let mut free = request(&leaves, &[], false);
    free.allowed_hosts = None;
    let id = client.enqueue(&free).await.unwrap().id;
    assert_eq!(finished(&client, &id).await.0, DownloadState::Completed);
    assert!(contacts.load(Ordering::SeqCst) > 0);
    runtime.shutdown.cancel();
    runtime.wait_and_shutdown().await.expect("shutdown");
}

/// The stored list goes with the job, and a job that could not be stored leaves none.
#[tokio::test]
async fn the_stored_host_list_goes_with_its_download() {
    let root = TempDir::new().unwrap();
    let (runtime, client) = boot(&root).await;
    let mut wanted = request("http://127.0.0.1:9/file", &["127.0.0.1"], true);
    wanted.dest_dir = Some(root.path().join("files").to_string_lossy().into_owned());

    let id = client.enqueue(&wanted).await.unwrap().id;
    let rows = ["dl_dest", "dl_hosts", "dl_private"].map(|key| format!("{key}:{id}"));
    assert_eq!(stored_job_settings(&root), rows);
    client.delete_download(&id, false).await.expect("delete");
    assert_eq!(stored_job_settings(&root), [""; 0]);

    let dirs = resolve_app_dirs(Some(&root.path().join("portable")), None).unwrap();
    rusqlite::Connection::open(dirs.db_path())
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON downloads BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
    client.enqueue(&wanted).await.expect_err("cannot be stored");
    assert_eq!(stored_job_settings(&root), [""; 0]);
    runtime.shutdown.cancel();
    runtime.wait_and_shutdown().await.expect("shutdown");
}
