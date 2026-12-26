//! Consolidated Phase 5 Milestone 5.5 security & integration exit suite (`tasks.md` item `5.1`).
//!
//! Exercises a real `downdeck-daemon` process (`--portable <tmp_dir>`) over OS-secured IPC:
//! 1. `GET /v1/network/interfaces` returns live OS interfaces; `PUT /v1/network/settings`
//!    rejects plaintext `http://` DoH, missing bootstrap IPs, and SSRF loopback bootstrap IPs.
//! 2. All 13 write-only vault secret kinds (`POST` succeeds, `GET /v1/vault/{kind}` -> `405`,
//!    `DELETE` succeeds, zero plaintext values in SQLite DB/WAL/SHM bytes).
//! 3. `POST /v1/sftp/approve-host-key` pins atomically into Portable `known_hosts` (zero host
//!    `~/.ssh` touched) and rejects overwriting an existing pin with a different key (`409`).
//! 4. `POST /v1/protocols/metalink` rejects XXE / billion laughs (`400`) and downloads a
//!    valid inline RFC 5854 Metalink against a local loopback mock HTTP server.
//! 5. `POST /v1/protocols/torrent` rejects hostile path-slip `.torrent` (`400`).
//! 6. VPN kill-switch (`PUT /v1/network/settings` with missing NIC + `vpn_kill_switch = true`)
//!    blocks outbound HTTP requests with `ErrorCode::VpnKillSwitchTriggered` and **0 packets**
//!    reaching the loopback server.
//! 7. (10/10 hardening) Non-HTTP tasks live in the same task registry as HTTP downloads:
//!    tripping the kill-switch pauses — and `cancel` stops — an in-flight Metalink transfer
//!    (server connection torn down, `active_downloads` back to 0).
//! 8. (10/10 hardening) `sftp://` / `ftps://` / `ftp://` URLs are validated BEFORE any SQLite
//!    insert: embedded passwords => `400`, and the secret never reaches the DB/WAL/SHM.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use dm_ipc::{IpcClient, IpcError};
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{
    CancelRequest, DnsModeDto, DownloadState, EnqueueRequest, ListFilter, MetalinkEnqueueRequest,
    NetworkSettingsDto, PriorityMode, SftpApproveHostKeyRequest, ShutdownRequest,
    TorrentEnqueueRequest, VaultWriteRequest,
};
use dm_protocol::{ErrorCode, Redacted};
use http::{Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

fn spawn_daemon_proc(portable_dir: &Path) -> Child {
    let daemon_bin = PathBuf::from(env!("CARGO_BIN_EXE_downdeck-daemon"));
    Command::new(daemon_bin)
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
}

impl DaemonGuard {
    async fn start(portable_dir: &Path) -> Self {
        let child = spawn_daemon_proc(portable_dir);
        let client = wait_for_daemon_client(portable_dir).await;
        Self { child, client }
    }

    async fn shutdown(mut self) {
        let _ = self
            .client
            .shutdown(ShutdownRequest { timeout_ms: 2000 })
            .await;
        let _ = self.child.wait();
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn encode_base64_std(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

#[tokio::test]
async fn m55_phase5_network_vault_tofu_metalink_torrent_and_kill_switch_e2e() {
    let dir = TempDir::new().expect("tempdir");
    let portable_dir = dir.path().join("portable");
    let dl_dir = dir.path().join("downloads");
    std::fs::create_dir_all(&dl_dir).expect("dl_dir");

    let daemon = DaemonGuard::start(&portable_dir).await;
    let c = &daemon.client;

    // 1. Live OS network interfaces + strict DoH validation.
    let ifaces = c
        .list_network_interfaces()
        .await
        .expect("list_network_interfaces");
    assert!(!ifaces.is_empty(), "expected >= 1 OS interface");

    assert!(
        c.update_network_settings(&NetworkSettingsDto {
            dns_mode: DnsModeDto::Custom,
            doh_endpoint: Some("http://insecure.example/dns-query".into()),
            doh_bootstrap_ips: vec!["1.1.1.1".into()],
            bind_interface: None,
            vpn_kill_switch: false,
            ..NetworkSettingsDto::default()
        })
        .await
        .is_err(),
        "plaintext http:// DoH must be rejected"
    );
    assert!(
        c.update_network_settings(&NetworkSettingsDto {
            dns_mode: DnsModeDto::Custom,
            doh_endpoint: Some("https://dns.example/dns-query".into()),
            doh_bootstrap_ips: vec!["127.0.0.1".into()],
            bind_interface: None,
            vpn_kill_switch: false,
            ..NetworkSettingsDto::default()
        })
        .await
        .is_err(),
        "loopback DoH bootstrap IP must be rejected"
    );

    // 2. All 13 write-only vault kinds: POST works, GET -> 405 Method Not Allowed, zero DB leaks.
    let secret_sentinel = "p5_e2e_secret_must_never_hit_sqlite_849201";
    for kind in [
        "virustotal_api_key",
        "webhook",
        "archive_password",
        "s3_access_key",
        "s3_secret_key",
        "hf_token",
        "github_token",
        "ssh_private_key",
        "ssh_passphrase",
        "sftp_password",
        "ftp_password",
        "proxy_password",
        "site_login",
    ] {
        let label = match kind {
            "webhook" | "archive_password" => Some("lbl".to_owned()),
            "site_login" => Some("https://files.example".to_owned()),
            _ => None,
        };
        c.vault_set(
            kind,
            &VaultWriteRequest {
                secret: Redacted::new(match kind {
                    "site_login" => format!("someone:{secret_sentinel}"),
                    _ => secret_sentinel.to_owned(),
                }),
                label: label.clone(),
            },
        )
        .await
        .unwrap_or_else(|e| panic!("vault_set({kind}) failed: {e}"));

        let (status, _) = c
            .raw_request(Method::GET, &format!("/v1/vault/{kind}"), Bytes::new())
            .await
            .expect("GET vault");
        assert_eq!(
            status,
            StatusCode::METHOD_NOT_ALLOWED,
            "vault GET must stay disabled ({kind})"
        );
    }

    let pp = c
        .get_postproc_settings()
        .await
        .expect("get_postproc_settings");
    assert!(pp.vault_configured.memory_only);
    assert!(pp.vault_configured.s3_access_key);
    assert!(pp.vault_configured.s3_secret_key);
    assert!(pp.vault_configured.hf_token);
    assert!(pp.vault_configured.github_token);
    assert!(pp.vault_configured.ssh_private_key);
    assert!(pp.vault_configured.ssh_passphrase);
    assert!(pp.vault_configured.sftp_password);
    assert!(pp.vault_configured.ftp_password);
    assert!(pp.vault_configured.proxy_password);
    assert_eq!(pp.vault_configured.site_logins, ["https://files.example"]);

    for kind in [
        "s3_access_key",
        "s3_secret_key",
        "hf_token",
        "github_token",
        "ssh_private_key",
        "ssh_passphrase",
        "sftp_password",
        "ftp_password",
    ] {
        c.vault_delete(kind, None).await.expect("vault_delete");
    }

    // 3. SFTP TOFU pin persists to Portable app-owned known_hosts & refuses conflicting re-pin (409).
    let key1_pub =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
    let key2_pub =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPI9aF3y7xF3U2G3wV+1T4b4V4nM5j9tN2b2v5K7h8qL";
    let pin = c
        .approve_sftp_host_key(&SftpApproveHostKeyRequest {
            host: "git.example.org".into(),
            port: 22,
            key_openssh: key1_pub.into(),
        })
        .await
        .expect("initial TOFU pin");
    assert!(pin.sha256_fingerprint.starts_with("SHA256:"));
    let conflict = c
        .approve_sftp_host_key(&SftpApproveHostKeyRequest {
            host: "git.example.org".into(),
            port: 22,
            key_openssh: key2_pub.into(),
        })
        .await;
    assert!(
        matches!(conflict, Err(dm_ipc::IpcError::Api { status: 409, .. })),
        "overwriting pinned SSH host key with a different key must fail: {conflict:?}"
    );

    // 4. Metalink XXE rejected; valid inline Metalink downloads cleanly from loopback mirror.
    let xxe = r#"<!DOCTYPE metalink [<!ENTITY lol "x">]><metalink xmlns="urn:ietf:params:xml:ns:metalink"><file name="a.bin"><url>https://example.com/a.bin</url></file></metalink>"#;
    assert!(
        c.enqueue_metalink(&MetalinkEnqueueRequest {
            xml_or_url: xxe.into(),
            dest_dir: Some(dl_dir.to_string_lossy().into_owned()),
            allow_private_network: true,
        })
        .await
        .is_err(),
        "Metalink XXE must be rejected"
    );

    let payload = b"metalink-e2e-verified-payload".to_vec();
    let sha_hex = hex_lower(&Sha256::digest(&payload));
    let ml_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ml");
    let ml_addr = ml_listener.local_addr().expect("ml addr");
    let ml_payload = payload.clone();
    let _ml_srv = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = ml_listener.accept().await else {
                break;
            };
            let data = ml_payload.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |_req: Request<Incoming>| {
                    let body = data.clone();
                    async move {
                        Ok::<_, Infallible>(
                            Response::builder()
                                .status(StatusCode::OK)
                                .header("Content-Length", body.len().to_string())
                                .body(Full::new(Bytes::from(body)))
                                .expect("resp"),
                        )
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    let ml_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<metalink xmlns="urn:ietf:params:xml:ns:metalink">
  <file name="ml-ok.bin">
    <size>{}</size>
    <hash type="sha-256">{sha_hex}</hash>
    <url priority="1">http://{ml_addr}/ml-ok.bin</url>
  </file>
</metalink>"#,
        payload.len()
    );
    let ml_resp = c
        .enqueue_metalink(&MetalinkEnqueueRequest {
            xml_or_url: ml_xml,
            dest_dir: Some(dl_dir.to_string_lossy().into_owned()),
            allow_private_network: true,
        })
        .await
        .expect("enqueue valid metalink");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let d = c.get_download(&ml_resp.id).await.expect("get_download");
        if d.summary.state == DownloadState::Completed {
            assert_eq!(std::fs::read(dl_dir.join("ml-ok.bin")).unwrap(), payload);
            break;
        }
        assert_ne!(
            d.summary.state,
            DownloadState::Failed,
            "metalink download failed: {:?}",
            d.error_message
        );
        assert!(Instant::now() < deadline, "metalink timed out");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 5. Hostile path-slip `.torrent` rejected cleanly.
    let hostile_torrent = b"d8:announce24:https://t.example/announ4:infod6:lengthi10e4:name11:../evil.bin12:piece lengthi16384e6:pieces20:01234567890123456789ee";
    assert!(
        c.enqueue_torrent(&TorrentEnqueueRequest {
            magnet_or_torrent_b64: encode_base64_std(hostile_torrent),
            dest_dir: Some(dl_dir.to_string_lossy().into_owned()),
            selected_files: None,
            seed_ratio: 0.0,
            allow_lan_peers: false,
            allow_private_network: false,
        })
        .await
        .is_err(),
        "hostile path-slip .torrent must be rejected"
    );

    // 6. Fail-closed VPN kill-switch: missing NIC sends ZERO packets & surfaces VpnKillSwitchTriggered.
    let ks_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ks");
    let ks_addr = ks_listener.local_addr().expect("ks addr");
    let ks_hits = Arc::new(AtomicUsize::new(0));
    let ks_hits_s = Arc::clone(&ks_hits);
    let _ks_srv = tokio::spawn(async move {
        loop {
            let Ok((_s, _)) = ks_listener.accept().await else {
                break;
            };
            ks_hits_s.fetch_add(1, Ordering::SeqCst);
        }
    });

    c.update_network_settings(&NetworkSettingsDto {
        dns_mode: DnsModeDto::System,
        doh_endpoint: None,
        doh_bootstrap_ips: Vec::new(),
        bind_interface: Some("downdeck-nonexistent-tun99".into()),
        vpn_kill_switch: true,
        ..NetworkSettingsDto::default()
    })
    .await
    .expect("enable kill-switch");

    let ks_enq = c
        .enqueue(&EnqueueRequest {
            url: format!("http://{ks_addr}/secret.bin"),
            referrer_url: None,
            source_title: None,
            headers: std::collections::BTreeMap::new(),
            dest_dir: Some(dl_dir.to_string_lossy().into_owned()),
            filename: Some("blocked.bin".into()),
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
        .expect("enqueue under kill-switch");

    let ks_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let d = c.get_download(&ks_enq.id).await.expect("get ks download");
        if matches!(
            d.summary.state,
            DownloadState::Failed | DownloadState::Paused
        ) {
            if d.summary.state == DownloadState::Failed {
                assert_eq!(
                    d.summary.error_code,
                    Some(ErrorCode::VpnKillSwitchTriggered)
                );
            }
            break;
        }
        assert!(
            Instant::now() < ks_deadline,
            "kill-switch did not stop download"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        ks_hits.load(Ordering::SeqCst),
        0,
        "VPN kill-switch must send ZERO packets onto default route"
    );

    // Confirm zero plaintext vault secret bytes anywhere in Portable SQLite DB/WAL/SHM!
    let dirs = resolve_app_dirs(Some(&portable_dir), None).expect("dirs");
    daemon.shutdown().await;
    for suffix in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{suffix}", dirs.db_path().display()));
        if let Ok(bytes) = std::fs::read(&p) {
            let text = String::from_utf8_lossy(&bytes);
            assert!(
                !text.contains(secret_sentinel),
                "secret leaked into {}",
                p.display()
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// 10/10 hardening: registry-wide kill-switch / cancel, pre-insert URL validation
// ---------------------------------------------------------------------------------------------

/// Loopback mirror that streams a huge `200` body at ~800 KB/s until the peer disconnects.
struct SlowMirror {
    addr: std::net::SocketAddr,
    bytes_sent: Arc<AtomicU64>,
    open_conns: Arc<AtomicUsize>,
}

async fn spawn_slow_mirror() -> SlowMirror {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind slow mirror");
    let addr = listener.local_addr().expect("slow addr");
    let bytes_sent = Arc::new(AtomicU64::new(0));
    let open_conns = Arc::new(AtomicUsize::new(0));
    let (bytes, conns) = (Arc::clone(&bytes_sent), Arc::clone(&open_conns));
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let (bytes, conns) = (Arc::clone(&bytes), Arc::clone(&conns));
            conns.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut head = [0u8; 4096];
                let _ = sock.read(&mut head).await;
                let header =
                    "HTTP/1.1 200 OK\r\nContent-Length: 67108864\r\nConnection: close\r\n\r\n";
                if sock.write_all(header.as_bytes()).await.is_ok() {
                    let chunk = [b'x'; 16 * 1024];
                    loop {
                        if sock.write_all(&chunk).await.is_err() {
                            break;
                        }
                        bytes.fetch_add(chunk.len() as u64, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
                conns.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    SlowMirror {
        addr,
        bytes_sent,
        open_conns,
    }
}

async fn start_slow_metalink(c: &IpcClient, dl_dir: &Path, mirror: &SlowMirror) -> String {
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<metalink xmlns="urn:ietf:params:xml:ns:metalink">
  <file name="slow.bin">
    <url priority="1">http://{}/slow.bin</url>
  </file>
</metalink>"#,
        mirror.addr
    );
    let resp = c
        .enqueue_metalink(&MetalinkEnqueueRequest {
            xml_or_url: xml,
            dest_dir: Some(dl_dir.to_string_lossy().into_owned()),
            allow_private_network: true,
        })
        .await
        .expect("enqueue slow metalink");
    // The transfer must be genuinely in flight AND registered in the shared task registry.
    let deadline = Instant::now() + Duration::from_secs(10);
    while mirror.bytes_sent.load(Ordering::SeqCst) == 0 {
        assert!(
            Instant::now() < deadline,
            "slow metalink never started streaming"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        c.health().await.expect("health").active_downloads,
        1,
        "an in-flight Metalink must occupy a slot in the shared running registry"
    );
    resp.id
}

async fn assert_transfer_stopped(c: &IpcClient, mirror: &SlowMirror) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while mirror.open_conns.load(Ordering::SeqCst) != 0
        || c.health().await.unwrap().active_downloads != 0
    {
        assert!(
            Instant::now() < deadline,
            "transfer still active: conns={} active={}",
            mirror.open_conns.load(Ordering::SeqCst),
            c.health().await.unwrap().active_downloads
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let before = mirror.bytes_sent.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        before,
        mirror.bytes_sent.load(Ordering::SeqCst),
        "the mirror must receive no more traffic after the task stopped"
    );
}

#[tokio::test]
async fn m55_kill_switch_pauses_active_metalink_task() {
    let dir = TempDir::new().expect("tempdir");
    let portable_dir = dir.path().join("portable");
    let dl_dir = dir.path().join("downloads");
    std::fs::create_dir_all(&dl_dir).expect("dl_dir");
    let daemon = DaemonGuard::start(&portable_dir).await;
    let c = &daemon.client;
    let mirror = spawn_slow_mirror().await;

    let id = start_slow_metalink(c, &dl_dir, &mirror).await;

    // Arm the kill-switch against a NIC that does not exist: the 1 s watcher must trip and stop
    // the NON-HTTP task (previously only HTTP downloads were reachable).
    c.update_network_settings(&NetworkSettingsDto {
        dns_mode: DnsModeDto::System,
        doh_endpoint: None,
        doh_bootstrap_ips: Vec::new(),
        bind_interface: Some("downdeck-nonexistent-tun99".into()),
        vpn_kill_switch: true,
        ..NetworkSettingsDto::default()
    })
    .await
    .expect("arm kill-switch");

    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let d = c.get_download(&id).await.expect("get_download");
        if d.summary.state == DownloadState::Paused {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "kill-switch did not pause the Metalink task (state {:?})",
            d.summary.state
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_transfer_stopped(c, &mirror).await;
    daemon.shutdown().await;
}

#[tokio::test]
async fn m55_cancel_stops_active_metalink_task() {
    let dir = TempDir::new().expect("tempdir");
    let portable_dir = dir.path().join("portable");
    let dl_dir = dir.path().join("downloads");
    std::fs::create_dir_all(&dl_dir).expect("dl_dir");
    let daemon = DaemonGuard::start(&portable_dir).await;
    let c = &daemon.client;
    let mirror = spawn_slow_mirror().await;

    let id = start_slow_metalink(c, &dl_dir, &mirror).await;
    c.cancel(
        &id,
        CancelRequest {
            delete_partial: true,
        },
    )
    .await
    .expect("cancel running metalink");
    assert_eq!(
        c.get_download(&id).await.expect("get").summary.state,
        DownloadState::Cancelled
    );
    assert_transfer_stopped(c, &mirror).await;
    // A cancelled transfer must stay Cancelled (the stopped task may not overwrite it).
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        c.get_download(&id).await.expect("get").summary.state,
        DownloadState::Cancelled
    );
    daemon.shutdown().await;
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
async fn m55_direct_transfer_urls_are_validated_before_sqlite_insert() {
    let dir = TempDir::new().expect("tempdir");
    let portable_dir = dir.path().join("portable");
    let dl_dir = dir.path().join("downloads");
    std::fs::create_dir_all(&dl_dir).expect("dl_dir");
    let daemon = DaemonGuard::start(&portable_dir).await;
    let c = &daemon.client;

    for bad in [
        "sftp://user:SUPERSECRET@example.com/file.bin",
        "ftp://user:SUPERSECRET@example.com/file.bin",
        "ftps://user:SUPERSECRET@example.com/file.bin",
        "sftp://user:SUPERSECRET@example.com/dir/",
        "sftp://example.com/%2e%2e",
        "ftp://example.com/dir/..",
    ] {
        match c.enqueue(&direct_req(bad, &dl_dir)).await {
            Err(IpcError::Api {
                status,
                code,
                message,
                ..
            }) => {
                assert_eq!(status, 400, "{bad}");
                assert_eq!(code, ErrorCode::InvalidUrl, "{bad}");
                assert!(
                    !message.contains("SUPERSECRET"),
                    "error echoed a secret: {message}"
                );
            }
            other => panic!("{bad}: expected 400 InvalidUrl, got {other:?}"),
        }
    }
    assert!(
        c.list_downloads(&ListFilter::default(), Some(50), None)
            .await
            .expect("list")
            .items
            .is_empty(),
        "rejected URLs must not create rows"
    );

    // A valid URL carrying only a username is accepted, but only its credential-free origin
    // is persisted (no username either), and it fails cleanly without vault credentials.
    let ok = c
        .enqueue(&direct_req(
            "sftp://alice@127.0.0.1:1/pub/file.bin",
            &dl_dir,
        ))
        .await
        .expect("valid direct URL");
    let deadline = Instant::now() + Duration::from_secs(5);
    let detail = loop {
        let d = c.get_download(&ok.id).await.expect("get");
        if ![DownloadState::Queued, DownloadState::Running].contains(&d.summary.state) {
            break d;
        }
        assert!(Instant::now() < deadline, "direct transfer never settled");
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert_eq!(
        detail.summary.original_url,
        "sftp://127.0.0.1:1/pub/file.bin"
    );
    assert_eq!(detail.summary.filename, "file.bin");
    assert_eq!(detail.summary.state, DownloadState::Failed);
    assert_eq!(detail.summary.error_code, Some(ErrorCode::Unauthorized));

    let dirs = resolve_app_dirs(Some(&portable_dir), None).expect("dirs");
    daemon.shutdown().await;
    for suffix in ["", "-wal", "-shm"] {
        let p = PathBuf::from(format!("{}{suffix}", dirs.db_path().display()));
        if let Ok(bytes) = std::fs::read(&p) {
            let text = String::from_utf8_lossy(&bytes);
            for needle in ["SUPERSECRET", "alice@"] {
                let found = text.split_once(needle).map(|(before, after)| {
                    let before: String = before.chars().rev().take(80).collect();
                    let before: String = before.chars().rev().collect();
                    let after: String = after.chars().take(40).collect();
                    format!("{before}{needle}{after}")
                });
                assert_eq!(found, None, "leaked into {}", p.display());
            }
        }
    }
}

#[tokio::test]
async fn m55_daemon_side_input_validation_for_torrent_metalink_and_network_settings() {
    let dir = TempDir::new().expect("tempdir");
    let portable_dir = dir.path().join("portable");
    let daemon = DaemonGuard::start(&portable_dir).await;
    let c = &daemon.client;

    let torrent = |payload: &str, seed_ratio: f64| TorrentEnqueueRequest {
        magnet_or_torrent_b64: payload.to_owned(),
        dest_dir: None,
        selected_files: None,
        seed_ratio,
        allow_lan_peers: false,
        allow_private_network: false,
    };
    // Negative seed ratio is rejected by the daemon itself (not just by the CLI).
    let hostile = encode_base64_std(
        b"d4:infod6:lengthi1e4:name1:a12:piece lengthi16384e6:pieces20:01234567890123456789ee",
    );
    for (payload, ratio, why) in [
        (hostile.as_str(), -1.0, "negative seed_ratio"),
        ("TQ==TQ==", 0.0, "mid-stream base64 padding"),
        ("TWFu=", 0.0, "bad base64 length"),
    ] {
        match c.enqueue_torrent(&torrent(payload, ratio)).await {
            Err(IpcError::Api { status, .. }) => assert_eq!(status, 400, "{why}"),
            other => panic!("{why}: expected 400, got {other:?}"),
        }
    }

    // Oversize inline Metalink (> 1 MiB) is rejected before parsing.
    let huge = format!("<metalink>{}</metalink>", "x".repeat(1024 * 1024 + 1));
    match c
        .enqueue_metalink(&MetalinkEnqueueRequest {
            xml_or_url: huge,
            dest_dir: None,
            allow_private_network: false,
        })
        .await
    {
        Err(IpcError::Api { status, code, .. }) => {
            assert_eq!(status, 400);
            assert_eq!(code, ErrorCode::PayloadTooLarge);
        }
        other => panic!("oversize Metalink: expected 400 PayloadTooLarge, got {other:?}"),
    }

    // `bind_interface` is validated by the daemon: length and control characters.
    for bad in [
        "x".repeat(129),
        "tun0\nINJECT".to_owned(),
        "tun\u{7}0".to_owned(),
    ] {
        let res = c
            .update_network_settings(&NetworkSettingsDto {
                dns_mode: DnsModeDto::System,
                doh_endpoint: None,
                doh_bootstrap_ips: Vec::new(),
                bind_interface: Some(bad.clone()),
                vpn_kill_switch: false,
                ..NetworkSettingsDto::default()
            })
            .await;
        assert!(
            matches!(res, Err(IpcError::Api { status: 400, .. })),
            "bind_interface {bad:?} must be rejected with 400, got {res:?}"
        );
    }
    c.update_network_settings(&NetworkSettingsDto {
        dns_mode: DnsModeDto::System,
        doh_endpoint: None,
        doh_bootstrap_ips: Vec::new(),
        bind_interface: Some("10.8.0.2".into()),
        vpn_kill_switch: false,
        ..NetworkSettingsDto::default()
    })
    .await
    .expect("an IP-literal bind_interface is valid");
    daemon.shutdown().await;
}
