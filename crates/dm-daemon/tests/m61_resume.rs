//! Phase 6 Milestone 6.1 task `1.1`: durable, secret-free resume of **non-HTTP** downloads.
//!
//! Every test drives a real `downdeck-daemon --portable <tmp>` process over OS-secured IPC:
//! * Metalink / BitTorrent (BEP-19 web seed) / SFTP: pause mid-transfer -> resume -> byte-exact
//!   completion, proving staged data is **re-used** (piece-verified or `.ddpart` offset) instead of
//!   re-downloaded;
//! * kill-switch pause -> interface recovery -> resume;
//! * crash (process kill) -> after the restart non-HTTP downloads go on by themselves;
//! * corrupt / missing / tampered descriptor or payload => `Failed` + `INTERNAL_ERROR`, no panic;
//! * the descriptor, SQLite DB/WAL/SHM and `<data>/resume/` hold **zero** vault secrets, and are
//!   scrubbed on Completed / Cancelled / DELETE.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::format_push_string
)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;
use dm_protocol::ErrorCode;
use dm_protocol::Redacted;
use dm_protocol::v1::{
    CancelRequest, DnsModeDto, DownloadDetail, DownloadState, EnqueueRequest,
    MetalinkEnqueueRequest, NetworkSettingsDto, PriorityMode, ResumeRequest,
    SftpApproveHostKeyRequest, ShutdownRequest, TorrentEnqueueRequest, VaultWriteRequest,
};
use dm_protocols::torrent::metadata::sha1_bytes;
use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::server::{Auth, ChannelOpenHandle, Config as SshServerConfig, Handler, Msg, Session};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{
    Attrs, Data, FileAttributes, Handle, OpenFlags, SftpHandle, SftpString, Status,
    StatusCode as SftpStatus,
};
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

// ---------------------------------------------------------------------------------------------
// Daemon process harness
// ---------------------------------------------------------------------------------------------

fn spawn_daemon_proc(portable_dir: &Path) -> Child {
    Command::new(PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon")))
        .arg("--portable")
        .arg(portable_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn downdeck-daemon subprocess")
}

async fn wait_for_daemon_client(portable_dir: &Path) -> IpcClient {
    let dirs = resolve_app_dirs(Some(portable_dir), None).expect("resolve portable dirs");
    // The first start of a new program can take many seconds on a busy computer.
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if let Ok(client) = IpcClient::from_app_dirs(&dirs)
            && client.health().await.is_ok()
        {
            return client;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("downdeck-daemon did not become healthy");
}

struct DaemonGuard {
    child: Child,
    client: IpcClient,
    portable_dir: PathBuf,
}

impl DaemonGuard {
    async fn start(portable_dir: &Path) -> Self {
        let child = spawn_daemon_proc(portable_dir);
        let client = wait_for_daemon_client(portable_dir).await;
        Self {
            child,
            client,
            portable_dir: portable_dir.to_path_buf(),
        }
    }

    async fn shutdown(mut self) {
        let _ = self
            .client
            .shutdown(ShutdownRequest { timeout_ms: 2000 })
            .await;
        let _ = self.child.wait();
    }

    /// Simulates a crash: the process dies without any graceful drain.
    fn crash(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn resume_dir(&self) -> PathBuf {
        resolve_app_dirs(Some(&self.portable_dir), None)
            .expect("dirs")
            .root_dir
            .join("resume")
    }

    fn db_path(&self) -> PathBuf {
        resolve_app_dirs(Some(&self.portable_dir), None)
            .expect("dirs")
            .db_path()
    }

    fn setting(&self, key: &str) -> Option<String> {
        let conn = rusqlite::Connection::open_with_flags(
            self.db_path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("open db read-only");
        conn.busy_timeout(Duration::from_secs(5)).expect("busy");
        conn.query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            [key],
            |r| r.get::<_, String>(0),
        )
        .ok()
    }

    fn write_sql(&self, sql: &str, params: &[&str]) {
        let conn = rusqlite::Connection::open(self.db_path()).expect("open db rw");
        conn.busy_timeout(Duration::from_secs(5)).expect("busy");
        conn.execute(sql, rusqlite::params_from_iter(params.iter()))
            .expect("sql write");
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn wait_state(c: &IpcClient, id: &str, want: DownloadState, secs: u64) -> DownloadDetail {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let d = c.get_download(id).await.expect("get_download");
        if d.summary.state == want {
            return d;
        }
        assert!(
            !matches!(
                d.summary.state,
                DownloadState::Failed | DownloadState::Cancelled
            ) || matches!(want, DownloadState::Failed | DownloadState::Cancelled),
            "download reached {:?} while waiting for {want:?}: {:?}",
            d.summary.state,
            d.error_message
        );
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {want:?}; state {:?}",
            d.summary.state
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn wait_until(what: &str, secs: u64, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| u8::try_from((i.wrapping_mul(31).wrapping_add(i / 257)) & 0xFF).expect("byte"))
        .collect()
}

fn encode_base64_std(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).map_or(0, |b| u32::from(*b));
        let b2 = chunk.get(2).map_or(0, |b| u32::from(*b));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Throttled, Range-capable HTTP mirror (Metalink mirror + BEP-19 web seed)
// ---------------------------------------------------------------------------------------------

struct Mirror {
    addr: SocketAddr,
    sent: Arc<AtomicU64>,
}

/// Serves `payload` for any path, honouring `Range`; all connections share one pacing lock so the
/// aggregate rate is `16 KiB / chunk_ms` no matter how many pieces are in flight.
async fn spawn_mirror(payload: Arc<Vec<u8>>, chunk_ms: u64) -> Mirror {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mirror");
    let addr = listener.local_addr().expect("mirror addr");
    let sent = Arc::new(AtomicU64::new(0));
    let pace = Arc::new(tokio::sync::Mutex::new(()));
    let sent_c = Arc::clone(&sent);
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let (payload, sent, pace) =
                (Arc::clone(&payload), Arc::clone(&sent_c), Arc::clone(&pace));
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut tmp = [0u8; 2048];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&tmp[..n]),
                    }
                    if head.len() > 16 * 1024 {
                        return;
                    }
                }
                let text = String::from_utf8_lossy(&head).to_ascii_lowercase();
                let is_head = text.starts_with("head ");
                let total = payload.len();
                let range = text.lines().find_map(|l| {
                    let v = l.strip_prefix("range: bytes=")?;
                    let (a, b) = v.trim().split_once('-')?;
                    let start: usize = a.parse().ok()?;
                    let end: usize = if b.is_empty() {
                        total - 1
                    } else {
                        b.parse().ok()?
                    };
                    Some((start, end.min(total - 1)))
                });
                let (status, start, end) = match range {
                    Some((s, e)) if s <= e => ("206 Partial Content", s, e),
                    _ => ("200 OK", 0, total - 1),
                };
                let len = end - start + 1;
                let mut header = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n"
                );
                if status.starts_with("206") {
                    header.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
                }
                header.push_str("\r\n");
                if sock.write_all(header.as_bytes()).await.is_err() || is_head {
                    return;
                }
                let mut pos = start;
                while pos <= end {
                    let stop = (pos + 16 * 1024).min(end + 1);
                    let _gate = pace.lock().await;
                    if sock.write_all(&payload[pos..stop]).await.is_err() {
                        return;
                    }
                    sent.fetch_add((stop - pos) as u64, Ordering::SeqCst);
                    pos = stop;
                    tokio::time::sleep(Duration::from_millis(chunk_ms)).await;
                }
            });
        }
    });
    Mirror { addr, sent }
}

fn meta4_xml(name: &str, data: &[u8], piece_len: usize, mirror: SocketAddr) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<metalink xmlns="urn:ietf:params:xml:ns:metalink">
  <file name="{name}">
    <size>{}</size>
    <hash type="sha-256">{}</hash>
    <pieces length="{piece_len}" type="sha-256">
"#,
        data.len(),
        hex(&Sha256::digest(data))
    );
    for chunk in data.chunks(piece_len) {
        xml.push_str(&format!(
            "      <hash>{}</hash>\n",
            hex(&Sha256::digest(chunk))
        ));
    }
    xml.push_str(&format!(
        "    </pieces>\n    <url priority=\"1\">http://{mirror}/{name}</url>\n  </file>\n</metalink>"
    ));
    xml
}

fn benc_bytes(b: &[u8]) -> Vec<u8> {
    let mut out = format!("{}:", b.len()).into_bytes();
    out.extend_from_slice(b);
    out
}

/// Single-file `.torrent` with a BEP-19 `url-list` web seed.
fn make_torrent(name: &str, data: &[u8], piece_len: usize, webseed: &str) -> Vec<u8> {
    let mut pieces = Vec::new();
    for chunk in data.chunks(piece_len) {
        pieces.extend_from_slice(&sha1_bytes(chunk));
    }
    // Keys are written in sorted order: length, name, piece length, pieces.
    let mut info = b"d".to_vec();
    info.extend_from_slice(&benc_bytes(b"length"));
    info.extend_from_slice(format!("i{}e", data.len()).as_bytes());
    info.extend_from_slice(&benc_bytes(b"name"));
    info.extend_from_slice(&benc_bytes(name.as_bytes()));
    info.extend_from_slice(&benc_bytes(b"piece length"));
    info.extend_from_slice(format!("i{piece_len}e").as_bytes());
    info.extend_from_slice(&benc_bytes(b"pieces"));
    info.extend_from_slice(&benc_bytes(&pieces));
    info.push(b'e');
    let mut root = b"d".to_vec();
    root.extend_from_slice(&benc_bytes(b"info"));
    root.extend_from_slice(&info);
    root.extend_from_slice(&benc_bytes(b"url-list"));
    root.push(b'l');
    root.extend_from_slice(&benc_bytes(webseed.as_bytes()));
    root.push(b'e');
    root.push(b'e');
    root
}

async fn enqueue_metalink(c: &IpcClient, xml: String, dl_dir: &Path) -> String {
    c.enqueue_metalink(&MetalinkEnqueueRequest {
        xml_or_url: xml,
        dest_dir: Some(dl_dir.to_string_lossy().into_owned()),
        allow_private_network: true,
    })
    .await
    .expect("enqueue metalink")
    .id
}

fn staged_len(dl_dir: &Path, name: &str) -> u64 {
    std::fs::metadata(dl_dir.join(format!("{name}.ddpart"))).map_or(0, |m| m.len())
}

// ---------------------------------------------------------------------------------------------
// Metalink / BitTorrent: pause -> resume -> complete with piece reuse
// ---------------------------------------------------------------------------------------------

const PIECE: usize = 256 * 1024;

#[tokio::test]
async fn metalink_pause_resume_complete_reuses_verified_pieces() {
    let dir = TempDir::new().expect("tempdir");
    let dl_dir = dir.path().join("dl");
    std::fs::create_dir_all(&dl_dir).expect("dl");
    let payload = Arc::new(pattern(PIECE * 16));
    let mirror = spawn_mirror(Arc::clone(&payload), 8).await;
    let daemon = DaemonGuard::start(&dir.path().join("portable")).await;
    let c = &daemon.client;

    let id = enqueue_metalink(
        c,
        meta4_xml("ml.bin", &payload, PIECE, mirror.addr),
        &dl_dir,
    )
    .await;
    let key = format!("dl_resume:{id}");
    assert!(
        daemon.setting(&key).is_some(),
        "descriptor must be persisted at enqueue"
    );
    assert!(daemon.resume_dir().join(format!("{id}.meta4")).is_file());

    let total = payload.len() as u64;
    wait_until("1/3 transferred", 20, || {
        mirror.sent.load(Ordering::SeqCst) > total / 3
    })
    .await;
    c.pause(&id).await.expect("pause");
    wait_state(c, &id, DownloadState::Paused, 10).await;
    assert!(
        staged_len(&dl_dir, "ml.bin") > 0,
        "pause must keep the staged .ddpart"
    );
    let before = mirror.sent.load(Ordering::SeqCst);
    assert!(before < total, "pause landed too late for this test");

    c.resume(&id, ResumeRequest::default())
        .await
        .expect("resume");
    let done = wait_state(c, &id, DownloadState::Completed, 30).await;
    assert_eq!(
        std::fs::read(dl_dir.join("ml.bin")).expect("final"),
        *payload
    );
    assert_eq!(done.summary.total_bytes.unwrap_or(0), total);
    let second_phase = mirror.sent.load(Ordering::SeqCst) - before;
    assert!(
        second_phase + (2 * PIECE as u64) < total,
        "resume re-downloaded too much: {second_phase} of {total} bytes after resume"
    );

    // Terminal: descriptor + payload are scrubbed.
    assert!(
        daemon.setting(&key).is_none(),
        "descriptor must be scrubbed on Completed"
    );
    assert!(!daemon.resume_dir().join(format!("{id}.meta4")).exists());
    daemon.shutdown().await;
}

#[tokio::test]
async fn torrent_pause_resume_complete_reuses_staged_pieces() {
    let dir = TempDir::new().expect("tempdir");
    let dl_dir = dir.path().join("dl");
    std::fs::create_dir_all(&dl_dir).expect("dl");
    let payload = Arc::new(pattern(PIECE * 16));
    let mirror = spawn_mirror(Arc::clone(&payload), 8).await;
    let daemon = DaemonGuard::start(&dir.path().join("portable")).await;
    let c = &daemon.client;
    // Only the web server of this test is asked.
    let settings = NetworkSettingsDto {
        no_dht: true,
        ..net_settings(false)
    };
    c.update_network_settings(&settings).await.expect("network");

    let torrent = make_torrent(
        "t.bin",
        &payload,
        PIECE,
        &format!("http://{}/", mirror.addr),
    );
    let id = c
        .enqueue_torrent(&TorrentEnqueueRequest {
            magnet_or_torrent_b64: encode_base64_std(&torrent),
            dest_dir: Some(dl_dir.to_string_lossy().into_owned()),
            selected_files: None,
            seed_ratio: 0.0,
            allow_lan_peers: false,
            allow_private_network: true,
        })
        .await
        .expect("enqueue torrent")
        .id;
    assert!(daemon.setting(&format!("dl_resume:{id}")).is_some());
    assert!(daemon.resume_dir().join(format!("{id}.torrent")).is_file());

    let total = payload.len() as u64;
    wait_until("1/3 transferred", 20, || {
        mirror.sent.load(Ordering::SeqCst) > total / 3
    })
    .await;
    c.pause(&id).await.expect("pause");
    wait_state(c, &id, DownloadState::Paused, 10).await;
    assert!(
        staged_len(&dl_dir, "t.bin") > 0,
        "pause must keep staged pieces"
    );
    let before = mirror.sent.load(Ordering::SeqCst);
    assert!(before < total, "pause landed too late for this test");

    c.resume(&id, ResumeRequest::default())
        .await
        .expect("resume");
    wait_state(c, &id, DownloadState::Completed, 30).await;
    assert_eq!(
        std::fs::read(dl_dir.join("t.bin")).expect("final"),
        *payload
    );
    let second_phase = mirror.sent.load(Ordering::SeqCst) - before;
    assert!(
        second_phase + (2 * PIECE as u64) < total,
        "torrent resume re-downloaded too much: {second_phase} of {total}"
    );
    // Needed to share the file or to load it again. It goes with the row.
    let kept = daemon.resume_dir().join(format!("{id}.torrent"));
    assert!(kept.is_file());
    c.delete_download(&id, false).await.expect("delete");
    assert!(daemon.setting(&format!("dl_resume:{id}")).is_none());
    assert!(!kept.exists());
    daemon.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// SFTP (pure-Rust mock server): pause -> resume from `.ddpart` offset -> complete
// ---------------------------------------------------------------------------------------------

/// Offset of the first `read` of every SFTP session, in session order.
type FirstReads = Arc<Mutex<Vec<u64>>>;

struct MockSftpFs {
    payload: Arc<Vec<u8>>,
    first_reads: FirstReads,
    has_read: bool,
}

#[allow(clippy::unused_async_trait_impl)]
impl russh_sftp::server::Handler for MockSftpFs {
    type Error = SftpStatus;

    fn unimplemented(&self) -> Self::Error {
        SftpStatus::OpUnsupported
    }

    async fn open(
        &mut self,
        id: u32,
        _filename: SftpString,
        _pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        Ok(Handle {
            id,
            handle: SftpHandle::from("h0".to_owned()),
        })
    }

    async fn stat(&mut self, id: u32, _path: SftpString) -> Result<Attrs, Self::Error> {
        Ok(Attrs {
            id,
            attrs: FileAttributes {
                size: Some(self.payload.len() as u64),
                ..FileAttributes::default()
            },
        })
    }

    async fn read(
        &mut self,
        id: u32,
        _handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let start = usize::try_from(offset).unwrap_or(self.payload.len());
        if start >= self.payload.len() {
            return Err(SftpStatus::Eof);
        }
        let end = start.saturating_add(len as usize).min(self.payload.len());
        if !self.has_read {
            self.has_read = true;
            self.first_reads.lock().expect("first_reads").push(offset);
        }
        tokio::time::sleep(Duration::from_millis(12)).await;
        Ok(Data {
            id,
            data: self.payload[start..end].to_vec(),
        })
    }

    async fn close(&mut self, id: u32, _handle: SftpHandle) -> Result<Status, Self::Error> {
        Ok(Status {
            id,
            status_code: SftpStatus::Ok,
            error_message: String::new(),
            language_tag: "en".to_owned(),
        })
    }
}

struct MockSshHandler {
    payload: Arc<Vec<u8>>,
    first_reads: FirstReads,
    password: String,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

#[allow(clippy::unused_async_trait_impl)]
impl Handler for MockSshHandler {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if user == "tester" && password == self.password {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if name == "sftp"
            && let Some(channel) = self.channels.remove(&channel_id)
        {
            let _ = session.channel_success(channel_id);
            let sftp = MockSftpFs {
                payload: Arc::clone(&self.payload),
                first_reads: Arc::clone(&self.first_reads),
                has_read: false,
            };
            tokio::spawn(async move {
                russh_sftp::server::run(channel.into_stream(), sftp).await;
            });
        } else {
            let _ = session.channel_failure(channel_id);
        }
        Ok(())
    }
}

async fn spawn_mock_sftp(
    key: PrivateKey,
    payload: Arc<Vec<u8>>,
    password: &str,
) -> (SocketAddr, FirstReads) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ssh");
    let addr = listener.local_addr().expect("ssh addr");
    let first_reads = FirstReads::default();
    let first_reads_c = Arc::clone(&first_reads);
    let password = password.to_owned();
    let cfg = Arc::new(SshServerConfig {
        keys: vec![key],
        auth_rejection_time: Duration::from_millis(10),
        ..SshServerConfig::default()
    });
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let handler = MockSshHandler {
                payload: Arc::clone(&payload),
                first_reads: Arc::clone(&first_reads_c),
                password: password.clone(),
                channels: HashMap::new(),
            };
            let cfg = Arc::clone(&cfg);
            tokio::spawn(async move {
                let _ = russh::server::run_stream(cfg, stream, handler).await;
            });
        }
    });
    (addr, first_reads)
}

fn direct_req(url: &str, dl_dir: &Path) -> EnqueueRequest {
    EnqueueRequest {
        url: url.to_owned(),
        referrer_url: None,
        source_title: None,
        headers: std::collections::BTreeMap::new(),
        dest_dir: Some(dl_dir.to_string_lossy().into_owned()),
        filename: None,
        priority_mode: PriorityMode::NormalSegmented,
        expected_checksum: None,
        proxy: None,
        max_conns: None,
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

#[tokio::test]
async fn sftp_pause_resume_continues_from_ddpart_offset_and_holds_no_secret() {
    const PASSWORD: &str = "m61_sftp_password_sentinel_5521";
    let dir = TempDir::new().expect("tempdir");
    let dl_dir = dir.path().join("dl");
    std::fs::create_dir_all(&dl_dir).expect("dl");
    let payload = Arc::new(pattern(4 * 1024 * 1024));
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&[7u8; 32]));
    let (addr, first_reads) = spawn_mock_sftp(key.clone(), Arc::clone(&payload), PASSWORD).await;

    let daemon = DaemonGuard::start(&dir.path().join("portable")).await;
    let c = &daemon.client;
    c.approve_sftp_host_key(&SftpApproveHostKeyRequest {
        host: "127.0.0.1".into(),
        port: addr.port(),
        key_openssh: key.public_key().to_openssh().expect("openssh"),
    })
    .await
    .expect("TOFU approve");
    c.vault_set(
        "sftp_password",
        &VaultWriteRequest {
            secret: Redacted::new(PASSWORD.to_owned()),
            label: None,
        },
    )
    .await
    .expect("vault_set");

    let resp = c
        .enqueue(&direct_req(
            &format!("sftp://tester@127.0.0.1:{}/pub/big.bin", addr.port()),
            &dl_dir,
        ))
        .await
        .expect("enqueue sftp");
    let id = resp.id;

    // The descriptor carries the username and the credential-free origin, never the password.
    let desc = daemon
        .setting(&format!("dl_resume:{id}"))
        .expect("descriptor persisted");
    assert!(desc.contains("\"username\":\"tester\""), "{desc}");
    assert!(!desc.contains(PASSWORD));

    wait_until("some bytes staged", 20, || {
        staged_len(&dl_dir, "big.bin") > 256 * 1024
    })
    .await;
    c.pause(&id).await.expect("pause");
    wait_state(c, &id, DownloadState::Paused, 10).await;
    let staged = staged_len(&dl_dir, "big.bin");
    assert!(
        staged > 0 && staged < payload.len() as u64,
        "staged={staged}"
    );

    c.resume(&id, ResumeRequest::default())
        .await
        .expect("resume");
    wait_state(c, &id, DownloadState::Completed, 30).await;
    assert_eq!(
        std::fs::read(dl_dir.join("big.bin")).expect("final"),
        *payload
    );
    // Assert on where the resumed session STARTED, not on how many bytes the mock served: the
    // client keeps several reads in flight, so the paused session's requests are still being
    // answered after `Paused` and cannot be told apart by a shared byte counter.
    let first_reads = first_reads.lock().expect("first_reads").clone();
    assert_eq!(
        first_reads.len(),
        2,
        "one session per phase: {first_reads:?}"
    );
    assert_eq!(first_reads[0], 0, "{first_reads:?}");
    assert!(
        first_reads[1] >= staged && first_reads[1] < payload.len() as u64,
        "SFTP resume did not continue from the .ddpart offset: staged={staged} resumed_at={}",
        first_reads[1]
    );

    // Sentinel scan: DB, WAL, SHM and `<data>/resume/` hold zero secret bytes.
    let resume_dir = daemon.resume_dir();
    let db = daemon.db_path();
    assert!(
        daemon.setting(&format!("dl_resume:{id}")).is_none(),
        "scrubbed on Completed"
    );
    daemon.shutdown().await;
    assert_no_sentinel(&db, &resume_dir, PASSWORD);
}

fn assert_no_sentinel(db: &Path, resume_dir: &Path, sentinel: &str) {
    for suffix in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{suffix}", db.display()));
        if let Ok(bytes) = std::fs::read(&p) {
            assert!(
                !String::from_utf8_lossy(&bytes).contains(sentinel),
                "secret leaked into {}",
                p.display()
            );
        }
    }
    if let Ok(rd) = std::fs::read_dir(resume_dir) {
        for entry in rd.flatten() {
            let bytes = std::fs::read(entry.path()).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&bytes).contains(sentinel),
                "secret leaked into {}",
                entry.path().display()
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Kill-switch pause -> interface recovery -> resume
// ---------------------------------------------------------------------------------------------

fn net_settings(kill: bool) -> NetworkSettingsDto {
    NetworkSettingsDto {
        dns_mode: DnsModeDto::System,
        doh_endpoint: None,
        doh_bootstrap_ips: Vec::new(),
        bind_interface: kill.then(|| "downdeck-nonexistent-tun99".to_owned()),
        vpn_kill_switch: kill,
        ..NetworkSettingsDto::default()
    }
}

#[tokio::test]
async fn kill_switch_pause_then_interface_recovery_resume_completes() {
    let dir = TempDir::new().expect("tempdir");
    let dl_dir = dir.path().join("dl");
    std::fs::create_dir_all(&dl_dir).expect("dl");
    let payload = Arc::new(pattern(PIECE * 16));
    let mirror = spawn_mirror(Arc::clone(&payload), 8).await;
    let daemon = DaemonGuard::start(&dir.path().join("portable")).await;
    let c = &daemon.client;

    let id = enqueue_metalink(
        c,
        meta4_xml("ks.bin", &payload, PIECE, mirror.addr),
        &dl_dir,
    )
    .await;
    let total = payload.len() as u64;
    wait_until("1/4 transferred", 20, || {
        mirror.sent.load(Ordering::SeqCst) > total / 4
    })
    .await;

    c.update_network_settings(&net_settings(true))
        .await
        .expect("arm kill-switch");
    wait_state(c, &id, DownloadState::Paused, 15).await;
    assert!(staged_len(&dl_dir, "ks.bin") > 0);

    // Resuming while the interface is still missing must not leak a single byte.
    let frozen = mirror.sent.load(Ordering::SeqCst);
    let _ = c.resume(&id, ResumeRequest::default()).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        mirror.sent.load(Ordering::SeqCst) <= frozen + 64 * 1024,
        "traffic flowed while the kill-switch was tripped"
    );

    // Interface recovery: disarm, resume, complete.
    c.update_network_settings(&net_settings(false))
        .await
        .expect("disarm kill-switch");
    // The resume attempted while armed may still be unwinding: it fails closed and parks the row
    // as `Paused` only after this disarm. So resume whenever the row is parked, until it is done.
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let state = c.get_download(&id).await.expect("get").summary.state;
        match state {
            DownloadState::Completed => break,
            // A `409` here only means the state moved on since it was read.
            DownloadState::Paused => {
                let _ = c.resume(&id, ResumeRequest::default()).await;
            }
            DownloadState::Failed | DownloadState::Cancelled => {
                panic!("download reached {state:?} after the interface recovered")
            }
            _ => {}
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for Completed; state {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        std::fs::read(dl_dir.join("ks.bin")).expect("final"),
        *payload
    );
    daemon.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// Crash recovery: interrupted non-HTTP downloads go on by themselves
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn an_interrupted_protocol_download_goes_on_after_a_crash() {
    let dir = TempDir::new().expect("tempdir");
    let dl_dir = dir.path().join("dl");
    let portable = dir.path().join("portable");
    std::fs::create_dir_all(&dl_dir).expect("dl");
    let payload = Arc::new(pattern(PIECE * 16));
    let mirror = spawn_mirror(Arc::clone(&payload), 8).await;

    let daemon = DaemonGuard::start(&portable).await;
    let id = enqueue_metalink(
        &daemon.client,
        meta4_xml("crash.bin", &payload, PIECE, mirror.addr),
        &dl_dir,
    )
    .await;
    let total = payload.len() as u64;
    wait_until("1/3 transferred", 20, || {
        mirror.sent.load(Ordering::SeqCst) > total / 3
    })
    .await;
    assert_eq!(
        daemon
            .client
            .get_download(&id)
            .await
            .expect("get")
            .summary
            .state,
        DownloadState::Running
    );
    daemon.crash();

    let daemon = DaemonGuard::start(&portable).await;
    let c = &daemon.client;
    wait_state(c, &id, DownloadState::Completed, 40).await;
    assert_eq!(
        std::fs::read(dl_dir.join("crash.bin")).expect("final"),
        *payload
    );
    daemon.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// Corrupt / missing / tampered descriptors
// ---------------------------------------------------------------------------------------------

async fn paused_metalink(
    daemon: &DaemonGuard,
    dl_dir: &Path,
    mirror: &Mirror,
    payload: &[u8],
    name: &str,
) -> String {
    let c = &daemon.client;
    let id = enqueue_metalink(c, meta4_xml(name, payload, PIECE, mirror.addr), dl_dir).await;
    wait_until("transfer started", 20, || {
        mirror.sent.load(Ordering::SeqCst) > 64 * 1024
    })
    .await;
    c.pause(&id).await.expect("pause");
    wait_state(c, &id, DownloadState::Paused, 10).await;
    id
}

async fn assert_resume_fails_cleanly(c: &IpcClient, id: &str) {
    let _ = c.resume(id, ResumeRequest::default()).await;
    let d = wait_state(c, id, DownloadState::Failed, 15).await;
    assert_eq!(
        d.summary.error_code,
        Some(ErrorCode::InternalError),
        "message: {:?}",
        d.error_message
    );
    // The daemon is still alive and serving.
    c.health().await.expect("daemon survives a bad descriptor");
}

#[tokio::test]
async fn corrupt_missing_or_tampered_resume_state_fails_with_internal_error() {
    let dir = TempDir::new().expect("tempdir");
    let dl_dir = dir.path().join("dl");
    std::fs::create_dir_all(&dl_dir).expect("dl");
    let payload = Arc::new(pattern(PIECE * 16));
    let mirror = spawn_mirror(Arc::clone(&payload), 8).await;
    let daemon = DaemonGuard::start(&dir.path().join("portable")).await;
    let c = &daemon.client;

    // (a) descriptor JSON corrupted.
    let id_a = paused_metalink(&daemon, &dl_dir, &mirror, &payload, "a.bin").await;
    daemon.write_sql(
        "UPDATE settings SET value_json = ?1 WHERE key = ?2",
        &["{not json", &format!("dl_resume:{id_a}")],
    );
    assert_resume_fails_cleanly(c, &id_a).await;

    // (b) descriptor row missing entirely.
    let id_b = paused_metalink(&daemon, &dl_dir, &mirror, &payload, "b.bin").await;
    daemon.write_sql(
        "DELETE FROM settings WHERE key = ?1",
        &[&format!("dl_resume:{id_b}")],
    );
    assert_resume_fails_cleanly(c, &id_b).await;

    // (c) payload file tampered (SHA-256 pin must catch it).
    let id_c = paused_metalink(&daemon, &dl_dir, &mirror, &payload, "c.bin").await;
    std::fs::write(
        daemon.resume_dir().join(format!("{id_c}.meta4")),
        b"<metalink/>",
    )
    .expect("tamper payload");
    assert_resume_fails_cleanly(c, &id_c).await;

    // (d) payload file deleted.
    let id_d = paused_metalink(&daemon, &dl_dir, &mirror, &payload, "d.bin").await;
    std::fs::remove_file(daemon.resume_dir().join(format!("{id_d}.meta4"))).expect("rm payload");
    assert_resume_fails_cleanly(c, &id_d).await;

    daemon.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// Scrub on Cancelled / DELETE, restart_from_zero
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn cancel_and_delete_scrub_descriptors_and_staged_data() {
    let dir = TempDir::new().expect("tempdir");
    let dl_dir = dir.path().join("dl");
    std::fs::create_dir_all(&dl_dir).expect("dl");
    let payload = Arc::new(pattern(PIECE * 16));
    let mirror = spawn_mirror(Arc::clone(&payload), 8).await;
    let daemon = DaemonGuard::start(&dir.path().join("portable")).await;
    let c = &daemon.client;

    let id_cancel = paused_metalink(&daemon, &dl_dir, &mirror, &payload, "cx.bin").await;
    assert!(staged_len(&dl_dir, "cx.bin") > 0);
    c.cancel(
        &id_cancel,
        CancelRequest {
            delete_partial: true,
        },
    )
    .await
    .expect("cancel");
    assert!(daemon.setting(&format!("dl_resume:{id_cancel}")).is_none());
    assert!(
        !daemon
            .resume_dir()
            .join(format!("{id_cancel}.meta4"))
            .exists()
    );
    assert_eq!(
        staged_len(&dl_dir, "cx.bin"),
        0,
        "cancel + delete_partial removes .ddpart"
    );

    let id_del = paused_metalink(&daemon, &dl_dir, &mirror, &payload, "dx.bin").await;
    c.delete_download(&id_del, true).await.expect("delete");
    assert!(daemon.setting(&format!("dl_resume:{id_del}")).is_none());
    assert!(!daemon.resume_dir().join(format!("{id_del}.meta4")).exists());
    assert_eq!(staged_len(&dl_dir, "dx.bin"), 0);
    daemon.shutdown().await;
}

#[tokio::test]
async fn restart_from_zero_discards_staged_data_and_still_completes() {
    let dir = TempDir::new().expect("tempdir");
    let dl_dir = dir.path().join("dl");
    std::fs::create_dir_all(&dl_dir).expect("dl");
    let payload = Arc::new(pattern(PIECE * 8));
    let mirror = spawn_mirror(Arc::clone(&payload), 8).await;
    let daemon = DaemonGuard::start(&dir.path().join("portable")).await;
    let c = &daemon.client;

    let id = paused_metalink(&daemon, &dl_dir, &mirror, &payload, "rz.bin").await;
    let before = mirror.sent.load(Ordering::SeqCst);
    c.resume(
        &id,
        ResumeRequest {
            restart_from_zero: true,
            ..ResumeRequest::default()
        },
    )
    .await
    .expect("resume from zero");
    wait_state(c, &id, DownloadState::Completed, 30).await;
    assert_eq!(
        std::fs::read(dl_dir.join("rz.bin")).expect("final"),
        *payload
    );
    assert!(
        mirror.sent.load(Ordering::SeqCst) - before >= payload.len() as u64,
        "restart_from_zero must fetch every byte again"
    );
    daemon.shutdown().await;
}

#[tokio::test]
async fn a_paused_download_keeps_its_chosen_folder_across_a_restart() {
    let dir = TempDir::new().expect("tempdir");
    let portable = dir.path().join("portable");
    let chosen = dir.path().join("chosen");
    let mirror = spawn_mirror(Arc::new(pattern(64 * 1024)), 1).await;
    let daemon = DaemonGuard::start(&portable).await;
    let enqueue = serde_json::from_value(serde_json::json!({
        "url": format!("http://{}/f.bin", mirror.addr),
        "dest_dir": chosen,
        "start_paused": true,
        "allow_private_network": true,
    }))
    .expect("request");
    let id = daemon.client.enqueue(&enqueue).await.expect("enqueue").id;
    daemon.shutdown().await;

    let daemon = DaemonGuard::start(&portable).await;
    daemon
        .client
        .resume(&id, ResumeRequest::default())
        .await
        .expect("resume");
    wait_state(&daemon.client, &id, DownloadState::Completed, 30).await;
    assert!(chosen.join("f.bin").is_file(), "the chosen folder was lost");
    daemon.shutdown().await;
}

/// The row of a paused download can name a folder other than the pinned one (an older run applied a
/// rule while a remote refresh pinned the folder). After a restart the pinned folder still wins, and
/// the partial file in the other folder is left alone.
#[tokio::test]
async fn a_pinned_folder_wins_over_the_row_after_a_restart() {
    let dir = TempDir::new().expect("tempdir");
    let portable = dir.path().join("portable");
    let (pinned, other) = (dir.path().join("pinned"), dir.path().join("other"));
    std::fs::create_dir_all(&other).expect("other folder");
    let stray = other.join("f.bin.ddpart");
    std::fs::write(&stray, b"partial of an older run").expect("stray partial");
    let payload = pattern(64 * 1024);
    let mirror = spawn_mirror(Arc::new(payload.clone()), 1).await;
    let daemon = DaemonGuard::start(&portable).await;
    let enqueue = serde_json::from_value(serde_json::json!({
        "url": format!("http://{}/f.bin", mirror.addr),
        "dest_dir": pinned,
        "start_paused": true,
        "allow_private_network": true,
    }))
    .expect("request");
    let id = daemon.client.enqueue(&enqueue).await.expect("enqueue").id;
    let db = daemon.db_path();
    daemon.shutdown().await;
    rusqlite::Connection::open(db)
        .expect("open db")
        .execute(
            "UPDATE downloads SET dest_dir = ?1, temp_path = ?2, final_path = ?3 WHERE id = ?4",
            rusqlite::params![
                other.to_string_lossy(),
                stray.to_string_lossy(),
                other.join("f.bin").to_string_lossy(),
                id
            ],
        )
        .expect("move the row");

    let daemon = DaemonGuard::start(&portable).await;
    daemon
        .client
        .resume(&id, ResumeRequest::default())
        .await
        .expect("resume");
    wait_state(&daemon.client, &id, DownloadState::Completed, 30).await;
    assert_eq!(
        std::fs::read(pinned.join("f.bin")).expect("file in the pinned folder"),
        payload
    );
    assert!(!other.join("f.bin").exists(), "written outside the pin");
    assert_eq!(
        std::fs::read(&stray).expect("stray partial kept"),
        b"partial of an older run"
    );
    daemon.shutdown().await;
}

/// Until a download completes, a file at its final path belongs to the user.
#[tokio::test]
async fn deleting_an_unfinished_download_keeps_an_existing_file_of_that_name() {
    let dir = TempDir::new().expect("tempdir");
    let folder = dir.path().join("folder");
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join("f.bin"), b"the user's own file").expect("own file");
    let daemon = DaemonGuard::start(&dir.path().join("portable")).await;
    let enqueue = serde_json::from_value(serde_json::json!({
        "url": "http://127.0.0.1:9/f.bin",
        "dest_dir": folder,
        "start_paused": true,
        "allow_private_network": true,
    }))
    .expect("request");
    let id = daemon.client.enqueue(&enqueue).await.expect("enqueue").id;
    daemon
        .client
        .delete_download(&id, true)
        .await
        .expect("delete with files");
    assert_eq!(
        std::fs::read(folder.join("f.bin")).expect("own file kept"),
        b"the user's own file"
    );
    daemon.shutdown().await;
}

/// A non-HTTP job restarts from its own descriptor, so a new URL would never be used.
#[tokio::test]
async fn only_http_downloads_can_be_refreshed() {
    let dir = TempDir::new().expect("tempdir");
    let daemon = DaemonGuard::start(&dir.path().join("portable")).await;
    let enqueue = serde_json::from_value(serde_json::json!({
        "url": "sftp://user@127.0.0.1:9/f.bin",
        "dest_dir": dir.path().join("folder"),
        "allow_private_network": true,
    }))
    .expect("request");
    let id = daemon.client.enqueue(&enqueue).await.expect("enqueue").id;
    let refresh =
        serde_json::from_value(serde_json::json!({ "new_url": "https://example.com/f.bin" }))
            .expect("request");
    let err = daemon
        .client
        .refresh(&id, &refresh)
        .await
        .expect_err("refresh of an sftp job");
    assert!(err.to_string().contains("only http and https"), "{err}");
    let url = daemon
        .client
        .get_download(&id)
        .await
        .expect("get")
        .summary
        .original_url;
    assert!(url.starts_with("sftp://"), "the row is unchanged: {url}");
    daemon.shutdown().await;
}
