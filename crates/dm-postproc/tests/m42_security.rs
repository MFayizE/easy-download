use std::fs;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use dm_net::{SecureHttpTransport, TransportConfig};
use dm_platform::{OriginMetadata, apply_motw, read_origin_or_raw_motw};
use dm_postproc::archive::budget::ExtractLimits;
use dm_postproc::archive::multivolume::ChainedVolumeReader;
use dm_postproc::archive::rar::{audit_staging_tree, build_rar_args};
use dm_postproc::archive::{ArchiveError, ExtractRequest, extract_archive};
use dm_postproc::media::manifest::{
    DrmVerdict, MAX_MANIFEST_BYTES, ManifestError, ManifestKind, inspect_manifest,
};
use dm_postproc::media::runner::{
    FfmpegRecipe, H264, MAX_PROGRESS_LINE_BYTES, RunnerError, YtDlpOptions, YtDlpReport,
    build_ffmpeg_remux_args, build_ytdlp_args, parse_ffmpeg_progress, parse_ytdlp_report,
    read_bounded_line, run_process_tree_with_cancel,
};
use dm_postproc::sidecars::{
    SidecarError, SidecarKind, SidecarManager, SidecarVariant, compute_file_sha256,
    parse_sha256_sum_for_asset,
};
use dm_postproc::vault::{MemoryVault, SecretKind, SecretVault, build_default_vault};
use dm_protocol::Redacted;
use proptest::prelude::*;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[test]
fn portable_vault_is_memory_only_and_redacts_secrets() {
    let vault = build_default_vault(true);
    assert!(
        vault.is_memory_only(),
        "Portable Mode MUST use MemoryVault (OD-4.3)"
    );

    let key = SecretKind::VirusTotalApiKey;
    let secret = Redacted::new("vt-super-secret-key".to_owned());
    assert_eq!(format!("{secret:?}"), "[REDACTED]");
    assert_eq!(format!("{secret}"), "[REDACTED]");

    assert!(!vault.has(&key).expect("has"));
    vault.set(&key, &secret).expect("set");
    assert!(vault.has(&key).expect("has"));
    let got = vault.get(&key).expect("get").expect("present");
    assert_eq!(got.expose_secret(), "vt-super-secret-key");
    assert_eq!(format!("{got:?}"), "[REDACTED]");
    assert!(vault.delete(&key).expect("delete"));
    assert!(!vault.delete(&key).expect("delete again"));
    assert!(!vault.has(&key).expect("has after delete"));

    let mem = MemoryVault::new();
    assert!(
        mem.set(
            &SecretKind::ArchivePassword("bad:label".to_owned()),
            &Redacted::new("pw".to_owned())
        )
        .is_err()
    );
}

#[test]
fn chained_volume_reader_and_multivolume_7z_extract_cleanly() {
    let tmp = TempDir::new().expect("tempdir");

    // Create a valid 7z archive in memory, then split into .7z.001 + .7z.002.
    let mut full_7z = Vec::new();
    {
        let mut writer = sevenz_rust2::ArchiveWriter::new(Cursor::new(&mut full_7z)).expect("7z");
        let entry = sevenz_rust2::ArchiveEntry::new_file("split/hello.txt");
        let payload = b"multi-volume-pure-rust-7z-content".repeat(64);
        writer
            .push_archive_entry(entry, Some(Cursor::new(payload)))
            .expect("push");
        writer.finish().expect("finish");
    }

    let split_at = full_7z.len() / 2;
    let part1 = tmp.path().join("bundle.7z.001");
    let part2 = tmp.path().join("bundle.7z.002");
    fs::write(&part1, &full_7z[..split_at]).expect("part1");
    fs::write(&part2, &full_7z[split_at..]).expect("part2");

    // Direct ChainedVolumeReader read + seek test.
    let mut chained = ChainedVolumeReader::open(&[part1.clone(), part2.clone()]).expect("open");
    assert_eq!(chained.total_len(), full_7z.len() as u64);
    chained
        .seek(SeekFrom::Start(split_at.saturating_sub(4) as u64))
        .expect("seek");
    let mut bridge = [0u8; 8];
    chained.read_exact(&mut bridge).expect("read across seam");
    assert_eq!(&bridge, &full_7z[split_at - 4..split_at + 4]);

    // End-to-end pure-Rust multi-volume extraction via extract_archive.
    let dest = tmp.path().join("mv_out");
    let rep = extract_archive(&ExtractRequest::new(&part1, &dest)).expect("extract mv 7z");
    assert_eq!(rep.files_extracted, 1);
    assert_eq!(rep.unwrapped_root.as_deref(), Some("split"));
    assert_eq!(
        fs::read(dest.join("hello.txt")).expect("read"),
        b"multi-volume-pure-rust-7z-content".repeat(64)
    );
}

#[test]
fn rar_args_are_shell_free_and_audit_staging_tree_defeats_ads_links_and_bombs() {
    let tmp = TempDir::new().expect("tempdir");
    let hostile_name = tmp.path().join("$(id); echo pwn.rar");
    let staging = tmp.path().join("staging");
    fs::create_dir_all(&staging).expect("staging");

    let args_7z =
        build_rar_args(SidecarKind::SevenZip, &hostile_name, &staging, None).expect("7z args");
    assert!(
        args_7z.iter().any(|a| a == "-p-"),
        "must disable stdin password prompt"
    );
    assert!(args_7z.iter().any(|a| a == "--"));
    assert_eq!(args_7z.last().expect("last"), hostile_name.as_os_str());

    let args_unrar = build_rar_args(SidecarKind::Unrar, &hostile_name, &staging, Some("pw"))
        .expect("unrar args");
    // Other users can see the arguments of a program, and without `-p` it reads stdin.
    let shown = |args: &[std::ffi::OsString]| {
        let mut args = args.iter().map(|a| a.to_string_lossy());
        args.any(|a| a.starts_with("-p"))
    };
    assert!(!shown(&args_unrar), "{args_unrar:?}");
    assert!(args_unrar.iter().any(|a| a == "--"));
    let args_7z = build_rar_args(
        SidecarKind::SevenZip,
        &hostile_name,
        &staging,
        Some("gehäim"),
    )
    .expect("7z args");
    assert!(!shown(&args_7z), "{args_7z:?}");

    // Populate clean staged file + verify MOTW propagation.
    let archive_src = tmp.path().join("src.rar");
    fs::write(&archive_src, b"fake-rar-bytes").expect("src");
    apply_motw(
        &archive_src,
        &OriginMetadata {
            host_url: "https://example.com/src.rar".to_owned(),
            referrer_url: None,
            timestamp_secs: 1_797_619_200,
        },
    )
    .expect("apply motw");
    let motw = read_origin_or_raw_motw(&archive_src, None).expect("read motw");

    let ok_file = staging.join("sub/clean.txt");
    fs::create_dir_all(ok_file.parent().expect("parent")).expect("mkdir");
    fs::write(&ok_file, b"hello").expect("write clean");

    let stats = audit_staging_tree(
        &staging,
        14,
        ExtractLimits::for_archive_size(14),
        motw.as_ref(),
    )
    .expect("audit clean staging");
    assert_eq!(stats.files, 1);
    if let Some(expected) = motw.as_ref() {
        assert_eq!(stats.motw_applied, 1);
        assert_eq!(
            read_origin_or_raw_motw(&ok_file, None)
                .expect("read child")
                .as_ref(),
            Some(expected)
        );
    }

    // Reserved Windows filename fails audit.
    let bad_staging = tmp.path().join("bad_reserved");
    fs::create_dir_all(&bad_staging).expect("bad");
    fs::write(bad_staging.join("CON.txt"), b"x").expect("write CON.txt");
    // On Windows CON.txt cannot even be created directly via normal path; skip only if OS refused.
    if bad_staging.join("CON.txt").exists() {
        assert!(
            audit_staging_tree(&bad_staging, 10, ExtractLimits::for_archive_size(10), None)
                .is_err()
        );
    }

    // Bomb cap fails audit cleanly.
    let bomb_staging = tmp.path().join("bomb_staging");
    fs::create_dir_all(&bomb_staging).expect("bomb");
    fs::write(bomb_staging.join("big.bin"), vec![0u8; 4096]).expect("write big");
    let err = audit_staging_tree(
        &bomb_staging,
        10,
        ExtractLimits {
            max_total_bytes: 1024,
            max_file_count: 10,
            max_compression_ratio: 10,
            ratio_grace_bytes: 1024,
            max_nesting_depth: 1,
        },
        None,
    )
    .expect_err("must reject bomb");
    assert!(matches!(err, ArchiveError::BombLimit(_)));

    // Symlink in staging fails audit fail-closed.
    let sym_staging = tmp.path().join("sym_staging");
    fs::create_dir_all(&sym_staging).expect("sym");
    #[cfg(unix)]
    let sr = std::os::unix::fs::symlink(&ok_file, sym_staging.join("link"));
    #[cfg(windows)]
    let sr = std::os::windows::fs::symlink_file(&ok_file, sym_staging.join("link"));
    if sr.is_ok() {
        assert!(matches!(
            audit_staging_tree(&sym_staging, 10, ExtractLimits::for_archive_size(10), None),
            Err(ArchiveError::ForbiddenEntryType(_, _))
        ));
    }
}

async fn spawn_sidecar_mock(
    asset_name: &str,
    bin_body: Vec<u8>,
    sum_override: Option<String>,
) -> String {
    let real_sum = {
        use sha2::{Digest, Sha256};
        use std::fmt::Write as _;
        let mut h = Sha256::new();
        h.update(&bin_body);
        h.finalize().iter().fold(String::new(), |mut acc, b| {
            let _ = write!(acc, "{b:02x}");
            acc
        })
    };
    let sums = format!("{}  {}\n", sum_override.unwrap_or(real_sum), asset_name);

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let bin_arc = std::sync::Arc::new(bin_body);
    let sums_arc = std::sync::Arc::new(sums.into_bytes());
    let bin_path = format!("/{asset_name}");

    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let bin = std::sync::Arc::clone(&bin_arc);
            let sums = std::sync::Arc::clone(&sums_arc);
            let bin_path = bin_path.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let body = if first.contains("/SHA2-256SUMS") {
                    sums.as_slice()
                } else if first.contains(&bin_path) {
                    bin.as_slice()
                } else {
                    let resp =
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = sock.write_all(resp.as_bytes()).await;
                    return;
                };
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.write_all(body).await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn sidecar_manager_enforces_consent_checksum_pinning_and_tamper_detection() {
    let tmp = TempDir::new().expect("tempdir");
    let mgr = SidecarManager::new(tmp.path().join("sidecars"));
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");

    // 1. Refuse install when license_accepted == false.
    let err = mgr
        .install_managed_sidecar(
            &transport,
            SidecarKind::Ffmpeg,
            SidecarVariant::Gpl,
            false,
            "http://127.0.0.1:9/ffmpeg",
            "http://127.0.0.1:9/SHA2-256SUMS",
            "ffmpeg",
            true,
            None,
            CancellationToken::new(),
        )
        .await
        .expect_err("must require license consent");
    assert!(matches!(err, SidecarError::LicenseNotAccepted));

    // 2. Checksum mismatch aborts cleanly without installing.
    let bad_url = spawn_sidecar_mock(
        "yt-dlp-test",
        b"real-binary-bytes".to_vec(),
        Some("0".repeat(64)),
    )
    .await;
    let err = mgr
        .install_managed_sidecar(
            &transport,
            SidecarKind::YtDlp,
            SidecarVariant::Upstream,
            true,
            &format!("{bad_url}/yt-dlp-test"),
            &format!("{bad_url}/SHA2-256SUMS"),
            "yt-dlp-test",
            true,
            Some("2026.12.01".to_owned()),
            CancellationToken::new(),
        )
        .await
        .expect_err("mismatched checksum must fail");
    assert!(matches!(err, SidecarError::ChecksumMismatch { .. }));
    assert!(matches!(
        mgr.verify_before_exec(SidecarKind::YtDlp),
        Err(SidecarError::NotInstalled(SidecarKind::YtDlp))
    ));

    // 3. Valid SHA2-256SUMS install succeeds, pins SHA-256, and detects subsequent tampering.
    let ok_url = spawn_sidecar_mock("yt-dlp-test", b"verified-sidecar-bytes".to_vec(), None).await;
    let verified = mgr
        .install_managed_sidecar(
            &transport,
            SidecarKind::YtDlp,
            SidecarVariant::Upstream,
            true,
            &format!("{ok_url}/yt-dlp-test"),
            &format!("{ok_url}/SHA2-256SUMS"),
            "yt-dlp-test",
            true,
            Some("2026.12.01".to_owned()),
            CancellationToken::new(),
        )
        .await
        .expect("valid install succeeds");
    assert_eq!(
        verified.sha256_hex,
        compute_file_sha256(&verified.exe_path).expect("sha")
    );
    assert!(mgr.verify_before_exec(SidecarKind::YtDlp).is_ok());

    // Tamper 1 byte -> verify_before_exec MUST fail closed!
    fs::write(&verified.exe_path, b"TAMPERED-sidecar-bytes").expect("tamper");
    assert!(matches!(
        mgr.verify_before_exec(SidecarKind::YtDlp),
        Err(SidecarError::TamperedBinary(SidecarKind::YtDlp, _))
    ));

    // Sum parser check
    assert_eq!(
        parse_sha256_sum_for_asset(
            &format!("{} *dir/yt-dlp.exe\n", "a".repeat(64)),
            "yt-dlp.exe"
        ),
        Some("a".repeat(64))
    );

    // Temp/excluded dir suggestions are skipped (anti-PATH-hijack).
    let suggestions = mgr.detect_path_suggestions(&[tmp.path().to_path_buf()]);
    assert!(suggestions.iter().all(|s| !s.path.starts_with(tmp.path())));
}

#[test]
fn ffmpeg_builder() {
    let ff = build_ffmpeg_remux_args(&FfmpegRecipe::RemuxFaststart {
        src: PathBuf::from("in.mkv"),
        dst: PathBuf::from("out.mp4"),
    });
    assert!(ff.iter().any(|a| a == "copy"));
    assert!(ff.iter().any(|a| a == "+faststart"));
    assert!(ff.iter().any(|a| a == "--"));

    let line = |recipe: &FfmpegRecipe| {
        let args = build_ffmpeg_remux_args(recipe);
        let words: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        words.join(" ")
    };
    let to_mp4 = |video, copy_audio| {
        line(&FfmpegRecipe::ConvertMp4H264 {
            src: PathBuf::from("in.webm"),
            dst: PathBuf::from("out.mp4"),
            video,
            copy_audio,
        })
    };
    let copied = to_mp4(H264::Copy, true);
    assert!(copied.contains("-protocol_whitelist file -format_whitelist mov,"));
    assert!(copied.contains(",asf -i in.webm -c:v copy -c:a copy -movflags"));
    for list in ["dash", "hls", "concat"] {
        assert!(!copied.contains(list), "{list}");
    }
    let software = H264::Encoder {
        name: "libopenh264",
        bits_per_second: 800_000,
    };
    let encoded = to_mp4(software, false);
    assert!(encoded.contains("-c:v libopenh264 -b:v 800000 -pix_fmt yuv420p -vf crop="));
    assert!(encoded.contains("-c:a aac"));
    let cut = |name: &str| {
        line(&FfmpegRecipe::Trim {
            src: PathBuf::from(name),
            dst: PathBuf::from(name),
            start_secs: 5,
            duration_secs: 7,
        })
    };
    assert!(cut("a.MP4").contains("-ss 5 -i a.MP4 -t 7 -c copy -movflags +faststart -- a.MP4"));
    assert!(cut("a.mkv").ends_with("-t 7 -c copy -- a.mkv"));
}

#[test]
fn ytdlp_builder_and_progress_parsers() {
    let opts = YtDlpOptions {
        url: "https://example.com/watch?v=$(id);calc".to_owned(),
        output_template: PathBuf::from("/tmp/%(title)s.%(ext)s"),
        format_selector: Some("bestvideo+bestaudio".to_owned()),
        allow_playlist: false,
        sponsorblock_remove: None,
        embed_subtitles: false,
        embed_chapters: true,
        embed_thumbnail: true,
        verified_ffmpeg: Some(PathBuf::from("/opt/ffmpeg")),
        js_runtime: None,
        cookies_file: None,
        proxy: None,
    };
    let args = build_ytdlp_args(&opts).expect("ytdlp args");
    assert!(args.iter().any(|a| a == "--no-config"));
    assert!(args.iter().any(|a| a == "--no-exec"));
    assert!(args.iter().any(|a| a == "--no-playlist"));
    assert!(
        !args.iter().any(|a| a == "--sponsorblock-remove"),
        "SponsorBlock MUST default OFF"
    );
    let sep_idx = args.iter().position(|a| a == "--").expect("separator");
    assert_eq!(args[sep_idx + 1], opts.url.as_str());

    // Non-http schemes rejected.
    let bad = YtDlpOptions {
        url: "file:///etc/passwd".to_owned(),
        ..opts
    };
    assert!(matches!(
        build_ytdlp_args(&bad),
        Err(RunnerError::InvalidUrl(_))
    ));

    assert_eq!(
        parse_ytdlp_report("downdeck-progress:1024/4096.7"),
        Some(YtDlpReport::Progress {
            done: 1024,
            total: Some(4096),
        })
    );
    assert_eq!(
        parse_ytdlp_report("downdeck-progress:1024/NA\r"),
        Some(YtDlpReport::Progress {
            done: 1024,
            total: None,
        })
    );
    let saved = std::env::temp_dir().join("a b \u{e4}.mp4");
    let line = format!(
        "downdeck-saved:{}",
        serde_json::to_string(&saved).expect("json")
    );
    assert_eq!(parse_ytdlp_report(&line), Some(YtDlpReport::Saved(saved)));
    for other in [
        "[download]  42.5% of 10.00MiB at 2.00MiB/s",
        "downdeck-progress:NA/NA",
        "downdeck-saved:NA",
        "downdeck-saved:\"relative.mp4\"",
    ] {
        assert_eq!(parse_ytdlp_report(other), None, "{other}");
    }
    assert_eq!(
        parse_ffmpeg_progress("out_time_us=1234567"),
        Some(1_234_567)
    );

    // Bounded line reader truncates oversized 40 KiB line to MAX_PROGRESS_LINE_BYTES (16 KiB).
    let huge = format!("{}\nnext\n", "x".repeat(40 * 1024));
    let mut reader = io::BufReader::new(Cursor::new(huge.into_bytes()));
    let l1 = read_bounded_line(&mut reader, MAX_PROGRESS_LINE_BYTES)
        .expect("read1")
        .expect("line1");
    let l2 = read_bounded_line(&mut reader, MAX_PROGRESS_LINE_BYTES)
        .expect("read2")
        .expect("line2");
    assert_eq!(l1.len(), MAX_PROGRESS_LINE_BYTES);
    assert_eq!(l2, "next");
}

#[tokio::test]
async fn cancellation_terminates_process_tree_under_1_second() {
    let cancel = CancellationToken::new();
    let cancel_trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        cancel_trigger.cancel();
    });

    let (tx, _rx) = mpsc::channel(16);
    #[cfg(windows)]
    let (exe, args) = (
        PathBuf::from("cmd.exe"),
        vec![
            std::ffi::OsString::from("/C"),
            std::ffi::OsString::from("ping -n 30 127.0.0.1 >nul"),
        ],
    );
    #[cfg(unix)]
    let (exe, args) = (
        PathBuf::from("/bin/sh"),
        vec![
            std::ffi::OsString::from("-c"),
            std::ffi::OsString::from("sleep 30 & wait"),
        ],
    );

    let t0 = Instant::now();
    let res = run_process_tree_with_cancel(&exe, &args, cancel, tx).await;
    let elapsed = t0.elapsed();
    eprintln!("process_tree_cancel_ms={}", elapsed.as_millis());
    assert!(matches!(res, Err(RunnerError::Cancelled)), "got {res:?}");
    assert!(elapsed < Duration::from_secs(1), "cancel took {elapsed:?}");
}

#[test]
fn manifest_parser_classifies_drm_clear_aes128_and_caps_size() {
    let hls_fp = b"#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,KEYFORMAT=\"com.apple.streamingkeydelivery\"\n#EXT-X-ENDLIST\n";
    let fp = inspect_manifest(hls_fp, None).expect("fp");
    assert_eq!(fp.kind, ManifestKind::Hls);
    assert!(!fp.is_live);
    assert!(
        matches!(fp.drm, DrmVerdict::DrmUnsupported { ref systems } if systems.contains(&"FairPlay".to_owned()))
    );

    let hls_aes = b"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\nseg1.ts\n";
    let aes = inspect_manifest(hls_aes, None).expect("aes");
    assert!(aes.is_live);
    assert_eq!(aes.drm, DrmVerdict::ClearKeyAes128);

    let hls_master = b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2800000,RESOLUTION=1280x720,CODECS=\"avc1.4d401f\"\n720p/index.m3u8\n";
    let master = inspect_manifest(hls_master, Some("https://cdn.example.com/v/master.m3u8"))
        .expect("master");
    assert!(!master.is_live);
    assert_eq!(master.drm, DrmVerdict::Clear);
    assert_eq!(master.variants.len(), 1);
    assert_eq!(
        master.variants[0].url.as_deref(),
        Some("https://cdn.example.com/v/720p/index.m3u8")
    );

    let dash_wv = br#"<MPD type="static"><Period><AdaptationSet><ContentProtection schemeIdUri="urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"/><Representation bandwidth="4000000" width="1920" height="1080" mimeType="video/mp4"><BaseURL>1080.mp4</BaseURL></Representation></AdaptationSet></Period></MPD>"#;
    let wv = inspect_manifest(dash_wv, Some("https://cdn.example.com/d/manifest.mpd")).expect("wv");
    assert_eq!(wv.kind, ManifestKind::Dash);
    assert!(
        matches!(wv.drm, DrmVerdict::DrmUnsupported { ref systems } if systems.contains(&"Widevine".to_owned()))
    );
    assert_eq!(wv.variants[0].resolution.as_deref(), Some("1920x1080"));
    assert_eq!(
        wv.variants[0].url.as_deref(),
        Some("https://cdn.example.com/d/1080.mp4")
    );

    let dash_pr = br#"<MPD type="dynamic"><ContentProtection schemeIdUri="urn:uuid:9a04f079-9840-4286-ab92-e65be0885f95"/></MPD>"#;
    let pr = inspect_manifest(dash_pr, None).expect("pr");
    assert!(pr.is_live);
    assert!(
        matches!(pr.drm, DrmVerdict::DrmUnsupported { ref systems } if systems.contains(&"PlayReady".to_owned()))
    );

    let oversized = vec![b'a'; MAX_MANIFEST_BYTES + 1];
    assert!(matches!(
        inspect_manifest(&oversized, None),
        Err(ManifestError::TooLarge)
    ));
}

proptest! {
    #[test]
    fn manifest_parser_never_panics_on_arbitrary_bytes(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
        if let Ok(info) = inspect_manifest(&data, Some("https://example.com/a/b.m3u8")) {
            prop_assert!(info.variants.len() <= 128);
        }
    }
}
