//! Phase 7 M7.4, task 4.4 (`RF-3`, `T50`): saved remotes and hand-off between two daemons.
//!
//! The receiving daemon is a real one. A small TLS front records every request before it passes it
//! on, and can lose an answer, redirect, or act like an older release.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::{IpcClient, IpcError, LeafPin};
use dm_platform::resolve_app_dirs;
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    CancelRequest, DownloadState, EnqueueRequest, HandoffRequest, ListFilter, ResumeRequest,
    SavedRemoteCreateRequest, SavedRemoteView,
};
use http::Method;
use rustls_pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const KEY: &str = "ddk_SENTINEL_c2VudGluZWwta2V5LW5ldmVyLW9uLWRpc2s";
const COOKIE: &str = "session=SENTINEL-COOKIE";
/// Never resolves, so the receiving daemon contacts nobody.
const URL: &str = "https://files.example.invalid/report.pdf?sig=abc";

struct Daemon {
    root: TempDir,
    runtime: Option<DaemonRuntime>,
    client: IpcClient,
}

impl Daemon {
    async fn start() -> Self {
        Self::start_in(TempDir::new().unwrap()).await
    }

    async fn start_in(root: TempDir) -> Self {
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
        Self {
            root,
            runtime: Some(runtime),
            client,
        }
    }

    async fn stop(&mut self) {
        let runtime = self.runtime.take().unwrap();
        runtime.shutdown.cancel();
        runtime.wait_and_shutdown().await.expect("shutdown");
    }

    async fn add(&self, request: Value) -> String {
        let request: EnqueueRequest = serde_json::from_value(request).unwrap();
        self.client.enqueue(&request).await.expect("enqueue").id
    }

    async fn jobs(&self) -> usize {
        let list = self
            .client
            .list_downloads(&ListFilter::default(), None, None)
            .await;
        list.unwrap().items.len()
    }

    async fn save(&self, front: &Front) -> SavedRemoteView {
        let request = remote_request("nas", &front.url(), Some(&front.pin.to_hex()));
        self.client.add_remote(&request).await.expect("add remote")
    }

    async fn handoff(
        &self,
        id: &str,
        remote: &SavedRemoteView,
        send_headers: bool,
    ) -> Result<dm_protocol::v1::HandoffResponse, IpcError> {
        let request = HandoffRequest {
            remote_id: remote.id.clone(),
            send_headers,
        };
        self.client.handoff(id, &request).await
    }
}

fn remote_request(label: &str, url: &str, pin: Option<&str>) -> SavedRemoteCreateRequest {
    SavedRemoteCreateRequest {
        label: label.to_owned(),
        url: url.to_owned(),
        pin_sha256: pin.map(str::to_owned),
        api_key: KEY.to_owned().into(),
    }
}

/// The TLS side of the remote machine.
struct Front {
    address: SocketAddr,
    pin: LeafPin,
    /// Head and body of every request that arrived.
    requests: Arc<Mutex<Vec<(String, String)>>>,
    connections: Arc<AtomicUsize>,
    /// Closes the connection instead of answering the next `POST`, after passing it on.
    lose_answer: Arc<AtomicBool>,
    redirect: Arc<AtomicBool>,
    /// Hides `supports_allowed_hosts`, as a release before it does.
    old: Arc<AtomicBool>,
}

impl Front {
    async fn start(target: IpcClient) -> Self {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(tls));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let front = Self {
            address: listener.local_addr().unwrap(),
            pin: LeafPin::of_certificate_der(cert.der()),
            requests: Arc::default(),
            connections: Arc::default(),
            lose_answer: Arc::default(),
            redirect: Arc::default(),
            old: Arc::default(),
        };
        let (requests, connections) = (front.requests.clone(), front.connections.clone());
        let (lose, redirect, old) = (
            front.lose_answer.clone(),
            front.redirect.clone(),
            front.old.clone(),
        );
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                connections.fetch_add(1, Ordering::SeqCst);
                let Ok(mut stream) = acceptor.accept(socket).await else {
                    continue;
                };
                let Some((head, body)) = read_request(&mut stream).await else {
                    continue;
                };
                requests.lock().unwrap().push((head.clone(), body.clone()));
                let mut line = head.split(' ');
                let method: Method = line.next().unwrap().parse().unwrap();
                let path = line.next().unwrap().to_owned();
                if redirect.load(Ordering::SeqCst) {
                    let answer = "HTTP/1.1 307 Temporary Redirect\r\nLocation: /elsewhere\r\n\
                                  Content-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(answer.as_bytes()).await;
                    let _ = stream.shutdown().await;
                    continue;
                }
                let is_post = method == Method::POST;
                // Paused on arrival: the address does not exist, and a job that failed already
                // would make the results depend on timing.
                let body = body.replace("\"start_paused\":false", "\"start_paused\":true");
                let (status, answer) = target
                    .send_raw(method, &path, body.into(), &[], true)
                    .await
                    .unwrap();
                if is_post && lose.swap(false, Ordering::SeqCst) {
                    continue;
                }
                let mut answer = String::from_utf8(answer.to_vec()).unwrap();
                if old.load(Ordering::SeqCst) {
                    answer = answer.replace(",\"supports_allowed_hosts\":true", "");
                }
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = stream.write_all(answer.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        front
    }

    fn url(&self) -> String {
        format!("https://{}", self.address)
    }

    /// Bodies of the `POST` requests so far.
    fn posts(&self) -> Vec<Value> {
        let requests = self.requests.lock().unwrap();
        let posts = requests.iter().filter(|(head, _)| head.starts_with("POST"));
        posts
            .map(|(_, body)| serde_json::from_str(body).unwrap())
            .collect()
    }
}

async fn read_request(
    stream: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Option<(String, String)> {
    let mut data = Vec::new();
    loop {
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.ok().filter(|n| *n > 0)?;
        data.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&data).into_owned();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let length = head
            .to_ascii_lowercase()
            .lines()
            .find_map(|l| l.strip_prefix("content-length: ").map(str::to_owned))
            .map_or(0, |n| n.parse::<usize>().unwrap());
        if body.len() >= length {
            return Some((head.to_owned(), body.to_owned()));
        }
    }
}

fn refusal(result: Result<impl std::fmt::Debug, IpcError>) -> (u16, ErrorCode, String) {
    match result.expect_err("must be refused") {
        IpcError::Api {
            status,
            code,
            message,
            ..
        } => (status, code, message),
        other => panic!("{other:?}"),
    }
}

/// Every file below `dir` whose bytes hold `needle`.
fn files_with(dir: &Path, needle: &str, found: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_with(&path, needle, found);
        } else if std::fs::read(&path)
            .is_ok_and(|data| data.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            found.push(path.display().to_string());
        }
    }
}

#[tokio::test]
async fn a_saved_remote_needs_https_and_its_key_is_never_stored_or_shown() {
    let mut local = Daemon::start().await;
    for url in [
        "http://nas.example:8443",
        "http://192.168.1.10:8443",
        "http://127.0.0.1:8443",
        "HTTP://10.0.0.1",
        "ftp://nas.example",
        "https://user:pw@nas.example",
        "https://nas.example/?a=1",
        "https://nas.example/a/../b",
        "nas.example",
    ] {
        let request = remote_request("nas", url, None);
        let (status, code, message) = refusal(local.client.add_remote(&request).await);
        assert_eq!((status, code), (400, ErrorCode::InvalidUrl), "{url}");
        assert!(!message.contains(KEY), "{message}");
    }
    let https = "https://192.168.1.10:8443/downdeck/";
    let short_pin = remote_request("nas", https, Some("abcd"));
    assert_eq!(refusal(local.client.add_remote(&short_pin).await).0, 400);
    for label in ["", " ", "a\nb", "a\u{202e}b", &"x".repeat(65)] {
        let request = remote_request(label, https, None);
        let refused = local.client.add_remote(&request).await;
        assert_eq!(refusal(refused).0, 400, "{label:?}");
    }
    // Neither an option to skip verification nor a quoted body exists.
    for body in [
        json!({ "label": "n", "url": https, "api_key": KEY, "insecure": true }),
        json!({ "label": "n", "url": https, "api_key": [KEY] }),
    ] {
        let body = body.to_string();
        let sent = local.client.send_raw(
            Method::POST,
            "/v1/remotes",
            body.into(),
            &[("content-type", "application/json")],
            true,
        );
        let (status, answer) = sent.await.unwrap();
        assert_eq!(status, 400);
        assert!(!String::from_utf8_lossy(&answer).contains("SENTINEL"));
    }
    assert_eq!(local.client.list_remotes().await.unwrap().items, []);

    let mut request = remote_request("nas", https, None);
    let saved = local.client.add_remote(&request).await.unwrap();
    assert_eq!(saved.url, "https://192.168.1.10:8443/downdeck");
    request.label = "NAS".to_owned();
    assert_eq!(refusal(local.client.add_remote(&request).await).0, 409);

    let (_, listed) = local
        .client
        .send_raw(Method::GET, "/v1/remotes", "".into(), &[], true)
        .await
        .unwrap();
    let listed: Value = serde_json::from_slice(&listed).unwrap();
    assert_eq!(
        listed,
        json!({ "items": [{
            "id": saved.id,
            "label": "nas",
            "url": "https://192.168.1.10:8443/downdeck",
            "created_at": saved.created_at,
        }] })
    );
    // A second read of every file, database, WAL and log included, after the shutdown.
    let mut found = Vec::new();
    files_with(local.root.path(), "SENTINEL", &mut found);
    local.stop().await;
    files_with(local.root.path(), "SENTINEL", &mut found);
    assert_eq!(found, [""; 0]);

    // Portable mode kept the key in memory only: the remote is still known, and unusable.
    let root = std::mem::replace(&mut local.root, TempDir::new().unwrap());
    let mut local = Daemon::start_in(root).await;
    let id = local.add(json!({ "url": URL, "start_paused": true })).await;
    let (status, _, message) = refusal(local.handoff(&id, &saved, false).await);
    assert_eq!(status, 409);
    assert!(message.contains("API key"), "{message}");
    local.client.delete_remote(&saved.id).await.unwrap();
    assert_eq!(refusal(local.client.delete_remote(&saved.id).await).0, 404);
    assert_eq!(local.client.list_remotes().await.unwrap().items, []);
    local.stop().await;
}

#[tokio::test]
async fn a_wrong_pin_ends_the_connection_before_anything_is_sent() {
    let (mut local, mut remote) = tokio::join!(Daemon::start(), Daemon::start());
    let front = Front::start(remote.client.clone()).await;
    let id = local.add(json!({ "url": URL, "start_paused": true })).await;
    let wrong = "ab".repeat(32);
    // The right certificate is not trusted by the system either.
    for (label, pin) in [("pinned", Some(wrong.as_str())), ("system", None)] {
        let saved = local
            .client
            .add_remote(&remote_request(label, &front.url(), pin))
            .await
            .unwrap();
        let (status, _, message) = refusal(local.handoff(&id, &saved, true).await);
        assert_eq!(status, 502, "{message}");
        assert!(!message.contains(KEY), "{message}");
    }
    assert_eq!(front.connections.load(Ordering::SeqCst), 2);
    assert_eq!(front.requests.lock().unwrap().len(), 0);
    let detail = local.client.get_download(&id).await.unwrap();
    assert_eq!(detail.summary.state, DownloadState::Paused);
    assert_eq!(detail.handoff, None);
    tokio::join!(local.stop(), remote.stop());
}

#[tokio::test]
async fn headers_are_sent_only_when_this_handoff_says_so() {
    let (mut local, mut remote) = tokio::join!(Daemon::start(), Daemon::start());
    let front = Front::start(remote.client.clone()).await;
    let saved = local.save(&front).await;
    let sha256 = "0a".repeat(32);
    let private = json!({
        "url": URL,
        "start_paused": true,
        "headers": { "Cookie": COOKIE, "User-Agent": "UA" },
        "referrer_url": "https://private.example.invalid/page",
        "notes": "private note",
        "tags": ["private"],
        "dest_dir": local.root.path().join("elsewhere"),
        "proxy": { "scheme": "http", "host": "10.0.0.9", "port": 1, "password": "SENTINEL-PROXY" },
        "allow_private_network": true,
        "expected_checksum": { "algo": "sha256", "hex": sha256 },
    });
    let id = local.add(private).await;
    let detail = local.client.get_download(&id).await.unwrap();
    assert_eq!(detail.request_header_names, ["Cookie", "User-Agent"]);

    let done = local.handoff(&id, &saved, false).await.expect("hand-off");
    assert_eq!(done.withheld_headers, ["Cookie", "User-Agent"]);
    let posts = front.posts();
    let mut sent = posts[0].clone();
    let key = sent["idempotency_key"].take();
    assert!(key.as_str().unwrap().starts_with(&format!("handoff-{id}-")));
    assert_eq!(
        sent,
        json!({
            "url": URL,
            "filename": "report.pdf",
            "expected_checksum": { "algo": "sha256", "hex": sha256 },
            "priority_mode": "NormalSegmented",
            "allow_private_network": false,
            "start_paused": false,
            "idempotency_key": null,
        }),
        "only the address, the name and the checksum may say anything about the download"
    );

    // Consent holds for one request: the next one, for another download, sends nothing again.
    let with_cookie = json!({
        "url": "https://files.example.invalid/2",
        "start_paused": true,
        "headers": { "Cookie": COOKIE },
    });
    let second = local.add(with_cookie.clone()).await;
    let done = local.handoff(&second, &saved, true).await.unwrap();
    assert_eq!(done.withheld_headers, [""; 0]);
    let mut with_cookie = with_cookie;
    with_cookie["url"] = json!("https://files.example.invalid/3");
    let third = local.add(with_cookie).await;
    local.handoff(&third, &saved, false).await.unwrap();
    let posts = front.posts();
    assert_eq!(posts[1]["headers"], json!({ "Cookie": COOKIE }));
    assert_eq!(posts[2].get("headers"), None);
    tokio::join!(local.stop(), remote.stop());
}

#[tokio::test]
async fn a_lost_answer_and_a_retry_make_one_remote_download() {
    let (mut local, mut remote) = tokio::join!(Daemon::start(), Daemon::start());
    let front = Front::start(remote.client.clone()).await;
    let saved = local.save(&front).await;
    let id = local.add(json!({ "url": URL, "start_paused": true })).await;

    front.lose_answer.store(true, Ordering::SeqCst);
    let (status, _, _) = refusal(local.handoff(&id, &saved, false).await);
    assert_eq!(status, 502);
    assert_eq!(remote.jobs().await, 1, "the remote did accept it");
    let detail = local.client.get_download(&id).await.unwrap();
    assert_eq!(detail.handoff, None, "nobody confirmed it");

    let done = local.handoff(&id, &saved, false).await.expect("retry");
    assert_eq!(remote.jobs().await, 1);
    let detail = local.client.get_download(&id).await.unwrap();
    assert_eq!(detail.handoff.as_ref(), Some(&done.handoff));
    let accepted = &done.handoff.remote_download_id;
    let on_remote = remote.client.get_download(accepted).await.unwrap();
    assert_eq!(on_remote.summary.original_url, URL);

    // Not a success when the job no longer runs there.
    let cancel = CancelRequest {
        delete_partial: true,
    };
    remote.client.cancel(accepted, cancel).await.unwrap();
    let (status, _, message) = refusal(local.handoff(&id, &saved, false).await);
    assert_eq!(status, 502);
    assert!(message.contains("cancelled"), "{message}");
    assert_eq!(remote.jobs().await, 1);

    // It stays with the remote until the user resumes this one download.
    assert_eq!(local.client.resume_all(false).await.unwrap(), 0);
    let detail = local.client.get_download(&id).await.unwrap();
    assert_eq!(detail.summary.state, DownloadState::Paused);
    let resume = ResumeRequest {
        restart_from_zero: false,
        queue: None,
        place: None,
        max_bps: None,
    };
    local.client.resume(&id, resume).await.unwrap();
    let detail = local.client.get_download(&id).await.unwrap();
    assert_eq!(detail.handoff, None);
    tokio::join!(local.stop(), remote.stop());
}

#[tokio::test]
async fn a_remote_that_redirects_refuses_or_is_too_old_changes_nothing() {
    let (mut local, mut remote) = tokio::join!(Daemon::start(), Daemon::start());
    let front = Front::start(remote.client.clone()).await;
    let saved = local.save(&front).await;
    let id = local.add(json!({ "url": URL, "start_paused": true })).await;

    front.redirect.store(true, Ordering::SeqCst);
    assert_eq!(refusal(local.handoff(&id, &saved, false).await).0, 502);
    assert_eq!(front.requests.lock().unwrap().len(), 1, "not followed");
    front.redirect.store(false, Ordering::SeqCst);

    front.old.store(true, Ordering::SeqCst);
    let (_, _, message) = refusal(local.handoff(&id, &saved, false).await);
    assert!(message.contains("too old"), "{message}");
    assert_eq!(front.posts().len(), 0);
    front.old.store(false, Ordering::SeqCst);

    // The remote refuses a private target: the permission of the local job is not passed on.
    let private = json!({
        "url": "http://127.0.0.1:9/f",
        "start_paused": true,
        "allow_private_network": true,
    });
    let private = local.add(private).await;
    let (status, code, _) = refusal(local.handoff(&private, &saved, false).await);
    assert_eq!((status, code), (502, ErrorCode::SsrfBlocked));
    assert_eq!(remote.jobs().await, 0);
    for id in [&id, &private] {
        let detail = local.client.get_download(id).await.unwrap();
        assert_eq!(detail.handoff, None);
        assert_eq!(detail.summary.state, DownloadState::Paused);
    }

    // The saved remote is on a private address. That opens nothing for downloads.
    for url in [front.url(), format!("{}/file", front.url())] {
        let request = serde_json::from_value(json!({ "url": url })).unwrap();
        let (_, code, _) = refusal(local.client.enqueue(&request).await);
        assert_eq!(code, ErrorCode::SsrfBlocked);
    }

    // These cannot be described by an address alone.
    let limited = json!({
        "url": URL,
        "start_paused": true,
        "allowed_hosts": ["files.example.invalid"],
    });
    let limited = local.add(limited).await;
    let (status, _, message) = refusal(local.handoff(&limited, &saved, false).await);
    assert_eq!(status, 409, "{message}");
    // The mark of a job that uses credentials from the vault, for example an `s3://` one.
    let vault = local.add(json!({ "url": URL, "start_paused": true })).await;
    let dirs = resolve_app_dirs(Some(&local.root.path().join("portable")), None).unwrap();
    rusqlite::Connection::open(dirs.db_path())
        .unwrap()
        .execute(
            "INSERT INTO settings (key, value_json, updated_at) VALUES (?1, 'true', 0)",
            [format!("dl_vault:{vault}")],
        )
        .unwrap();
    let before = front.requests.lock().unwrap().len();
    let (status, _, message) = refusal(local.handoff(&vault, &saved, true).await);
    assert_eq!(status, 409, "{message}");
    assert!(message.contains("vault"), "{message}");
    assert_eq!(front.requests.lock().unwrap().len(), before, "nothing sent");
    assert_eq!(
        refusal(local.handoff("unknown", &saved, false).await).0,
        404
    );
    let unknown = SavedRemoteView {
        id: "unknown".to_owned(),
        ..saved
    };
    assert_eq!(refusal(local.handoff(&id, &unknown, false).await).0, 404);
    tokio::join!(local.stop(), remote.stop());
}

#[tokio::test]
async fn one_idempotency_key_makes_one_download() {
    let mut daemon = Daemon::start().await;
    let request = |key: &str, url: &str| -> EnqueueRequest {
        serde_json::from_value(json!({ "url": url, "start_paused": true, "idempotency_key": key }))
            .unwrap()
    };
    let one = request("k-1", URL);
    let same = || daemon.client.enqueue(&one);
    let answers = tokio::join!(same(), same(), same(), same(), same(), same());
    let first = answers.0.unwrap().id;
    for other in [answers.1, answers.2, answers.3, answers.4, answers.5] {
        assert_eq!(other.unwrap().id, first);
    }
    assert_eq!(daemon.jobs().await, 1);

    let other_url = request("k-1", "https://files.example.invalid/other");
    assert_eq!(refusal(daemon.client.enqueue(&other_url).await).0, 409);
    for (key, url) in [("", URL), ("a b", URL), ("k-2", "ftp://example.invalid/f")] {
        let refused = daemon.client.enqueue(&request(key, url)).await;
        assert_eq!(refusal(refused).0, 400, "{key:?} {url}");
    }

    // The key is remembered over a restart and forgotten with its download.
    daemon.stop().await;
    let root = std::mem::replace(&mut daemon.root, TempDir::new().unwrap());
    let mut daemon = Daemon::start_in(root).await;
    assert_eq!(daemon.client.enqueue(&one).await.unwrap().id, first);
    daemon.client.delete_download(&first, false).await.unwrap();
    assert_ne!(daemon.client.enqueue(&one).await.unwrap().id, first);
    assert_eq!(daemon.jobs().await, 1);
    daemon.stop().await;
}
