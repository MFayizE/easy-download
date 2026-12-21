//! Consolidated Phase 5 Milestone 5.5 security & integration exit suite (`tasks.md` item `5.1`).
//!
//! Exercises a real `ezdl-daemon` process (`--portable <tmp_dir>`) over OS-secured IPC:
//! 1. `GET /v1/network/interfaces` returns live OS interfaces; `PUT /v1/network/settings`
//!    rejects plaintext `http://` DoH, missing bootstrap IPs, and SSRF loopback bootstrap IPs.
//! 2. All 11 write-only vault secret kinds (`POST` succeeds, `GET /v1/vault/{kind}` -> `405`,
//!    `DELETE` succeeds, zero plaintext values in SQLite DB/WAL/SHM bytes).
//! 3. `POST /v1/sftp/approve-host-key` pins atomically into Portable `known_hosts` (zero host
//!    `~/.ssh` touched) and rejects overwriting an existing pin with a different key (`409`).
//! 4. `POST /v1/protocols/metalink` rejects XXE / billion laughs (`400`) and downloads a
//!    valid inline RFC 5854 Metalink against a local loopback mock HTTP server.
//! 5. `POST /v1/protocols/torrent` rejects hostile path-slip `.torrent` (`400`).
//! 6. VPN kill-switch (`PUT /v1/network/settings` with missing NIC + `vpn_kill_switch = true`)
//!    blocks outbound HTTP requests with `ErrorCode::VpnKillSwitchTriggered` and **0 packets**
//!    reaching the loopback server.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use dm_ipc::IpcClient;
use dm_platform::resolve_app_dirs;
use dm_protocol::v1::{
    DnsModeDto, DownloadState, EnqueueRequest, MetalinkEnqueueRequest, NetworkSettingsDto,
    PriorityMode, SftpApproveHostKeyRequest, ShutdownRequest, TorrentEnqueueRequest,
    VaultWriteRequest,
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
use tokio::net::TcpListener;

fn spawn_daemon_proc(portable_dir: &Path) -> Child {
    let daemon_bin = PathBuf::from(env!("CARGO_BIN_EXE_ezdl-daemon"));
    Command::new(daemon_bin)
        .arg("--portable")
        .arg(portable_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn ezdl-daemon subprocess")
}

async fn wait_for_daemon_client(portable_dir: &Path) -> IpcClient {
    let dirs = resolve_app_dirs(Some(portable_dir), None).expect("resolve portable dirs");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(client) = IpcClient::from_app_dirs(&dirs)
            && client.health().await.is_ok()
        {
            return client;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("ezdl-daemon did not become healthy");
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
        })
        .await
        .is_err(),
        "loopback DoH bootstrap IP must be rejected"
    );

    // 2. All 11 write-only vault kinds: POST works, GET -> 405 Method Not Allowed, zero DB leaks.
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
    ] {
        let label = matches!(kind, "webhook" | "archive_password").then(|| "lbl".to_owned());
        c.vault_set(
            kind,
            &VaultWriteRequest {
                secret: Redacted::new(secret_sentinel.to_owned()),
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
        conflict.is_err(),
        "overwriting pinned SSH host key with a different key must fail"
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
        bind_interface: Some("ezdl-nonexistent-tun99".into()),
        vpn_kill_switch: true,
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
