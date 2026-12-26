//! A daemon in this process, and an HTTP server whose faults are chosen by each test.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dm_core::traits::BoxFuture;
use dm_daemon::metered::MeteredSource;
use dm_daemon::{DaemonConfig, DaemonRuntime};
use dm_ipc::IpcClient;
use dm_platform::metered::{ConnectionCost, MeteredError};
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{
    DownloadDetail, DownloadDiagnostics, DownloadState, EnqueueRequest, NetworkSettingsDto,
    SettingsPatch, StreamEnqueueRequest,
};
use dm_storage::CoalescedPositionedStorage;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

pub const KIB: u64 = 1024;
pub const MIB: u64 = 1024 * 1024;

/// What the operating system answers in these tests.
pub struct FakeCost(pub Mutex<Result<ConnectionCost, ()>>);

impl FakeCost {
    pub fn new(cost: Result<ConnectionCost, ()>) -> Arc<Self> {
        Arc::new(Self(Mutex::new(cost)))
    }

    pub fn set(&self, cost: Result<ConnectionCost, ()>) {
        *self.0.lock().unwrap() = cost;
    }
}

impl MeteredSource for FakeCost {
    fn cost(&self) -> BoxFuture<'_, Result<ConnectionCost, MeteredError>> {
        let cost = *self.0.lock().unwrap();
        Box::pin(async move { cost.map_err(|()| MeteredError::Timeout) })
    }
}

pub struct Bed {
    pub root: TempDir,
    pub runtime: Option<DaemonRuntime>,
    pub client: IpcClient,
    pub cost: Arc<FakeCost>,
}

impl Bed {
    pub async fn new() -> Self {
        let storage = Arc::new(CoalescedPositionedStorage::new());
        Self::with(storage, FakeCost::new(Err(()))).await
    }

    pub async fn with(storage: Arc<CoalescedPositionedStorage>, cost: Arc<FakeCost>) -> Self {
        let root = TempDir::new().unwrap();
        std::fs::create_dir(root.path().join("files")).unwrap();
        let (runtime, client) = boot(&root, storage, &cost).await;
        // Tests do not ask the public table of torrent peers.
        let settings = NetworkSettingsDto {
            no_dht: true,
            ..NetworkSettingsDto::default()
        };
        let saved = client.update_network_settings(&settings).await;
        assert!(saved.expect("network settings").no_dht);
        Self {
            root,
            runtime: Some(runtime),
            client,
            cost,
        }
    }

    pub fn files(&self) -> PathBuf {
        self.root.path().join("files")
    }

    /// Stops the daemon and starts it again on the same folder.
    pub async fn restart(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown.cancel();
            runtime.wait_and_shutdown().await.expect("shutdown");
        }
        let storage = Arc::new(CoalescedPositionedStorage::new());
        let (runtime, client) = boot(&self.root, storage, &self.cost).await;
        self.runtime = Some(runtime);
        self.client = client;
    }

    pub fn request(&self, server: &Server, name: &str, connections: u8) -> EnqueueRequest {
        serde_json::from_value(serde_json::json!({
            "url": server.url(name),
            "dest_dir": self.files().to_string_lossy(),
            "filename": name,
            "max_conns": connections,
            "allow_private_network": true,
        }))
        .unwrap()
    }

    pub async fn add(&self, server: &Server, name: &str, connections: u8) -> String {
        let request = self.request(server, name, connections);
        self.client.enqueue(&request).await.expect("enqueue").id
    }

    pub async fn add_stream(&self, server: &Server, name: &str) -> String {
        let request: StreamEnqueueRequest = serde_json::from_value(serde_json::json!({
            "url": server.url("index.m3u8"),
            "dest_dir": self.files().to_string_lossy(),
            "filename": name,
            "allow_private_network": true,
        }))
        .unwrap();
        self.client
            .enqueue_stream(&request)
            .await
            .expect("stream")
            .id
    }

    pub async fn set(&self, patch: SettingsPatch) {
        self.client.update_settings(&patch).await.expect("settings");
    }

    pub async fn limit(&self, bps: u64) {
        self.set(SettingsPatch {
            global_max_bps: Some((bps > 0).then_some(bps)),
            ..SettingsPatch::default()
        })
        .await;
    }

    pub async fn state(&self, id: &str) -> DownloadState {
        self.detail(id).await.summary.state
    }

    pub async fn detail(&self, id: &str) -> DownloadDetail {
        self.client.get_download(id).await.expect("get")
    }

    pub async fn until(&self, id: &str, state: DownloadState, within: Duration) {
        let deadline = Instant::now() + within;
        loop {
            let detail = self.detail(id).await;
            if detail.summary.state == state {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{:?} instead of {state:?}: {:?}",
                detail.summary.state,
                detail.error_message
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Asks once a tenth of a second until `accept` agrees.
    pub async fn diagnosis(
        &self,
        id: &str,
        within: Duration,
        accept: impl Fn(&DownloadDiagnostics) -> bool,
    ) -> DownloadDiagnostics {
        let deadline = Instant::now() + within;
        loop {
            let found = self.client.diagnose(id).await.expect("diagnose");
            if accept(&found) {
                return found;
            }
            assert!(Instant::now() < deadline, "last answer: {found:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

async fn boot(
    root: &TempDir,
    storage: Arc<CoalescedPositionedStorage>,
    cost: &Arc<FakeCost>,
) -> (DaemonRuntime, IpcClient) {
    let dirs = resolve_app_dirs(Some(&root.path().join("portable")), None).unwrap();
    let mut config = DaemonConfig::from_app_dirs(dirs.clone());
    config.default_dest_dir = root.path().join("files");
    let source: Arc<dyn MeteredSource> = Arc::<FakeCost>::clone(cost);
    let poll = Duration::from_millis(50);
    let runtime = DaemonRuntime::start_with(config, storage, source, poll)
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

/// How a [`Server`] behaves. Everything can change while it runs.
#[derive(Default)]
pub struct Faults {
    /// Speed of each connection; `0` is as fast as possible.
    pub connection_bps: AtomicU64,
    /// Time before the response head.
    pub latency_ms: AtomicU64,
    /// From this request on, answer `429`.
    pub refuse_from: Option<usize>,
    /// Close the connection in the middle of every n-th answer.
    pub cut_every: Option<usize>,
    /// Body bytes written so far; only counted.
    pub sent: AtomicU64,
    /// First and last byte of every answer to a `GET`.
    pub asked: Mutex<Vec<(u64, u64)>>,
}

/// Serves `size` bytes under every name, with ranges, and an HLS playlist under `index.m3u8` whose
/// segments are ADTS audio.
pub struct Server {
    address: SocketAddr,
    pub faults: Arc<Faults>,
    requests: Arc<AtomicUsize>,
}

const SEGMENTS: usize = 400;
/// One segment: 100 frames of 2,007 bytes.
pub const SEGMENT_BYTES: u64 = 200_700;

impl Server {
    pub async fn start(size: u64, faults: Faults) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            address: listener.local_addr().unwrap(),
            faults: Arc::new(faults),
            requests: Arc::default(),
        };
        let (faults, requests) = (Arc::clone(&server.faults), Arc::clone(&server.requests));
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (faults, requests) = (Arc::clone(&faults), Arc::clone(&requests));
                tokio::spawn(async move {
                    let _ = answer(stream, size, &faults, &requests).await;
                });
            }
        });
        server
    }

    pub fn url(&self, name: &str) -> String {
        format!("http://{}/{name}", self.address)
    }

    pub fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

async fn read_head(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await?);
    }
    Ok(String::from_utf8_lossy(&head).to_ascii_lowercase())
}

async fn answer(
    mut stream: TcpStream,
    size: u64,
    faults: &Faults,
    requests: &AtomicUsize,
) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    loop {
        let head = read_head(&mut stream).await?;
        let number = requests.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(
            faults.latency_ms.load(Ordering::SeqCst),
        ))
        .await;
        if faults.refuse_from.is_some_and(|from| number >= from) {
            let refusal =
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nContent-Length: 0\r\n\r\n";
            stream.write_all(refusal.as_bytes()).await?;
            continue;
        }
        let path = head.split(' ').nth(1).unwrap_or_default();
        if path == "/index.m3u8" {
            let body = playlist();
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(body.as_bytes()).await?;
            continue;
        }
        let audio = path.strip_suffix(".aac").is_some();
        let whole = if audio { SEGMENT_BYTES } else { size };
        let range = head
            .split("range: bytes=")
            .nth(1)
            .and_then(|r| r.lines().next())
            .and_then(|r| r.split_once('-'))
            .and_then(|(a, b)| {
                let start = a.trim().parse::<u64>().ok()?;
                let end = b.trim().parse::<u64>().unwrap_or(whole - 1).min(whole - 1);
                Some((start, end))
            });
        let (start, end) = range.unwrap_or((0, whole - 1));
        let status = if range.is_some() {
            format!("206 Partial Content\r\nContent-Range: bytes {start}-{end}/{whole}")
        } else {
            "200 OK".to_owned()
        };
        let length = end - start + 1;
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\n\
             ETag: \"fixture\"\r\n\r\n"
        );
        stream.write_all(answer.as_bytes()).await?;
        if head.starts_with("get ") {
            faults.asked.lock().unwrap().push((start, end));
            let cut = faults.cut_every.is_some_and(|n| number % n == n - 1);
            let length = if cut { length / 2 } else { length };
            send(&mut stream, length, audio, faults).await?;
            if cut {
                return Ok(());
            }
        }
    }
}

async fn send(
    stream: &mut TcpStream,
    length: u64,
    audio: bool,
    faults: &Faults,
) -> std::io::Result<()> {
    let data = if audio {
        audio_segment()
    } else {
        vec![7u8; 8 * 1024]
    };
    let mut sent = 0u64;
    let started = Instant::now();
    while sent < length {
        let at = if audio {
            usize::try_from(sent).unwrap()
        } else {
            0
        };
        let left = usize::try_from(length - sent).unwrap_or(usize::MAX);
        let part = &data[at..(at + 8 * 1024).min(data.len())];
        let part = &part[..part.len().min(left)];
        stream.write_all(part).await?;
        sent += part.len() as u64;
        faults.sent.fetch_add(part.len() as u64, Ordering::Relaxed);
        let bps = faults.connection_bps.load(Ordering::SeqCst);
        if bps > 0 {
            #[allow(clippy::cast_precision_loss)]
            let due = Duration::from_secs_f64(sent as f64 / bps as f64);
            let ahead = due.saturating_sub(started.elapsed());
            if !ahead.is_zero() {
                tokio::time::sleep(ahead).await;
            }
        }
    }
    Ok(())
}

fn playlist() -> String {
    let mut out = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n".to_owned();
    for i in 0..SEGMENTS {
        let _ = write!(out, "#EXTINF:2.1,\ns{i}.aac\n");
    }
    out + "#EXT-X-ENDLIST\n"
}

/// 48 kHz stereo AAC-LC frames.
fn audio_segment() -> Vec<u8> {
    let length = 2_007usize;
    let mut frame = vec![0xFF, 0xF1, 0x4C, 0x80, 0, 0x1F, 0xFC];
    frame[3] |= u8::try_from((length >> 11) & 0x3).unwrap();
    frame[4] = u8::try_from((length >> 3) & 0xFF).unwrap();
    frame[5] |= u8::try_from((length & 0x7) << 5).unwrap();
    frame.resize(length, 9);
    frame.repeat(100)
}
