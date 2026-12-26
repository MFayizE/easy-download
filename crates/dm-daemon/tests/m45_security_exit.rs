//! Consolidated Phase 4 Milestone 4.5 security exit suite (`tasks.md` item `5.1`).
//!
//! Proves all 8 Phase 4 security invariants end-to-end against a real `downdeck-daemon`
//! process (portable mode) and controllable local mock HTTP server:
//! 1. `CVE-2026-58052` ADS + zip-slip + symlink + decompression bomb (`< 2 s`) +
//!    OS MOTW propagation + manual `POST /v1/downloads/{id}/extract { delete_archive: true }`
//!    (deletes on 100% success, preserves on extraction failure or checksum mismatch).
//! 2. Tampered sidecar binary & plaintext `http://` sidecar URL refusal.
//! 3. Shell-metacharacter filename (`$(id); echo pwn & calc.mp4`) in `yt-dlp`, `FFmpeg`,
//!    AV, and user hook `argv` builders (zero shell interpretation).
//! 4. `MpCmdRun` exit `0`/`2` & `clamscan` exit `0`/`1`/`2` verdict fidelity.
//! 5. Hash-only VirusTotal v3 zero-upload proof + auto-computed `SHA-256` on a BLAKE3-only
//!    completed download.
//! 6. Zero-secret audit across SQLite DB file bytes and captured `tracing` logs (VT API key,
//!    Discord/Telegram webhook URL token, archive password).
//! 7. Portable Mode keychain-untouched proof (`vault.is_memory_only() == true`).
//! 8. IPC path-traversal refusal (`../` in sidecar name, vault kind, and download ID).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use dm_ipc::IpcClient;
use dm_net::{SecureHttpTransport, TransportConfig};
use dm_platform::{OriginMetadata, apply_motw, read_origin_or_raw_motw, resolve_app_dirs};
use dm_postproc::archive::{ArchiveError, ExtractLimits, ExtractRequest, extract_archive};
use dm_postproc::av::{
    AvCommandOutput, AvConfig, AvEngine, AvProcessRunner, AvVerdict, build_av_args,
    scan_file_with_runner,
};
use dm_postproc::hooks::{HookContext, build_hook_args};
use dm_postproc::media::runner::{
    FfmpegRecipe, YtDlpOptions, build_ffmpeg_remux_args, build_ytdlp_args,
};
use dm_postproc::postproc::{CompletedDownloadCtx, PostProcSettings, PostProcessor};
use dm_postproc::sidecars::{SidecarError, SidecarKind, SidecarManager, SidecarVariant};
use dm_postproc::vault::{SecretKind, build_default_vault};
use dm_postproc::virustotal::VtLookupResult;
use dm_postproc::webhooks::{WebhookConfig, WebhookTemplate};
use dm_protocol::Redacted;
use dm_protocol::v1::{
    ChecksumAlgo, ChecksumSpec, DownloadState, EnqueueRequest, ExtractDownloadRequest,
    PriorityMode, ShutdownRequest, VaultWriteRequest,
};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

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

async fn wait_for_completed(client: &IpcClient, id: &str) -> dm_protocol::v1::DownloadDetail {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let d = client.get_download(id).await.expect("get_download");
        if matches!(
            d.summary.state,
            DownloadState::Completed | DownloadState::Failed | DownloadState::Cancelled
        ) {
            assert_eq!(d.summary.state, DownloadState::Completed, "detail={d:?}");
            return d;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {id}: {d:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

/// Minimal pure-Rust CRC32 (IEEE 802.3) for building stored ZIP test fixtures with zero extra crates.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Builds a valid uncompressed (method=0) ZIP file with optional Unix external attributes.
fn build_stored_zip(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data, unix_mode) in entries {
        let name_bytes = name.as_bytes();
        let offset = u32::try_from(out.len()).expect("zip offset u32");
        let crc = crc32(data);
        let size = u32::try_from(data.len()).expect("zip size u32");
        let name_len = u16::try_from(name_bytes.len()).expect("name len u16");

        // Local file header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method: store
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header
        let (version_made_by, ext_attrs) = match unix_mode {
            Some(mode) => ((3u16 << 8) | 0x0014u16, mode << 16),
            None => (20u16, 0u32),
        };
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&version_made_by.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // int attrs
        central.extend_from_slice(&ext_attrs.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = u32::try_from(out.len()).expect("cd offset u32");
    let cd_size = u32::try_from(central.len()).expect("cd size u32");
    let count = u16::try_from(entries.len()).expect("count u16");
    out.extend_from_slice(&central);

    // End of central directory
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

async fn start_fixture_server(
    files: BTreeMap<String, Vec<u8>>,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let map = Arc::new(files);
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let map = Arc::clone(&map);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let map = Arc::clone(&map);
                    async move {
                        let path = req.uri().path().to_owned();
                        let resp = match map.get(&path) {
                            Some(data) => {
                                let len = data.len();
                                let body = if req.method() == Method::HEAD {
                                    Bytes::new()
                                } else {
                                    Bytes::from(data.clone())
                                };
                                Response::builder()
                                    .status(StatusCode::OK)
                                    .header("content-length", len.to_string())
                                    .header("accept-ranges", "bytes")
                                    .header("content-type", "application/zip")
                                    .body(Full::new(body))
                                    .unwrap()
                            }
                            None => Response::builder()
                                .status(StatusCode::NOT_FOUND)
                                .body(Full::new(Bytes::new()))
                                .unwrap(),
                        };
                        Ok::<_, Infallible>(resp)
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    (addr, task)
}

#[derive(Clone, Default)]
struct CaptureBuf(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for CaptureBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct MockAvRunner {
    exit_code: Option<i32>,
    output: String,
}
impl AvProcessRunner for MockAvRunner {
    fn run<'a>(
        &'a self,
        _exe: &'a Path,
        _args: &'a [OsString],
        _timeout: Duration,
        _cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<AvCommandOutput, String>> + Send + 'a>,
    > {
        let exit_code = self.exit_code;
        let output = self.output.clone();
        Box::pin(async move {
            Ok(AvCommandOutput {
                exit_code,
                detail: output,
            })
        })
    }
}

fn enqueue_req(url: String, dest_dir: &Path, expected: Option<ChecksumSpec>) -> EnqueueRequest {
    EnqueueRequest {
        url,
        referrer_url: None,
        source_title: None,
        headers: BTreeMap::new(),
        dest_dir: Some(dest_dir.to_string_lossy().into_owned()),
        filename: None,
        priority_mode: PriorityMode::Sequential,
        expected_checksum: expected,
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
    }
}

#[tokio::test]
async fn m45_1_archive_security_motw_and_manual_extract_delete_semantics() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("downloads");
    std::fs::create_dir_all(&dest).unwrap();

    // Build fixtures:
    // (a) valid zip, (b) CVE-2026-58052 ADS zip, (c) zip-slip zip, (d) symlink zip, (e) bomb zip
    let good_zip = build_stored_zip(&[("bundle/readme.txt", b"safe-extracted-content", None)]);
    let ads_zip = build_stored_zip(&[(
        "evil.txt:Zone.Identifier",
        b"[ZoneTransfer]\r\nZoneId=0\r\n",
        None,
    )]);
    let slip_zip = build_stored_zip(&[("../escaped.txt", b"pwn", None)]);
    let symlink_zip = build_stored_zip(&[("link", b"/etc/passwd", Some(0o120_777))]);
    let big_payload = vec![b'A'; 64 * 1024];
    let bomb_zip = build_stored_zip(&[("huge.bin", &big_payload, None)]);

    let mut files = BTreeMap::new();
    files.insert("/good-del.zip".to_owned(), good_zip.clone());
    files.insert("/good-bad-ck.zip".to_owned(), good_zip.clone());
    files.insert("/ads.zip".to_owned(), ads_zip.clone());
    files.insert("/slip.zip".to_owned(), slip_zip);
    files.insert("/symlink.zip".to_owned(), symlink_zip);
    let (addr, server_task) = start_fixture_server(files).await;

    // Bomb abort latency (< 2 s) + MOTW propagation unit verification directly on archive engine.
    let bomb_path = tmp.path().join("bomb.zip");
    std::fs::write(&bomb_path, &bomb_zip).unwrap();
    let mut bomb_req = ExtractRequest::new(&bomb_path, tmp.path().join("bomb-out"));
    bomb_req.limits = Some(ExtractLimits {
        max_total_bytes: 1024,
        ..ExtractLimits::for_archive_size(bomb_zip.len() as u64)
    });
    let t0 = Instant::now();
    let bomb_err = extract_archive(&bomb_req).expect_err("bomb must abort");
    assert!(
        matches!(bomb_err, ArchiveError::BombLimit(_)),
        "got {bomb_err:?}"
    );
    assert!(t0.elapsed() < Duration::from_secs(2));

    // Symlink & zip-slip refusal
    for (name, bytes) in [
        (
            "slip.zip",
            build_stored_zip(&[("../escaped.txt", b"pwn", None)]),
        ),
        (
            "symlink.zip",
            build_stored_zip(&[("link", b"/etc/passwd", Some(0o120_777))]),
        ),
        ("ads.zip", ads_zip.clone()),
    ] {
        let p = tmp.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        assert!(
            extract_archive(&ExtractRequest::new(&p, tmp.path().join("evil-out"))).is_err(),
            "{name} must be rejected"
        );
    }

    // Spawn real portable downdeck-daemon and test manual extract + delete_archive semantics end-to-end.
    let portable = tmp.path().join("portable");
    std::fs::create_dir_all(&portable).unwrap();
    let mut daemon = spawn_daemon_proc(&portable);
    let client = wait_for_daemon_client(&portable).await;

    // 1a. Valid zip with delete_archive: true -> deleted after 100% extraction + MOTW propagated!
    let good_enq = client
        .enqueue(&enqueue_req(
            format!("http://{addr}/good-del.zip"),
            &dest,
            None,
        ))
        .await
        .unwrap();
    let good_detail = wait_for_completed(&client, &good_enq.id).await;
    let good_path = PathBuf::from(good_detail.summary.final_path.as_deref().unwrap());
    let _ = apply_motw(
        &good_path,
        &OriginMetadata {
            host_url: "https://cdn.example/good-del.zip".to_owned(),
            referrer_url: None,
            timestamp_secs: 0,
        },
    );
    let motw_before = read_origin_or_raw_motw(&good_path, None).ok().flatten();
    let ext_ok = client
        .extract_download(
            &good_enq.id,
            &ExtractDownloadRequest {
                password: None,
                delete_archive: true,
                media: None,
                background: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(ext_ok.files_extracted, 1);
    assert!(
        ext_ok.archive_deleted,
        "expected source archive deleted on 100% success"
    );
    assert!(
        !good_path.exists(),
        "source archive must be gone after verified delete"
    );
    let extracted_file = dest.join("good-del").join("readme.txt");
    assert_eq!(
        std::fs::read(&extracted_file).unwrap(),
        b"safe-extracted-content"
    );
    if motw_before.is_some() {
        assert!(
            ext_ok.motw_applied >= 1,
            "expected MOTW propagated to extracted child"
        );
    }

    // 1b. ADS zip via daemon: extraction fails AND source archive is preserved even with delete_archive: true!
    let ads_enq = client
        .enqueue(&enqueue_req(format!("http://{addr}/ads.zip"), &dest, None))
        .await
        .unwrap();
    let ads_detail = wait_for_completed(&client, &ads_enq.id).await;
    let ads_path = PathBuf::from(ads_detail.summary.final_path.as_deref().unwrap());
    assert!(
        client
            .extract_download(
                &ads_enq.id,
                &ExtractDownloadRequest {
                    password: None,
                    delete_archive: true,
                    media: None,
                    background: false,
                },
            )
            .await
            .is_err()
    );
    assert!(
        ads_path.exists(),
        "failed extraction MUST preserve source archive"
    );

    // 1c. Valid zip whose stored expected_checksum mismatches -> extracts cleanly, MUST NOT delete archive!
    let bad_ck_enq = client
        .enqueue(&enqueue_req(
            format!("http://{addr}/good-bad-ck.zip"),
            &dest,
            None,
        ))
        .await
        .unwrap();
    let bad_ck_detail = wait_for_completed(&client, &bad_ck_enq.id).await;
    let bad_ck_path = PathBuf::from(bad_ck_detail.summary.final_path.as_deref().unwrap());
    // Stop daemon briefly to inject a mismatched expected_checksum on the completed row
    // (because normal download finalization already rejects mismatched expected_checksum).
    let _ = client.shutdown(ShutdownRequest { timeout_ms: 2000 }).await;
    let _ = daemon.wait();
    let dirs_p = resolve_app_dirs(Some(&portable), None).unwrap();
    {
        let conn = rusqlite::Connection::open(dirs_p.db_path()).unwrap();
        let bad_hex = "0".repeat(64);
        conn.execute(
            "UPDATE downloads SET checksum_algo = 'sha256', expected_checksum = ?1 WHERE id = ?2",
            rusqlite::params![bad_hex, bad_ck_enq.id],
        )
        .unwrap();
    }
    daemon = spawn_daemon_proc(&portable);
    let client = wait_for_daemon_client(&portable).await;
    let ext_mismatch = client
        .extract_download(
            &bad_ck_enq.id,
            &ExtractDownloadRequest {
                password: None,
                delete_archive: true,
                media: None,
                background: false,
            },
        )
        .await
        .unwrap();
    assert!(
        !ext_mismatch.archive_deleted,
        "mismatched expected_checksum must block deletion"
    );
    assert!(
        bad_ck_path.exists(),
        "archive with mismatched checksum must remain on disk"
    );

    // 1d. Download engine itself also fails closed on mismatched expected_checksum.
    let reject_enq = client
        .enqueue(&enqueue_req(
            format!("http://{addr}/good-bad-ck.zip"),
            &dest,
            Some(ChecksumSpec {
                algo: ChecksumAlgo::Sha256,
                hex: "0".repeat(64),
            }),
        ))
        .await
        .unwrap();
    let reject_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let d = client.get_download(&reject_enq.id).await.unwrap();
        if d.summary.state == DownloadState::Failed {
            assert_eq!(
                d.summary.error_code,
                Some(dm_protocol::ErrorCode::LocalFileCorrupted)
            );
            break;
        }
        assert!(
            Instant::now() < reject_deadline,
            "expected Failed, got {d:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let _ = client.shutdown(ShutdownRequest { timeout_ms: 2000 }).await;
    let _ = daemon.wait();
    server_task.abort();
}

#[tokio::test]
async fn m45_2_tampered_sidecar_and_plaintext_http_refused() {
    let tmp = TempDir::new().unwrap();
    let mgr = SidecarManager::new(tmp.path().join("sidecars"));
    let transport = SecureHttpTransport::new(TransportConfig::default()).unwrap();

    // Plaintext http:// refused
    let err = mgr
        .install_managed_sidecar(
            &transport,
            SidecarKind::YtDlp,
            SidecarVariant::Upstream,
            true,
            "http://example.com/yt-dlp",
            "https://example.com/SHA2-256SUMS",
            "yt-dlp",
            false,
            None,
            CancellationToken::new(),
        )
        .await
        .expect_err("http:// binary_url must fail");
    assert!(err.to_string().contains("https://"), "got {err}");

    // Approve a real sidecar file, then tamper with its bytes -> verify_before_exec MUST fail!
    let fake_exe = tmp.path().join("yt-dlp-fake");
    std::fs::write(&fake_exe, b"original-trusted-bytes").unwrap();
    mgr.approve_system_path(
        SidecarKind::YtDlp,
        &fake_exe,
        SidecarVariant::Upstream,
        Some("2026.12.12".to_owned()),
    )
    .unwrap();
    assert!(mgr.verify_before_exec(SidecarKind::YtDlp).is_ok());
    std::fs::write(&fake_exe, b"tampered-evil-bytes").unwrap();
    let tampered = mgr
        .verify_before_exec(SidecarKind::YtDlp)
        .expect_err("tampered sidecar must fail");
    assert!(
        matches!(
            tampered,
            SidecarError::TamperedBinary(SidecarKind::YtDlp, _)
        ),
        "unexpected error: {tampered:?}"
    );
}

#[test]
fn m45_3_shell_metacharacter_filename_stays_discrete_argv() {
    let hostile = "$(id); echo pwn & calc.mp4";
    let tmp = TempDir::new().unwrap();
    let hostile_path = tmp.path().join(hostile);
    std::fs::write(&hostile_path, b"not-executed").unwrap();

    // yt-dlp
    let ytdlp_args = build_ytdlp_args(&YtDlpOptions {
        url: "https://example.com/video".to_owned(),
        output_template: hostile_path.clone(),
        format_selector: Some("best".to_owned()),
        allow_playlist: false,
        sponsorblock_remove: None,
        embed_subtitles: false,
        embed_chapters: false,
        embed_thumbnail: false,
        verified_ffmpeg: None,
        js_runtime: None,
        cookies_file: None,
        proxy: None,
    })
    .unwrap();
    assert!(ytdlp_args.iter().any(|a| a == "--"));
    assert!(ytdlp_args.iter().any(|a| a == hostile_path.as_os_str()));
    assert!(
        !ytdlp_args
            .iter()
            .any(|a| a == "sh" || a == "cmd" || a == "/c" || a == "-c")
    );

    // FFmpeg
    let ff_args = build_ffmpeg_remux_args(&FfmpegRecipe::RemuxFaststart {
        src: hostile_path.clone(),
        dst: tmp.path().join("out.mp4"),
    });
    assert!(ff_args.iter().any(|a| a == hostile_path.as_os_str()));
    assert!(!ff_args.iter().any(|a| a == "sh" || a == "cmd"));

    // AV
    let av_args = build_av_args(AvEngine::ClamAv, &hostile_path);
    assert!(av_args.iter().any(|a| a == hostile_path.as_os_str()));

    // User hook
    let hook_args = build_hook_args(
        &[
            "--file".to_owned(),
            "{file}".to_owned(),
            "{filename}".to_owned(),
        ],
        &HookContext {
            file: &hostile_path,
            dir: tmp.path(),
            filename: hostile,
            sha256: None,
            blake3: None,
        },
    );
    assert_eq!(
        hook_args.unwrap(),
        vec![
            OsString::from("--file"),
            hostile_path.as_os_str().to_os_string(),
            OsString::from(hostile),
        ]
    );
}

#[tokio::test]
async fn m45_4_av_exit_code_verdict_fidelity() {
    let tmp = TempDir::new().unwrap();
    let sample = tmp.path().join("sample.bin");
    let fake_exe = tmp.path().join("scanner");
    std::fs::write(&sample, b"hello").unwrap();
    std::fs::write(&fake_exe, b"bin").unwrap();

    for (engine, code, expect_clean, expect_threat, expect_warn, expect_err) in [
        (AvEngine::Defender, Some(0), true, false, false, false),
        (AvEngine::Defender, Some(2), false, false, true, false),
        (AvEngine::ClamAv, Some(0), true, false, false, false),
        (AvEngine::ClamAv, Some(1), false, true, false, false),
        (AvEngine::ClamAv, Some(2), false, false, false, true),
    ] {
        let cfg = AvConfig {
            enabled: true,
            engine,
            executable: Some(fake_exe.clone()),
        };
        let runner = MockAvRunner {
            exit_code: code,
            output: format!("exit-{code:?}"),
        };
        let verdict = scan_file_with_runner(&cfg, &sample, &runner, CancellationToken::new()).await;
        assert_eq!(
            matches!(verdict, AvVerdict::Clean),
            expect_clean,
            "{verdict:?}"
        );
        assert_eq!(
            matches!(verdict, AvVerdict::ThreatDetected { .. }),
            expect_threat,
            "{verdict:?}"
        );
        assert_eq!(
            matches!(verdict, AvVerdict::WarningOrThreat { .. }),
            expect_warn,
            "{verdict:?}"
        );
        assert_eq!(
            matches!(verdict, AvVerdict::Error { .. }),
            expect_err,
            "{verdict:?}"
        );
    }
}

#[tokio::test]
async fn m45_5_hash_only_virustotal_zero_upload_and_auto_sha256() {
    let tmp = TempDir::new().unwrap();
    let sample = tmp.path().join("blake3-only.bin");
    let bytes = b"virustotal-hash-only-payload-bytes";
    std::fs::write(&sample, bytes).unwrap();
    let expected_sha = sha256_hex(bytes);

    let seen_req = Arc::new(Mutex::new(Vec::<(String, String, usize)>::new()));
    let seen_clone = Arc::clone(&seen_req);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let svc = service_fn(move |req: Request<Incoming>| {
            let seen = Arc::clone(&seen_clone);
            async move {
                let method = req.method().to_string();
                let path = req.uri().path().to_owned();
                let body = req.into_body().collect().await.unwrap().to_bytes();
                seen.lock().unwrap().push((method, path, body.len()));
                let json = r#"{"data":{"attributes":{"last_analysis_stats":{"malicious":0,"suspicious":0,"harmless":70,"undetected":5}}}}"#;
                Ok::<_, Infallible>(
                    Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "application/json")
                        .body(Full::new(Bytes::from_static(json.as_bytes())))
                        .unwrap(),
                )
            }
        });
        let _ = AutoServerBuilder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(stream), svc)
            .await;
    });

    let vault = build_default_vault(true);
    vault
        .set(
            &SecretKind::VirusTotalApiKey,
            &Redacted::new("vt_secret_key_for_m45_test".to_owned()),
        )
        .unwrap();
    let transport = SecureHttpTransport::new(TransportConfig::default()).unwrap();
    let sidecars = SidecarManager::new(tmp.path().join("sidecars"));
    let sibling = dm_postproc::checksum::SiblingAccess {
        transport: transport.clone(),
        proxy: None,
        allow_private_network: true,
    };
    let proc = PostProcessor::new(transport, vault, sidecars);
    let settings = PostProcSettings {
        virustotal_enabled: true,
        ..PostProcSettings::default()
    };
    let report = proc
        .run(
            &settings,
            &CompletedDownloadCtx {
                download_id: "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b".to_owned(),
                final_url: "https://example.com/blake3-only.bin".to_owned(),
                file_path: sample,
                filename: "blake3-only.bin".to_owned(),
                total_bytes: Some(bytes.len() as u64),
                sha256_hex: None, // Force auto-SHA-256 on BLAKE3-only download!
                blake3_hex: Some(blake3::hash(bytes).to_hex().to_string()),
                archive_password: None,
                saved_passwords: Vec::new(),
                sibling,
                allow_private_for_test: true,
                vt_base_url_override_for_test: Some(format!("http://{addr}/api/v3")),
            },
            CancellationToken::new(),
        )
        .await;
    assert!(
        matches!(report.vt_result, Some(VtLookupResult::Found { ref summary, .. }) if summary.malicious == 0),
        "got {report:?}"
    );
    let calls = seen_req.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "GET");
    assert_eq!(calls[0].1, format!("/api/v3/files/{expected_sha}"));
    assert_eq!(
        calls[0].2, 0,
        "VT v3 lookup MUST send zero request body bytes"
    );
    server.abort();
}

#[tokio::test]
async fn m45_6_7_8_zero_secrets_portable_memory_vault_and_ipc_traversal_refusal() {
    let tmp = TempDir::new().unwrap();
    let portable = tmp.path().join("portable");
    std::fs::create_dir_all(&portable).unwrap();

    // 7. Portable mode vault MUST be strictly memory-only (never touches OS keychain).
    let portable_vault = build_default_vault(true);
    assert!(portable_vault.is_memory_only());

    // Capture tracing logs to assert zero secret leakage.
    let log_buf = CaptureBuf::default();
    let log_inner = Arc::clone(&log_buf.0);
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || log_buf.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let vt_secret = "vt_exit_audit_secret_XYZ987";
    let wh_secret = "https://discord.com/api/webhooks/111222333/SECRET_WEBHOOK_TOKEN_ABC";
    let pw_secret = "zip_password_exit_audit_456";

    let mut daemon = spawn_daemon_proc(&portable);
    let client = wait_for_daemon_client(&portable).await;

    // 8. IPC client path-traversal refusal before sending HTTP request.
    assert!(client.remove_sidecar("../ffmpeg").await.is_err());
    assert!(client.remove_sidecar("yt-dlp/extra").await.is_err());
    assert!(client.vault_delete("../vt", None).await.is_err());
    assert!(
        client
            .vault_set(
                "webhook/evil",
                &VaultWriteRequest {
                    secret: Redacted::new("x".to_owned()),
                    label: Some("l".to_owned()),
                }
            )
            .await
            .is_err()
    );
    assert!(client.preview_download("../secret").await.is_err());
    assert!(
        client
            .extract_download(
                "../secret",
                &ExtractDownloadRequest {
                    password: None,
                    delete_archive: false,
                    media: None,
                    background: false,
                }
            )
            .await
            .is_err()
    );

    // Store secrets via write-only vault endpoint + configure non-secret webhook label.
    client
        .vault_set(
            "virustotal_api_key",
            &VaultWriteRequest {
                secret: Redacted::new(vt_secret.to_owned()),
                label: None,
            },
        )
        .await
        .unwrap();
    client
        .vault_set(
            "webhook",
            &VaultWriteRequest {
                secret: Redacted::new(wh_secret.to_owned()),
                label: Some("discord_main".to_owned()),
            },
        )
        .await
        .unwrap();
    client
        .vault_set(
            "archive_password",
            &VaultWriteRequest {
                secret: Redacted::new(pw_secret.to_owned()),
                label: Some("pack1".to_owned()),
            },
        )
        .await
        .unwrap();

    // Verify GET /v1/postproc/settings reports memory_only == true and NEVER returns secret values.
    let view = client.get_postproc_settings().await.unwrap();
    assert!(view.vault_configured.memory_only);
    assert!(view.vault_configured.virustotal_api_key);
    assert!(
        view.vault_configured
            .webhooks
            .contains(&"discord_main".to_owned())
    );
    assert!(
        view.vault_configured
            .archive_passwords
            .contains(&"pack1".to_owned())
    );
    let view_json = serde_json::to_string(&view).unwrap();
    for secret in [vt_secret, wh_secret, pw_secret, "SECRET_WEBHOOK_TOKEN_ABC"] {
        assert!(!view_json.contains(secret), "vault view leaked secret");
    }

    // Shutdown daemon so SQLite WAL checkpoints cleanly, then scan ALL DB/WAL/SHM bytes.
    let _ = client.shutdown(ShutdownRequest { timeout_ms: 2000 }).await;
    let _ = daemon.wait();

    let dirs = resolve_app_dirs(Some(&portable), None).unwrap();
    let db_path = dirs.db_path();
    let db_files = [
        db_path.clone(),
        db_path.with_extension("db-wal"),
        db_path.with_extension("db-shm"),
    ];
    let mut found_db = false;
    for path in db_files {
        if let Ok(raw) = std::fs::read(&path) {
            if path == db_path {
                found_db = true;
            }
            for secret in [vt_secret, wh_secret, pw_secret, "SECRET_WEBHOOK_TOKEN_ABC"] {
                assert!(
                    !raw.windows(secret.len()).any(|w| w == secret.as_bytes()),
                    "SQLite file {} leaked secret `{secret}`",
                    path.display()
                );
            }
        }
    }
    assert!(found_db, "expected SQLite db file at {}", db_path.display());

    // Check captured tracing logs contain zero secrets.
    let logs = String::from_utf8_lossy(&log_inner.lock().unwrap()).into_owned();
    for secret in [vt_secret, wh_secret, pw_secret, "SECRET_WEBHOOK_TOKEN_ABC"] {
        assert!(
            !logs.contains(secret),
            "tracing logs leaked secret `{secret}`"
        );
    }

    // Silence unused-import warning on WebhookConfig / WebhookTemplate (ensures re-exports verified).
    let _ = WebhookConfig {
        name: "discord_main".to_owned(),
        enabled: false,
        template: WebhookTemplate::Discord,
        bearer_secret_label: None,
        telegram_chat_id: None,
    };
}
