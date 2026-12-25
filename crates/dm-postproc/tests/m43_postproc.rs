use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dm_net::{SecureHttpTransport, TransportConfig};
use dm_postproc::archive::ExtractRequest;
use dm_postproc::archive::rar::extract_rar_with_sidecar;
use dm_postproc::av::{AvConfig, AvEngine, AvProcessRunner, AvVerdict, scan_file_with_runner};
use dm_postproc::checksum::{MAX_CHECKSUM_BYTES, parse_checksum_document};
use dm_postproc::hooks::{HookContext, build_hook_args};
use dm_postproc::media::manifest::{DrmVerdict, ManifestKind, inspect_manifest};
use dm_postproc::media::runner::{YtDlpOptions, build_ytdlp_args};
use dm_postproc::postproc::{PowerActionState, SessionPowerAction};
use dm_postproc::sidecars::{
    SidecarKind, SidecarManager, SidecarOrigin, SidecarVariant, VerifiedSidecar,
};
use dm_postproc::vault::{MemoryVault, SecretKind, SecretVault};
use dm_postproc::webhooks::{
    WebhookConfig, WebhookEventPayload, WebhookResult, WebhookTemplate, render_webhook_body,
    send_webhook,
};
use dm_protocol::Redacted;
use dm_protocol::v1::ChecksumAlgo;
use proptest::prelude::*;
use tokio_util::sync::CancellationToken;

#[test]
fn part_a_hls_session_key_fairplay_classified_drm_unsupported() {
    let m3u8 = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-SESSION-KEY:METHOD=SAMPLE-AES,URI=\"skd://fairplay.example/key\",KEYFORMAT=\"com.apple.streamingkeydelivery\"
#EXT-X-STREAM-INF:BANDWIDTH=4000000,RESOLUTION=1920x1080
high.m3u8
";
    let res = inspect_manifest(m3u8.as_bytes(), Some("https://cdn.example/master.m3u8"))
        .expect("parse master playlist");
    assert_eq!(res.kind, ManifestKind::Hls);
    assert!(
        matches!(res.drm, DrmVerdict::DrmUnsupported { ref systems } if systems.contains(&"FairPlay".to_owned()))
    );
}

#[tokio::test]
async fn part_a_install_managed_sidecar_rejects_plaintext_http() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let mgr = SidecarManager::new(tmp.path());
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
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
        .expect_err("plaintext http binary_url must fail");
    assert!(err.to_string().contains("https://"), "got: {err}");

    let err2 = mgr
        .install_managed_sidecar(
            &transport,
            SidecarKind::YtDlp,
            SidecarVariant::Upstream,
            true,
            "https://example.com/yt-dlp",
            "http://example.com/SHA2-256SUMS",
            "yt-dlp",
            false,
            None,
            CancellationToken::new(),
        )
        .await
        .expect_err("plaintext http checksums_url must fail");
    assert!(err2.to_string().contains("https://"), "got: {err2}");
}

#[test]
fn part_a_rar_multivolume_fails_fast_when_incomplete() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let part1 = tmp.path().join("archive.part1.rar");
    std::fs::write(&part1, b"fake").expect("write part1");
    let fake_exe = tmp.path().join("unrar");
    std::fs::write(&fake_exe, b"").expect("write exe");
    let verified = VerifiedSidecar {
        kind: SidecarKind::Unrar,
        exe_path: fake_exe,
        sha256_hex: "0".repeat(64),
        variant: SidecarVariant::Upstream,
        origin: SidecarOrigin::UserApprovedPath,
    };
    let req = ExtractRequest::new(&part1, tmp.path().join("out"));
    let err = extract_rar_with_sidecar(&verified, &req).expect_err("incomplete .part1.rar");
    assert!(
        matches!(
            err,
            dm_postproc::archive::ArchiveError::IncompleteMultiVolume { .. }
        ),
        "unexpected error: {err:?}"
    );
}

#[test]
fn part_a_ytdlp_rejects_bad_optional_flags() {
    let base = || YtDlpOptions {
        url: "https://example.com/video".to_owned(),
        output_template: PathBuf::from("out.mp4"),
        format_selector: None,
        allow_playlist: false,
        sponsorblock_remove: None,
        embed_subtitles: false,
        embed_chapters: false,
        embed_thumbnail: false,
        verified_ffmpeg: None,
        js_runtime: None,
        cookies_file: None,
        proxy: None,
    };
    for bad in [
        "--exec=calc",
        "-f",
        "best\n--exec",
        "best\0bad",
        &"a".repeat(257),
    ] {
        let mut o = base();
        o.format_selector = Some(bad.to_owned());
        assert!(build_ytdlp_args(&o).is_err(), "expected reject for {bad:?}");

        let mut o2 = base();
        o2.sponsorblock_remove = Some(bad.to_owned());
        assert!(
            build_ytdlp_args(&o2).is_err(),
            "expected reject for sb={bad:?}"
        );
    }
    let mut ok_opt = base();
    ok_opt.format_selector = Some("bestvideo+bestaudio/best".to_owned());
    assert!(build_ytdlp_args(&ok_opt).is_ok());
}

#[test]
fn checksum_parser_supports_gnu_bsd_bare_and_caps_size() {
    let sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let sha512 = "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e";

    assert_eq!(
        parse_checksum_document(sha256.as_bytes(), "any.bin").expect("sha256 bare"),
        Some((ChecksumAlgo::Sha256, sha256.to_owned()))
    );
    assert_eq!(
        parse_checksum_document(sha512.as_bytes(), "any.bin").expect("sha512 bare"),
        Some((ChecksumAlgo::Sha512, sha512.to_owned()))
    );

    let gnu = format!("{sha256}  other.iso\n{sha512} *./dir/ubuntu.iso\n");
    assert_eq!(
        parse_checksum_document(gnu.as_bytes(), "ubuntu.iso").expect("gnu sums"),
        Some((ChecksumAlgo::Sha512, sha512.to_owned()))
    );

    let bsd = format!("SHA256 (ubuntu.iso) = {}\n", sha256.to_ascii_uppercase());
    assert_eq!(
        parse_checksum_document(bsd.as_bytes(), "ubuntu.iso").expect("bsd sums"),
        Some((ChecksumAlgo::Sha256, sha256.to_owned()))
    );

    let huge = vec![b'a'; MAX_CHECKSUM_BYTES + 1];
    assert!(parse_checksum_document(&huge, "ubuntu.iso").is_err());
}

proptest! {
    #[test]
    fn checksum_parser_never_panics(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let _ = parse_checksum_document(&data, "file.tar.xz");
    }
}

struct MockAvRunner {
    exit_code: Option<i32>,
    detail: String,
}

impl AvProcessRunner for MockAvRunner {
    fn run<'a>(
        &'a self,
        _exe: &'a Path,
        args: &'a [OsString],
        _timeout: Duration,
        _cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<dm_postproc::av::AvCommandOutput, String>>
                + Send
                + 'a,
        >,
    > {
        let has_target = args.iter().any(|a| a.to_string_lossy().contains("echo"));
        assert!(
            has_target,
            "expected metacharacter filename passed verbatim in argv"
        );
        let out = dm_postproc::av::AvCommandOutput {
            exit_code: self.exit_code,
            detail: self.detail.clone(),
        };
        Box::pin(async move { Ok(out) })
    }
}

#[tokio::test]
async fn av_exit_codes_defender_and_clamav_honest_verdicts() {
    let tmp = tempfile::tempdir().expect("tempdir");
    // Avoid Windows-invalid chars (`;`, `$(` are valid on Windows!).
    let target = tmp.path().join("$(id); echo.bin");
    std::fs::write(&target, b"hello").expect("write target");
    let exe = tmp.path().join("scanner.exe");
    std::fs::write(&exe, b"").expect("write exe");

    let cfg_def = AvConfig {
        enabled: true,
        engine: AvEngine::Defender,
        executable: Some(exe.clone()),
    };
    assert_eq!(
        scan_file_with_runner(
            &cfg_def,
            &target,
            &MockAvRunner {
                exit_code: Some(0),
                detail: String::new(),
            },
            CancellationToken::new(),
        )
        .await,
        AvVerdict::Clean
    );
    assert!(matches!(
        scan_file_with_runner(
            &cfg_def,
            &target,
            &MockAvRunner {
                exit_code: Some(2),
                detail: "Threat or warning".to_owned(),
            },
            CancellationToken::new(),
        )
        .await,
        AvVerdict::WarningOrThreat { .. }
    ));

    let cfg_clam = AvConfig {
        enabled: true,
        engine: AvEngine::ClamAv,
        executable: Some(exe),
    };
    assert!(matches!(
        scan_file_with_runner(
            &cfg_clam,
            &target,
            &MockAvRunner {
                exit_code: Some(1),
                detail: "Eicar-Test-Signature FOUND".to_owned(),
            },
            CancellationToken::new(),
        )
        .await,
        AvVerdict::ThreatDetected { .. }
    ));
    assert!(matches!(
        scan_file_with_runner(
            &cfg_clam,
            &target,
            &MockAvRunner {
                exit_code: Some(2),
                detail: "read error".to_owned(),
            },
            CancellationToken::new(),
        )
        .await,
        AvVerdict::Error { .. }
    ));
}

#[test]
fn hooks_substitute_metacharacters_as_discrete_argv() {
    let ctx = HookContext {
        file: Path::new("/tmp/$(touch pwn); echo hi & calc.bin"),
        dir: Path::new("/tmp"),
        filename: "$(touch pwn); echo hi & calc.bin",
        sha256: Some("abc"),
        blake3: Some("def"),
    };
    let args = build_hook_args(
        &[
            "--file".to_owned(),
            "{file}".to_owned(),
            "{filename}".to_owned(),
            "{sha256}".to_owned(),
            "{blake3}".to_owned(),
        ],
        &ctx,
    )
    .expect("build args");
    assert_eq!(args.len(), 5);
    assert_eq!(args[1], "/tmp/$(touch pwn); echo hi & calc.bin");
    assert_eq!(args[2], "$(touch pwn); echo hi & calc.bin");
    assert_eq!(args[3], "abc");
    assert_eq!(args[4], "def");
}

#[tokio::test]
async fn webhook_blocks_loopback_by_default_and_renders_all_templates() {
    let vault = MemoryVault::new();
    vault
        .set(
            &SecretKind::WebhookSecret("local".to_owned()),
            &Redacted::new("http://127.0.0.1:9999/hook".to_owned()),
        )
        .expect("set secret");
    let cfg = WebhookConfig {
        name: "local".to_owned(),
        enabled: true,
        template: WebhookTemplate::GenericJson,
        bearer_secret_label: None,
        telegram_chat_id: None,
    };
    let evt = WebhookEventPayload {
        download_id: "01J".to_owned(),
        filename: "file.iso".to_owned(),
        total_bytes: Some(42),
        sha256: None,
        blake3: None,
        postproc_status: "ok".to_owned(),
    };
    for tpl in [
        WebhookTemplate::Discord,
        WebhookTemplate::Telegram,
        WebhookTemplate::Ntfy,
        WebhookTemplate::GenericJson,
    ] {
        let mut c = cfg.clone();
        c.template = tpl;
        let body = render_webhook_body(&c, &evt).expect("render");
        assert!(body.contains("file.iso"));
    }

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let res = send_webhook(
        &transport,
        &vault,
        &cfg,
        &evt,
        false,
        CancellationToken::new(),
    )
    .await;
    assert!(
        matches!(res, WebhookResult::Failed { ref detail } if detail.to_ascii_lowercase().contains("ssrf")),
        "expected SSRF block, got: {res:?}"
    );
}

#[test]
fn power_action_state_is_session_only_and_resets_on_take() {
    let state = PowerActionState::new();
    assert_eq!(state.get(), SessionPowerAction::None);
    state.set(SessionPowerAction::Sleep);
    assert_eq!(state.get(), SessionPowerAction::Sleep);
    assert_eq!(state.take_if_armed(), Some(SessionPowerAction::Sleep));
    assert_eq!(state.get(), SessionPowerAction::None);
    assert_eq!(state.take_if_armed(), None);
}

#[test]
fn part_a_webhook_error_scrubs_discord_and_telegram_tokens() {
    use dm_core::error::NetError;
    use dm_postproc::webhooks::sanitize_webhook_error;

    let discord_url = "https://discord.com/api/webhooks/123456789/SUPER_SECRET_DISCORD_TOKEN_XYZ";
    let err = NetError::Transport(format!("connection reset posting to {discord_url}"));
    let msg = sanitize_webhook_error(discord_url, &err);
    assert!(
        !msg.contains("SUPER_SECRET_DISCORD_TOKEN_XYZ"),
        "got: {msg}"
    );
    assert!(!msg.contains("123456789"), "got: {msg}");

    let tg_url = "https://api.telegram.org/bot998877:AAHSECRETTOKEN/sendMessage?secret=MYQPARAM";
    let err2 = NetError::Transport(format!("failed url {tg_url}"));
    let msg2 = sanitize_webhook_error(tg_url, &err2);
    assert!(!msg2.contains("AAHSECRETTOKEN"), "got: {msg2}");
    assert!(!msg2.contains("MYQPARAM"), "got: {msg2}");
}

async fn spawn_simple_http_mock<F>(handler: F) -> (std::net::SocketAddr, CancellationToken)
where
    F: Fn(&str) -> (u16, String) + Send + Sync + 'static,
{
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let stop = CancellationToken::new();
    let stop_c = stop.clone();
    let handler = std::sync::Arc::new(handler);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = stop_c.cancelled() => break,
                res = listener.accept() => {
                    let Ok((mut stream, _)) = res else { break; };
                    let h = std::sync::Arc::clone(&handler);
                    tokio::spawn(async move {
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let (status, body) = h(path);
                        let reason = if status == 200 { "OK" } else { "Not Found" };
                        let resp = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    });
                }
            }
        }
    });
    (addr, stop)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn part_a_postproc_computes_missing_sha256_sha512_vt_and_safe_archive_delete() {
    use dm_postproc::postproc::{CompletedDownloadCtx, PostProcSettings, PostProcessor};
    use dm_postproc::virustotal::VtLookupResult;
    use sha2::{Digest as _, Sha256, Sha512};
    use std::io::Write as _;
    use std::sync::Arc;

    let tmp = tempfile::tempdir().expect("tempdir");
    let zip_path = tmp.path().join("bundle.zip");
    {
        let f = std::fs::File::create(&zip_path).expect("create zip");
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file("hello.txt", zip::write::SimpleFileOptions::default())
            .expect("start file");
        zw.write_all(b"hello world").expect("write");
        zw.finish().expect("finish zip");
    }
    let raw = std::fs::read(&zip_path).expect("read zip");
    let to_hex = |bytes: &[u8]| -> String {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    };
    let sha256_hex = to_hex(&Sha256::digest(&raw));
    let sha512_hex = to_hex(&Sha512::digest(&raw));
    let bad_sha256 = "0".repeat(64);
    let bad_sha512 = "f".repeat(128);

    let sha256_ok = sha256_hex.clone();
    let sha512_ok = sha512_hex.clone();
    let (addr, stop) = spawn_simple_http_mock(move |path| match path {
        "/match.zip.sha256" => (200, format!("{sha256_ok}  match.zip\n")),
        "/bad.zip.sha256" => (200, format!("{bad_sha256}  bad.zip\n")),
        "/match512.zip.sha512" => (200, format!("{sha512_ok}  match512.zip\n")),
        "/bad512.zip.sha512" => (200, format!("{bad_sha512}  bad512.zip\n")),
        p if p.starts_with("/vt/files/") => (
            200,
            r#"{"data":{"attributes":{"last_analysis_stats":{"malicious":0,"suspicious":0,"undetected":10,"harmless":2}}}}"#.to_owned(),
        ),
        _ => (404, String::new()),
    })
    .await;

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let vault = Arc::new(MemoryVault::new());
    vault
        .set(
            &SecretKind::VirusTotalApiKey,
            &Redacted::new("test-vt-key".to_owned()),
        )
        .expect("set vt key");
    let sidecars = SidecarManager::new(tmp.path().join("sidecars"));
    let sibling = dm_postproc::checksum::SiblingAccess {
        transport: transport.clone(),
        proxy: None,
        allow_private_network: true,
    };
    let pp = PostProcessor::new(transport, vault, sidecars);

    // 1. Mismatch SHA-256 blocks delete_archive_after_extract even with ctx.sha256_hex = None!
    let bad_zip = tmp.path().join("bad.zip");
    std::fs::copy(&zip_path, &bad_zip).expect("copy bad zip");
    let settings = PostProcSettings {
        sibling_checksum_autofetch: true,
        auto_extract: true,
        delete_archive_after_extract: true,
        virustotal_enabled: true,
        ..Default::default()
    };
    let rep_bad = pp
        .run(
            &settings,
            &CompletedDownloadCtx {
                download_id: "1".to_owned(),
                final_url: format!("http://{addr}/bad.zip"),
                file_path: bad_zip.clone(),
                filename: "bad.zip".to_owned(),
                total_bytes: Some(raw.len() as u64),
                sha256_hex: None,
                blake3_hex: None,
                archive_password: None,
                saved_passwords: Vec::new(),
                sibling: sibling.clone(),
                allow_private_for_test: true,
                vt_base_url_override_for_test: Some(format!("http://{addr}/vt")),
            },
            CancellationToken::new(),
        )
        .await;
    assert_eq!(rep_bad.sibling_checksum_verified, Some(false));
    assert_eq!(rep_bad.status, "blocked");
    assert_eq!(rep_bad.blocked_by.as_deref(), Some("checksum"));
    assert!(rep_bad.extracted_to.is_none());
    assert!(!tmp.path().join("hello.txt").exists());
    assert!(
        bad_zip.exists(),
        "failed checksum MUST block archive deletion"
    );
    assert!(
        matches!(rep_bad.vt_result, Some(VtLookupResult::Found { ref sha256, .. }) if sha256 == &sha256_hex),
        "VT must auto-hash missing sha256"
    );

    // 2. Match SHA-512 verifies even with ctx.sha256_hex = None and deletes archive after extract.
    let ok512_zip = tmp.path().join("match512.zip");
    std::fs::copy(&zip_path, &ok512_zip).expect("copy ok512 zip");
    let rep_ok512 = pp
        .run(
            &PostProcSettings {
                sibling_checksum_autofetch: true,
                auto_extract: true,
                delete_archive_after_extract: true,
                ..Default::default()
            },
            &CompletedDownloadCtx {
                download_id: "2".to_owned(),
                final_url: format!("http://{addr}/match512.zip"),
                file_path: ok512_zip.clone(),
                filename: "match512.zip".to_owned(),
                total_bytes: Some(raw.len() as u64),
                sha256_hex: None,
                blake3_hex: None,
                archive_password: None,
                saved_passwords: Vec::new(),
                sibling: sibling.clone(),
                allow_private_for_test: true,
                vt_base_url_override_for_test: None,
            },
            CancellationToken::new(),
        )
        .await;
    assert_eq!(rep_ok512.sibling_checksum_verified, Some(true));
    assert!(
        !ok512_zip.exists(),
        "verified archive should delete after extract"
    );

    // 3. Mismatch SHA-512 flags warning.
    let bad512_zip = tmp.path().join("bad512.zip");
    std::fs::copy(&zip_path, &bad512_zip).expect("copy bad512 zip");
    let rep_bad512 = pp
        .run(
            &PostProcSettings {
                sibling_checksum_autofetch: true,
                ..Default::default()
            },
            &CompletedDownloadCtx {
                download_id: "3".to_owned(),
                final_url: format!("http://{addr}/bad512.zip"),
                file_path: bad512_zip.clone(),
                filename: "bad512.zip".to_owned(),
                total_bytes: Some(raw.len() as u64),
                sha256_hex: None,
                blake3_hex: None,
                archive_password: None,
                saved_passwords: Vec::new(),
                sibling: sibling.clone(),
                allow_private_for_test: true,
                vt_base_url_override_for_test: None,
            },
            CancellationToken::new(),
        )
        .await;
    assert_eq!(rep_bad512.sibling_checksum_verified, Some(false));

    // 4. Match SHA-256 verifies with ctx.sha256_hex = None.
    let ok256_zip = tmp.path().join("match.zip");
    std::fs::copy(&zip_path, &ok256_zip).expect("copy ok256 zip");
    let rep_ok256 = pp
        .run(
            &PostProcSettings {
                sibling_checksum_autofetch: true,
                ..Default::default()
            },
            &CompletedDownloadCtx {
                download_id: "4".to_owned(),
                final_url: format!("http://{addr}/match.zip"),
                file_path: ok256_zip.clone(),
                filename: "match.zip".to_owned(),
                total_bytes: Some(raw.len() as u64),
                sha256_hex: None,
                blake3_hex: None,
                archive_password: None,
                saved_passwords: Vec::new(),
                sibling: sibling.clone(),
                allow_private_for_test: true,
                vt_base_url_override_for_test: None,
            },
            CancellationToken::new(),
        )
        .await;
    assert_eq!(rep_ok256.sibling_checksum_verified, Some(true));

    // 5. No sibling checksum present + delete_archive_after_extract deletes cleanly.
    let nosums_zip = tmp.path().join("nosums.zip");
    std::fs::copy(&zip_path, &nosums_zip).expect("copy nosums zip");
    let rep_nosums = pp
        .run(
            &PostProcSettings {
                sibling_checksum_autofetch: true,
                auto_extract: true,
                delete_archive_after_extract: true,
                ..Default::default()
            },
            &CompletedDownloadCtx {
                download_id: "5".to_owned(),
                final_url: format!("http://{addr}/nosums.zip"),
                file_path: nosums_zip.clone(),
                filename: "nosums.zip".to_owned(),
                total_bytes: Some(raw.len() as u64),
                sha256_hex: None,
                blake3_hex: None,
                archive_password: None,
                saved_passwords: Vec::new(),
                sibling: sibling.clone(),
                allow_private_for_test: true,
                vt_base_url_override_for_test: None,
            },
            CancellationToken::new(),
        )
        .await;
    assert!(rep_nosums.sibling_checksum_hex.is_none());
    assert!(
        !nosums_zip.exists(),
        "archive with no external checksum deletes cleanly after extract"
    );

    stop.cancel();
}
