//! A web site in memory, minisign signatures made with aws-lc-rs, and small programs that stand in
//! for a virus scanner and a user's hook.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _};
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;
use dm_protocol::base64;
use dm_protocol::v1::{
    AvConfigDto, DownloadDetail, DownloadState, EnqueueRequest, HookConfigDto, PostProcSettingsDto,
    SigningKeyCreateRequest, VaultWriteRequest, WebhookConfigDto,
};
use dm_storage::CoalescedPositionedStorage;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

type Pages = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// Serves what a test put there and records every request line and every posted body.
#[derive(Clone)]
pub struct Site {
    pub address: SocketAddr,
    pages: Pages,
    requests: Arc<Mutex<Vec<String>>>,
    posts: Arc<Mutex<Vec<String>>>,
}

impl Site {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Self {
            address: listener.local_addr().unwrap(),
            pages: Arc::default(),
            requests: Arc::default(),
            posts: Arc::default(),
        };
        let served = site.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let site = served.clone();
                tokio::spawn(async move {
                    let _ = site.answer(stream).await;
                });
            }
        });
        site
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub fn put(&self, path: &str, body: impl Into<Vec<u8>>) {
        self.pages
            .lock()
            .unwrap()
            .insert(path.to_owned(), body.into());
    }

    /// `path` answers with a redirect to `target`.
    pub fn redirect(&self, path: &str, target: &str) {
        self.put(path, format!("REDIRECT {target}"));
    }

    /// The distinct paths that were asked for, without the query.
    pub fn asked(&self) -> Vec<String> {
        let mut paths = self.requests.lock().unwrap().clone();
        paths.sort();
        paths.dedup();
        paths
    }

    pub fn posts(&self) -> Vec<String> {
        self.posts.lock().unwrap().clone()
    }

    async fn answer(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await?);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        let method = head.split(' ').next().unwrap_or_default().to_owned();
        let target = head.split(' ').nth(1).unwrap_or_default();
        let path = target.split('?').next().unwrap_or_default().to_owned();
        self.requests.lock().unwrap().push(path.clone());
        if method == "POST" {
            let length = head
                .to_ascii_lowercase()
                .split("content-length: ")
                .nth(1)
                .and_then(|r| r.lines().next()?.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let mut body = vec![0u8; length];
            stream.read_exact(&mut body).await?;
            self.posts
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&body).into_owned());
        }
        let page = if method == "POST" {
            Some(Vec::new())
        } else {
            self.pages.lock().unwrap().get(&path).cloned()
        };
        let redirect = page
            .as_deref()
            .and_then(|b| b.strip_prefix(b"REDIRECT "))
            .map(|to| String::from_utf8_lossy(to).into_owned());
        let (line, body) = match (redirect, page) {
            (Some(to), _) => (format!("302 Found\r\nLocation: {to}"), Vec::new()),
            (None, Some(body)) => ("200 OK".to_owned(), body),
            (None, None) => ("404 Not Found".to_owned(), Vec::new()),
        };
        // A path with `unsized` in it has no Content-Length.
        let length = if path.contains("unsized") {
            String::new()
        } else {
            format!("Content-Length: {}\r\n", body.len())
        };
        let answer = format!("HTTP/1.1 {line}\r\n{length}Connection: close\r\n\r\n");
        stream.write_all(answer.as_bytes()).await?;
        if method != "HEAD" {
            // A path with `slow` in it takes about 100 ms for each 64 KiB.
            for part in body.chunks(64 * 1024) {
                stream.write_all(part).await?;
                if path.contains("slow") {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
        stream.shutdown().await
    }
}

/// A minisign key pair, as `minisign -G` makes one.
pub struct Signer {
    key: Ed25519KeyPair,
    id: [u8; 8],
}

impl Signer {
    pub fn new(id: u8) -> Self {
        Self {
            key: Ed25519KeyPair::generate().unwrap(),
            id: [id; 8],
        }
    }

    pub fn public_key(&self) -> String {
        let mut raw = b"Ed".to_vec();
        raw.extend(self.id);
        raw.extend(self.key.public_key().as_ref());
        format!(
            "untrusted comment: minisign public key\n{}\n",
            base64::encode(&raw)
        )
    }

    pub fn request(&self, name: &str) -> SigningKeyCreateRequest {
        SigningKeyCreateRequest {
            name: name.to_owned(),
            public_key: self.public_key(),
        }
    }

    pub fn sign(&self, file: &[u8]) -> String {
        self.sign_as(*b"ED", file)
    }

    /// `Ed` is the old format, which signs the file itself.
    pub fn sign_as(&self, algorithm: [u8; 2], file: &[u8]) -> String {
        let signed = if algorithm == *b"ED" {
            dm_postproc::minisign::digest(file).unwrap().to_vec()
        } else {
            file.to_vec()
        };
        let signature = self.key.sign(&signed);
        let comment = "timestamp:1790000000\tfile:data.zip";
        let mut covered = signature.as_ref().to_vec();
        covered.extend(comment.as_bytes());
        let mut raw = algorithm.to_vec();
        raw.extend(self.id);
        raw.extend(signature.as_ref());
        format!(
            "untrusted comment: signature\n{}\ntrusted comment: {comment}\n{}\n",
            base64::encode(&raw),
            base64::encode(self.key.sign(&covered).as_ref()),
        )
    }
}

/// A ZIP file with one stored entry `inside.txt`.
pub fn zip() -> Vec<u8> {
    let (name, data) = (b"inside.txt", b"extracted content");
    let crc = data.iter().fold(!0u32, |mut crc, byte| {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
        crc
    });
    let mut fields = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
    fields.extend((!crc).to_le_bytes());
    fields.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
    fields.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
    fields.extend(u16::try_from(name.len()).unwrap().to_le_bytes());
    fields.extend([0, 0]);
    let mut out = b"PK\x03\x04".to_vec();
    out.extend(&fields);
    out.extend(name);
    out.extend(data);
    let directory = u32::try_from(out.len()).unwrap();
    out.extend(b"PK\x01\x02\x14\x00");
    out.extend(&fields);
    out.extend([0; 14]);
    out.extend(name);
    let size = u32::try_from(out.len()).unwrap() - directory;
    out.extend(b"PK\x05\x06\0\0\0\0\x01\x00\x01\x00");
    out.extend(size.to_le_bytes());
    out.extend(directory.to_le_bytes());
    out.extend([0, 0]);
    out
}

pub struct Bed {
    pub root: TempDir,
    pub site: Site,
    pub runtime: Option<DaemonRuntime>,
    pub client: IpcClient,
}

impl Bed {
    pub async fn new() -> Self {
        Self::with(Arc::new(CoalescedPositionedStorage::new())).await
    }

    pub async fn with(storage: Arc<CoalescedPositionedStorage>) -> Self {
        let root = TempDir::new().unwrap();
        std::fs::create_dir(root.path().join("files")).unwrap();
        let (runtime, client) = boot(&root, storage).await;
        Self {
            root,
            site: Site::start().await,
            runtime: Some(runtime),
            client,
        }
    }

    pub fn runtime(&self) -> &DaemonRuntime {
        self.runtime.as_ref().unwrap()
    }

    pub async fn stop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown.cancel();
            runtime.wait_and_shutdown().await.expect("shutdown");
        }
    }

    pub async fn restart(&mut self) {
        self.stop().await;
        let storage = Arc::new(CoalescedPositionedStorage::new());
        let (runtime, client) = boot(&self.root, storage).await;
        self.runtime = Some(runtime);
        self.client = client;
    }

    pub fn files(&self) -> PathBuf {
        self.root.path().join("files")
    }

    pub fn request(&self, path: &str) -> EnqueueRequest {
        serde_json::from_value(serde_json::json!({
            "url": self.site.url(path),
            "allow_private_network": true,
        }))
        .unwrap()
    }

    pub async fn add(&self, path: &str) -> String {
        let request = self.request(path);
        self.client.enqueue(&request).await.expect("enqueue").id
    }

    pub async fn detail(&self, id: &str) -> DownloadDetail {
        self.client.get_download(id).await.expect("get")
    }

    pub async fn until(&self, id: &str, done: impl Fn(&DownloadDetail) -> bool) -> DownloadDetail {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let detail = self.detail(id).await;
            if done(&detail) {
                return detail;
            }
            assert!(
                Instant::now() < deadline,
                "{:?} {:?} {:?} {:?}",
                detail.summary.state,
                detail.error_message,
                detail.postproc_status,
                detail.postproc_message
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Waits until the download is over and its actions, if it has any, are over too.
    pub async fn finished(&self, id: &str) -> DownloadDetail {
        self.until(id, |d| {
            matches!(
                d.summary.state,
                DownloadState::Completed | DownloadState::Failed
            ) && d.postproc_status.as_deref() != Some("running")
        })
        .await
    }

    /// Writes a small program that `body` describes, as a batch file or a shell script.
    pub fn program(&self, name: &str, windows: &str, unix: &str) -> PathBuf {
        let path = self.root.path().join(if cfg!(windows) {
            format!("{name}.cmd")
        } else {
            format!("{name}.sh")
        });
        let text = if cfg!(windows) {
            format!("@echo off\r\n{windows}\r\n")
        } else {
            format!("#!/bin/sh\n{unix}\n")
        };
        std::fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        path
    }

    /// Where the hook of [`Self::everything_on`] writes the file name it was given.
    pub fn hook_note(&self) -> PathBuf {
        self.root.path().join("hook-ran.txt")
    }

    /// Checksums, a scanner that answers with `scan_code`, extraction, a hook and a webhook.
    pub async fn everything_on(&self, scan_code: i32) -> PostProcSettingsDto {
        let scanner = self.program(
            "scanner",
            &format!("exit /b {scan_code}"),
            &format!("exit {scan_code}"),
        );
        let hook = self.program("hook", "echo %~1> \"%~2\"", "printf '%s' \"$1\" > \"$2\"");
        let vault = VaultWriteRequest {
            secret: dm_protocol::Redacted::new(self.site.url("/webhook")),
            label: Some("notify".to_owned()),
        };
        self.client.vault_set("webhook", &vault).await.unwrap();
        self.runtime()
            .manager
            .postproc
            .webhooks_reach_private_for_test
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let settings = PostProcSettingsDto {
            sibling_checksum_autofetch: true,
            auto_extract: true,
            av: AvConfigDto {
                enabled: true,
                engine: "clam_av".to_owned(),
                executable: Some(text(&scanner)),
            },
            hook: HookConfigDto {
                enabled: true,
                executable: text(&hook),
                args_template: vec!["{filename}".to_owned(), text(&self.hook_note())],
                timeout_secs: 30,
            },
            webhooks: vec![WebhookConfigDto {
                name: "notify".to_owned(),
                enabled: true,
                template: "generic_json".to_owned(),
                bearer_secret_label: None,
                telegram_chat_id: None,
            }],
            ..PostProcSettingsDto::default()
        };
        self.client
            .update_postproc_settings(&settings)
            .await
            .unwrap();
        settings
    }

    /// Fails if the archive was extracted, or if the hook or the webhook ran.
    pub fn assert_nothing_used_the_file(&self) {
        assert!(!self.files().join("inside.txt").exists(), "extracted");
        assert!(!self.hook_note().exists(), "the hook ran");
        assert!(self.site.posts().is_empty(), "the webhook ran");
    }
}

pub fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

async fn boot(
    root: &TempDir,
    storage: Arc<CoalescedPositionedStorage>,
) -> (DaemonRuntime, IpcClient) {
    let dirs = resolve_app_dirs(Some(&root.path().join("portable")), None).unwrap();
    let mut config = DaemonConfig::from_app_dirs(dirs.clone());
    config.default_dest_dir = root.path().join("files");
    let runtime = DaemonRuntime::start_with_storage(config, storage)
        .await
        .expect("daemon");
    let client = IpcClient::from_app_dirs(&dirs).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while client.health().await.is_err() {
        assert!(Instant::now() < deadline, "the daemon never answered");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (runtime, client)
}
