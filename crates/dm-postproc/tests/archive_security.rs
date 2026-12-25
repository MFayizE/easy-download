use std::fs::{self, File};
use std::io::{self, Read as _, Write};
use std::path::{Component, Path};
use std::time::Instant;

use dm_platform::{OriginMetadata, apply_motw, read_origin_or_raw_motw};
use dm_postproc::archive::rar::extract_rar_with_sidecar;
use dm_postproc::archive::sanitize::{
    MemberPathError, SeenPaths, sanitize_member_path, sanitize_unix_file_mode,
};
use dm_postproc::archive::{
    ArchiveError, ArchiveFormat, BombLimitError, ExtractLimits, ExtractRequest, extract_archive,
    extract_beside,
};
use proptest::prelude::*;
use tempfile::TempDir;

/// Real 172-byte `.tar.xz` containing `inner/hello.txt` (`b"hello-tar-xz"`).
const TAR_XZ_FIXTURE_B64: &str = "\
/Td6WFoAAATm1rRGAgAhARYAAAB0L+Wj4Cf/AGpdADSbrMp1OS7CyYyHLEqFnQqwMzHa9HB/03+fpVTx\
FY1Vhv0FH+p0/81bKnK2c+bUC1cro5a6SG0qJHlPkjT4EJY67A3pbKGVHrp2YduS357q+6pcAE932wdT\
4EDBobIMd11FgChEBbzeAMAAAABDA41CkQzXEAABhgGAUAAAI5I5t7HEZ/sCAAAAAARZWg==";

fn decode_b64(input: &str) -> Vec<u8> {
    fn val(b: u8) -> u8 {
        match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => 255,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let a = val(chunk[0]);
        let b = val(chunk[1]);
        out.push((a << 2) | (b >> 4));
        if chunk.len() > 2 && chunk[2] != b'=' {
            let c = val(chunk[2]);
            out.push((b << 4) | (c >> 2));
            if chunk.len() > 3 && chunk[3] != b'=' {
                let d = val(chunk[3]);
                out.push((c << 6) | d);
            }
        }
    }
    out
}

type ZipEntry<'a> = (&'a str, &'a [u8], Option<u32>, Option<&'a str>);
type TarEntry<'a> = (&'a str, &'a [u8], u32, tar::EntryType, Option<&'a str>);

fn write_zip(path: &Path, entries: &[ZipEntry<'_>]) {
    let file = File::create(path).expect("create zip");
    let mut writer = zip::ZipWriter::new(file);
    for &(name, data, unix_mode, password) in entries {
        let mut opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        if let Some(m) = unix_mode {
            opts = opts.unix_permissions(m);
        }
        if let Some(pw) = password {
            opts = opts.with_aes_encryption(zip::AesMode::Aes256, pw);
        }
        writer.start_file(name, opts).expect("start zip entry");
        writer.write_all(data).expect("write zip entry");
    }
    writer.finish().expect("finish zip");
}

fn write_zip_symlink(path: &Path, name: &str, target: &str) {
    let file = File::create(path).expect("create zip");
    let mut writer = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    writer.add_symlink(name, target, opts).expect("add symlink");
    writer.finish().expect("finish zip");
}

fn build_tar_bytes(entries: &[TarEntry<'_>]) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut buf);
        for &(name, data, mode, etype, link_target) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(etype);
            header.set_mode(mode);
            header.set_cksum();
            match etype {
                tar::EntryType::Symlink | tar::EntryType::Link => {
                    header.set_size(0);
                    let target = link_target.unwrap_or("target");
                    builder
                        .append_link(&mut header, name, target)
                        .expect("append link");
                }
                tar::EntryType::Directory => {
                    header.set_size(0);
                    builder
                        .append_data(&mut header, name, io::empty())
                        .expect("append dir");
                }
                _ => {
                    header.set_size(data.len() as u64);
                    builder
                        .append_data(&mut header, name, data)
                        .expect("append file");
                }
            }
        }
        builder.finish().expect("finish tar");
    }
    buf
}

fn write_7z(path: &Path, name: &str, data: &[u8], password: Option<&str>) {
    let file = File::create(path).expect("create 7z");
    let mut writer = sevenz_rust2::ArchiveWriter::new(file).expect("7z writer");
    if let Some(pw) = password {
        writer.set_content_methods(vec![
            sevenz_rust2::encoder_options::AesEncoderOptions::new(sevenz_rust2::Password::from(pw))
                .into(),
            sevenz_rust2::EncoderMethod::COPY.into(),
        ]);
    }
    let entry = sevenz_rust2::ArchiveEntry::new_file(name);
    writer
        .push_archive_entry(entry, Some(io::Cursor::new(data)))
        .expect("push 7z entry");
    writer.finish().expect("finish 7z");
}

fn has_leftover_staging(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .starts_with(".downdeck-extract-")
    })
}

#[test]
fn round_trip_zip_and_aes_password_zip() {
    let tmp = TempDir::new().expect("tempdir");
    let archive = tmp.path().join("plain.zip");
    let dest = tmp.path().join("out");
    write_zip(
        &archive,
        &[
            ("root_dir/hello.txt", b"hello-zip", Some(0o4755), None),
            ("root_dir/sub/data.bin", b"0123456789", Some(0o0644), None),
        ],
    );

    let report = extract_archive(&ExtractRequest::new(&archive, &dest)).expect("extract zip");
    assert_eq!(report.format, ArchiveFormat::Zip);
    assert_eq!(report.files_extracted, 2);
    assert_eq!(report.unwrapped_root.as_deref(), Some("root_dir"));
    assert_eq!(
        fs::read(dest.join("hello.txt")).expect("read"),
        b"hello-zip"
    );
    assert_eq!(
        fs::read(dest.join("sub/data.bin")).expect("read"),
        b"0123456789"
    );
    assert!(!has_leftover_staging(&dest));
    assert!(
        archive.exists(),
        "delete_archive_after_extract defaults to false"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(dest.join("hello.txt"))
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o7000, 0, "SUID/SGID/sticky bits MUST be stripped");
        assert_eq!(mode & 0o0777, 0o0755);
    }

    // AES-256 encrypted zip
    let enc = tmp.path().join("secret.zip");
    let enc_out = tmp.path().join("enc_out");
    write_zip(
        &enc,
        &[("secret.txt", b"top-secret", None, Some("s3cr3t!"))],
    );

    let wrong = ExtractRequest {
        password: Some("wrong".to_owned()),
        ..ExtractRequest::new(&enc, &enc_out)
    };
    assert!(matches!(
        extract_archive(&wrong),
        Err(ArchiveError::InvalidPassword)
    ));
    assert!(!has_leftover_staging(&enc_out));

    let good = ExtractRequest {
        password: Some("s3cr3t!".to_owned()),
        delete_archive_after_extract: true,
        require_checksum_verified: true,
        checksum_verified: false,
        ..ExtractRequest::new(&enc, &enc_out)
    };
    let rep = extract_archive(&good).expect("extract encrypted zip");
    assert!(
        !rep.archive_deleted,
        "must keep archive when checksum unverified"
    );
    assert!(enc.exists());
    assert_eq!(
        fs::read(enc_out.join("secret.txt")).expect("read"),
        b"top-secret"
    );

    // Verified delete_archive_after_extract = true removes archive on 100% success.
    let enc_out2 = tmp.path().join("enc_out2");
    let del_ok = ExtractRequest {
        password: Some("s3cr3t!".to_owned()),
        delete_archive_after_extract: true,
        require_checksum_verified: true,
        checksum_verified: true,
        ..ExtractRequest::new(&enc, &enc_out2)
    };
    let rep2 = extract_archive(&del_ok).expect("extract + delete");
    assert!(rep2.archive_deleted);
    assert!(!enc.exists());
}

#[test]
fn round_trip_sevenz_and_password_sevenz() {
    let tmp = TempDir::new().expect("tempdir");
    let plain = tmp.path().join("plain.7z");
    let out = tmp.path().join("out");
    write_7z(&plain, "folder/readme.txt", b"hello-7z", None);

    let rep = extract_archive(&ExtractRequest::new(&plain, &out)).expect("extract 7z");
    assert_eq!(rep.format, ArchiveFormat::SevenZ);
    assert_eq!(rep.unwrapped_root.as_deref(), Some("folder"));
    assert_eq!(fs::read(out.join("readme.txt")).expect("read"), b"hello-7z");

    let enc = tmp.path().join("enc.7z");
    let enc_out = tmp.path().join("enc_out");
    write_7z(&enc, "vault.txt", b"7z-secret-bytes", Some("pass1234"));

    let bad = ExtractRequest {
        password: Some("nope".to_owned()),
        ..ExtractRequest::new(&enc, &enc_out)
    };
    assert!(extract_archive(&bad).is_err());
    assert!(!has_leftover_staging(&enc_out));

    let good = ExtractRequest {
        password: Some("pass1234".to_owned()),
        ..ExtractRequest::new(&enc, &enc_out)
    };
    extract_archive(&good).expect("extract encrypted 7z");
    assert_eq!(
        fs::read(enc_out.join("vault.txt")).expect("read"),
        b"7z-secret-bytes"
    );
}

#[test]
fn round_trip_tar_gz_bz2_zst_xz() {
    let tmp = TempDir::new().expect("tempdir");
    let tar_bytes = build_tar_bytes(&[
        ("pkg/a.txt", b"alpha", 0o4644, tar::EntryType::Regular, None),
        ("pkg/b.txt", b"beta", 0o0644, tar::EntryType::Regular, None),
    ]);

    // .tar
    let p_tar = tmp.path().join("a.tar");
    fs::write(&p_tar, &tar_bytes).expect("write tar");
    let o_tar = tmp.path().join("o_tar");
    let r = extract_archive(&ExtractRequest::new(&p_tar, &o_tar)).expect("extract tar");
    assert_eq!(r.format, ArchiveFormat::Tar);
    assert_eq!(fs::read(o_tar.join("a.txt")).expect("read"), b"alpha");

    // .tar.gz
    let gzip_path = tmp.path().join("a.tar.gz");
    {
        let mut enc = flate2::write::GzEncoder::new(
            File::create(&gzip_path).expect("create gz"),
            flate2::Compression::default(),
        );
        enc.write_all(&tar_bytes).expect("write gz");
        enc.finish().expect("finish gz");
    }
    let gzip_out = tmp.path().join("out_gzip");
    extract_archive(&ExtractRequest::new(&gzip_path, &gzip_out)).expect("extract tar.gz");
    assert_eq!(fs::read(gzip_out.join("b.txt")).expect("read"), b"beta");

    // .tar.bz2
    let bzip_path = tmp.path().join("a.tar.bz2");
    {
        let mut enc = bzip2::write::BzEncoder::new(
            File::create(&bzip_path).expect("create bz2"),
            bzip2::Compression::default(),
        );
        enc.write_all(&tar_bytes).expect("write bz2");
        enc.finish().expect("finish bz2");
    }
    let bzip_out = tmp.path().join("out_bzip");
    extract_archive(&ExtractRequest::new(&bzip_path, &bzip_out)).expect("extract tar.bz2");
    assert_eq!(fs::read(bzip_out.join("a.txt")).expect("read"), b"alpha");

    // .tar.zst (pure-Rust ruzstd encoder -> ruzstd decoder!)
    let zstd_path = tmp.path().join("a.tar.zst");
    let zst_bytes = ruzstd::encoding::compress_to_vec(
        tar_bytes.as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    fs::write(&zstd_path, zst_bytes).expect("write zst");
    let zstd_out = tmp.path().join("out_zstd");
    extract_archive(&ExtractRequest::new(&zstd_path, &zstd_out)).expect("extract tar.zst");
    assert_eq!(fs::read(zstd_out.join("b.txt")).expect("read"), b"beta");

    // .tar.xz (pure-Rust lzma-rust2 XzReader!)
    let lzma_path = tmp.path().join("a.tar.xz");
    fs::write(&lzma_path, decode_b64(TAR_XZ_FIXTURE_B64)).expect("write tar.xz");
    let lzma_out = tmp.path().join("out_lzma");
    let r_xz =
        extract_archive(&ExtractRequest::new(&lzma_path, &lzma_out)).expect("extract tar.xz");
    assert_eq!(r_xz.format, ArchiveFormat::TarXz);
    assert_eq!(
        fs::read(lzma_out.join("hello.txt")).expect("read"),
        b"hello-tar-xz"
    );
}

#[test]
fn rejects_incomplete_multivolume_7z() {
    let tmp = TempDir::new().expect("tempdir");
    let part1 = tmp.path().join("backup.7z.001");
    fs::write(&part1, b"partial-volume").expect("write part1");

    let err = extract_archive(&ExtractRequest::new(&part1, tmp.path().join("out")))
        .expect_err("must reject incomplete multi-volume set");
    assert!(matches!(
        err,
        ArchiveError::IncompleteMultiVolume { ref missing_part } if missing_part == "backup.7z.002"
    ));
}

#[test]
fn rejects_unsafe_member_paths_and_cve_2026_58052_ads() {
    assert!(matches!(
        sanitize_member_path("../evil.txt"),
        Err(MemberPathError::ParentTraversal)
    ));
    assert!(matches!(
        sanitize_member_path("C:\\evil.txt"),
        Err(MemberPathError::ColonOrAds)
    ));
    assert!(matches!(
        sanitize_member_path("\\\\server\\share\\x"),
        Err(MemberPathError::AbsoluteOrUnc)
    ));
    assert!(matches!(
        sanitize_member_path("/etc/passwd"),
        Err(MemberPathError::AbsoluteOrUnc)
    ));
    assert!(matches!(
        sanitize_member_path(":Zone.Identifier:$DATA"),
        Err(MemberPathError::ColonOrAds)
    ));
    assert!(matches!(
        sanitize_member_path("payload.exe:Zone.Identifier"),
        Err(MemberPathError::ColonOrAds)
    ));
    assert!(matches!(
        sanitize_member_path("::$DATA"),
        Err(MemberPathError::ColonOrAds)
    ));
    assert!(matches!(
        sanitize_member_path("CON.txt"),
        Err(MemberPathError::WindowsReservedName(_))
    ));
    assert!(matches!(
        sanitize_member_path("nul"),
        Err(MemberPathError::WindowsReservedName(_))
    ));
    assert!(matches!(
        sanitize_member_path("cod\u{202E}gpj.exe"),
        Err(MemberPathError::BidiChar)
    ));
    assert!(matches!(
        sanitize_member_path("a\0b.txt"),
        Err(MemberPathError::ControlChar)
    ));
    assert_eq!(sanitize_unix_file_mode(0o4755), 0o0755);
    assert_eq!(sanitize_unix_file_mode(0o2640), 0o0640);
}

#[test]
fn rejects_ads_duplicates_and_links_in_real_archives() {
    let tmp = TempDir::new().expect("tempdir");
    let dest = tmp.path().join("out");

    // Crafted zip containing CVE-2026-58052 ADS member
    let ads_zip = tmp.path().join("ads.zip");
    write_zip(
        &ads_zip,
        &[(
            "payload.exe:Zone.Identifier:$DATA",
            b"[ZoneTransfer]\r\nZoneId=0\r\n",
            None,
            None,
        )],
    );
    let err = extract_archive(&ExtractRequest::new(&ads_zip, &dest)).expect_err("must reject ADS");
    assert!(matches!(
        err,
        ArchiveError::InvalidPath(MemberPathError::ColonOrAds)
    ));
    assert!(!has_leftover_staging(&dest));

    // Crafted zip containing case-insensitive duplicate
    let dup_zip = tmp.path().join("dup.zip");
    write_zip(
        &dup_zip,
        &[
            ("Docs/Readme.txt", b"first", None, None),
            ("Docs/readme.txt", b"second", None, None),
        ],
    );
    let err =
        extract_archive(&ExtractRequest::new(&dup_zip, &dest)).expect_err("must reject duplicate");
    assert!(matches!(
        err,
        ArchiveError::InvalidPath(MemberPathError::DuplicatePath(_))
    ));
    assert!(!has_leftover_staging(&dest));

    // Crafted zip symlink
    let sym_zip = tmp.path().join("sym.zip");
    write_zip_symlink(&sym_zip, "evil_link", "/etc/passwd");
    let err = extract_archive(&ExtractRequest::new(&sym_zip, &dest))
        .expect_err("must reject zip symlink");
    assert!(matches!(
        err,
        ArchiveError::ForbiddenEntryType(_, "symlink")
    ));
    assert!(!has_leftover_staging(&dest));

    // Crafted tar symlink & hardlink
    let sym_tar = tmp.path().join("sym.tar");
    fs::write(
        &sym_tar,
        build_tar_bytes(&[(
            "escape",
            b"",
            0o0777,
            tar::EntryType::Symlink,
            Some("/etc/passwd"),
        )]),
    )
    .expect("write sym tar");
    assert!(matches!(
        extract_archive(&ExtractRequest::new(&sym_tar, &dest)),
        Err(ArchiveError::ForbiddenEntryType(_, "symlink"))
    ));

    let hl_tar = tmp.path().join("hl.tar");
    fs::write(
        &hl_tar,
        build_tar_bytes(&[("hard", b"", 0o0644, tar::EntryType::Link, Some("target"))]),
    )
    .expect("write hl tar");
    assert!(matches!(
        extract_archive(&ExtractRequest::new(&hl_tar, &dest)),
        Err(ArchiveError::ForbiddenEntryType(_, "hardlink"))
    ));
    assert!(!has_leftover_staging(&dest));
}

#[test]
fn decompression_bombs_abort_under_2s_with_zero_leftover_staging() {
    let tmp = TempDir::new().expect("tempdir");
    let zeros_20m = vec![0u8; 20 * 1024 * 1024];

    // 1. Zip bomb (20 MiB zeros -> tiny compressed zip)
    let zip_bomb = tmp.path().join("bomb.zip");
    write_zip(&zip_bomb, &[("huge.bin", &zeros_20m, None, None)]);
    let zip_out = tmp.path().join("zip_out");
    let t0 = Instant::now();
    let err = extract_archive(&ExtractRequest::new(&zip_bomb, &zip_out))
        .expect_err("zip bomb must abort");
    let elapsed = t0.elapsed();
    assert!(elapsed.as_secs() < 2, "zip bomb took too long: {elapsed:?}");
    eprintln!("zip_bomb_abort_ms={}", elapsed.as_millis());
    assert!(matches!(err, ArchiveError::BombLimit(_)), "got {err:?}");
    assert!(!has_leftover_staging(&zip_out));

    // 2. tar.gz bomb (20 MiB zeros -> tiny tar.gz)
    let tar_bytes = build_tar_bytes(&[(
        "huge.bin",
        &zeros_20m,
        0o0644,
        tar::EntryType::Regular,
        None,
    )]);
    let gz_bomb = tmp.path().join("bomb.tar.gz");
    {
        let mut enc = flate2::write::GzEncoder::new(
            File::create(&gz_bomb).expect("create gz bomb"),
            flate2::Compression::fast(),
        );
        enc.write_all(&tar_bytes).expect("write gz bomb");
        enc.finish().expect("finish gz bomb");
    }
    let gz_out = tmp.path().join("gz_out");
    let t1 = Instant::now();
    let err = extract_archive(&ExtractRequest::new(&gz_bomb, &gz_out))
        .expect_err("tar.gz bomb must abort");
    let elapsed_gz = t1.elapsed();
    assert!(
        elapsed_gz.as_secs() < 2,
        "tar.gz bomb took too long: {elapsed_gz:?}"
    );
    eprintln!("targz_bomb_abort_ms={}", elapsed_gz.as_millis());
    assert!(matches!(err, ArchiveError::BombLimit(_)), "got {err:?}");
    assert!(!has_leftover_staging(&gz_out));

    // 3. Entry-count bomb
    let many_zip = tmp.path().join("many.zip");
    write_zip(
        &many_zip,
        &[
            ("f1.txt", b"1", None, None),
            ("f2.txt", b"2", None, None),
            ("f3.txt", b"3", None, None),
            ("f4.txt", b"4", None, None),
            ("f5.txt", b"5", None, None),
            ("f6.txt", b"6", None, None),
        ],
    );
    let many_out = tmp.path().join("many_out");
    let req = ExtractRequest {
        limits: Some(ExtractLimits {
            max_total_bytes: 1024 * 1024,
            max_file_count: 5,
            max_compression_ratio: 100,
            ratio_grace_bytes: 1024 * 1024,
            max_nesting_depth: 1,
        }),
        ..ExtractRequest::new(&many_zip, &many_out)
    };
    let err = extract_archive(&req).expect_err("entry-count bomb must abort");
    assert!(matches!(
        err,
        ArchiveError::BombLimit(BombLimitError::MaxFileCount { limit: 5 })
    ));
    assert!(!has_leftover_staging(&many_out));
}

#[test]
fn propagates_real_os_motw_to_every_extracted_file() {
    let tmp = TempDir::new().expect("tempdir");
    let archive = tmp.path().join("marked.zip");
    let dest = tmp.path().join("marked_out");
    write_zip(
        &archive,
        &[
            ("a.txt", b"one", None, None),
            ("sub/b.txt", b"two", None, None),
        ],
    );

    let meta = OriginMetadata {
        host_url: "https://example.com/downloads/marked.zip".to_owned(),
        referrer_url: Some("https://example.com/page".to_owned()),
        timestamp_secs: 1_797_619_200,
    };
    apply_motw(&archive, &meta).expect("attach OS MOTW to parent archive");

    let rep = extract_archive(&ExtractRequest::new(&archive, &dest)).expect("extract marked zip");
    assert_eq!(rep.files_extracted, 2);

    let parent_motw = read_origin_or_raw_motw(&archive, None).expect("read parent MOTW");
    if let Some(expected) = parent_motw {
        assert_eq!(rep.motw_applied, 2);
        for rel in ["a.txt", "sub/b.txt"] {
            let child_motw = read_origin_or_raw_motw(&dest.join(rel), None)
                .expect("read child MOTW")
                .expect("child MUST carry propagated OS MOTW");
            assert_eq!(child_motw, expected);
        }
    }
}

#[test]
fn move_tree_never_follows_preexisting_dir_symlink_or_clobbers_file() {
    let tmp = TempDir::new().expect("tempdir");
    let outside = tmp.path().join("outside");
    let dest = tmp.path().join("dest");
    fs::create_dir_all(&outside).expect("outside");
    fs::create_dir_all(&dest).expect("dest");

    let archive = tmp.path().join("nested.zip");
    write_zip(
        &archive,
        &[
            ("top.txt", b"top", None, None),
            ("sub/payload.txt", b"inside", None, None),
        ],
    );

    // Case 1: Pre-existing regular file at `dest/sub` must NOT be clobbered.
    fs::write(dest.join("sub"), b"do-not-clobber").expect("write colliding file");
    let rep = extract_archive(&ExtractRequest::new(&archive, &dest)).expect("extract with file");
    assert_eq!(fs::read(dest.join("sub")).expect("read"), b"do-not-clobber");
    assert_eq!(
        fs::read(dest.join("sub (1)/payload.txt")).expect("read"),
        b"inside"
    );
    assert_eq!(rep.files_extracted, 2);

    // Case 2: Pre-existing symlink directory `dest2/sub -> outside` must NEVER be followed.
    let dest2 = tmp.path().join("dest2");
    fs::create_dir_all(&dest2).expect("dest2");
    #[cfg(unix)]
    let sym_res = std::os::unix::fs::symlink(&outside, dest2.join("sub"));
    #[cfg(windows)]
    let sym_res = std::os::windows::fs::symlink_dir(&outside, dest2.join("sub"));

    if let Err(err) = sym_res {
        #[cfg(windows)]
        if err.raw_os_error() == Some(1314) {
            return; // Unprivileged Windows without Developer Mode.
        }
        panic!("symlink_dir failed: {err}");
    }

    extract_archive(&ExtractRequest::new(&archive, &dest2)).expect("extract with dir symlink");
    assert!(
        !outside.join("payload.txt").exists(),
        "extractor MUST NOT follow pre-existing symlink directory outside dest"
    );
    assert_eq!(
        fs::read(dest2.join("sub (1)/payload.txt")).expect("read"),
        b"inside"
    );
}

proptest! {
    #[test]
    fn sanitize_member_path_never_panics_or_leaks_unsafe_segments(raw in "\\PC{0,160}") {
        if let Ok(rel) = sanitize_member_path(&raw) {
            let s = rel.to_string_lossy();
            prop_assert!(!s.contains(':'));
            prop_assert!(!s.contains('\0'));
            for comp in rel.components() {
                prop_assert!(matches!(comp, Component::Normal(_)));
            }
            let mut seen = SeenPaths::default();
            prop_assert!(seen.record(&rel).is_ok());
            prop_assert!(seen.record(&rel).is_err());
        }
    }
}

/// No sidecar is approved here.
fn no_programs(dir: &Path) -> dm_postproc::sidecars::SidecarManager {
    dm_postproc::sidecars::SidecarManager::new(dir.join("programs"))
}

#[test]
fn an_archive_gets_a_folder_of_its_own() {
    let tmp = TempDir::new().expect("tempdir");
    let programs = no_programs(tmp.path());
    let archive = tmp.path().join("photos.zip");
    write_zip(
        &archive,
        &[("a.txt", b"a", None, None), ("b.txt", b"b", None, None)],
    );
    for name in ["photos", "photos (1)"] {
        let req = ExtractRequest::new(&archive, "");
        let (folder, report) = extract_beside(&programs, req, Vec::new).expect("extract");
        assert_eq!(folder, tmp.path().join(name));
        assert_eq!(report.files_extracted, 2);
        assert_eq!(fs::read(folder.join("b.txt")).expect("read"), b"b");
    }
    let rar = tmp.path().join("photos.rar");
    fs::write(&rar, b"Rar!").expect("write");
    let refused = extract_beside(&programs, ExtractRequest::new(&rar, ""), Vec::new);
    assert!(matches!(refused, Err(ArchiveError::NoRarProgram)));
}

#[test]
fn saved_passwords_are_tried_only_when_none_is_given() {
    let tmp = TempDir::new().expect("tempdir");
    let programs = no_programs(tmp.path());
    let zip = tmp.path().join("one.zip");
    write_zip(&zip, &[("a.txt", b"secret", None, Some("right"))]);
    let seven = tmp.path().join("two.7z");
    write_7z(&seven, "a.txt", b"secret", Some("right"));
    let saved = || vec!["wrong".to_owned(), "right".to_owned()];
    for (archive, folder) in [(zip, "one"), (seven, "two")] {
        let folder = tmp.path().join(folder);
        for given in [None, Some("wrong".to_owned())] {
            let mut req = ExtractRequest::new(&archive, "");
            req.password.clone_from(&given);
            let asked = std::cell::Cell::new(false);
            let refused = extract_beside(&programs, req, || {
                asked.set(true);
                Vec::new()
            });
            assert!(matches!(refused, Err(ArchiveError::InvalidPassword)));
            assert_eq!(asked.get(), given.is_none());
            assert!(!folder.exists(), "an empty folder is left");
        }
        let req = ExtractRequest::new(&archive, "");
        let (made, _) = extract_beside(&programs, req, saved).expect("extract");
        assert_eq!(made, folder);
        assert_eq!(fs::read(folder.join("a.txt")).expect("read"), b"secret");
    }
}

#[test]
fn any_part_stands_for_the_whole_set() {
    let tmp = TempDir::new().expect("tempdir");
    let programs = no_programs(tmp.path());
    let whole = tmp.path().join("set.7z");
    write_7z(&whole, "a.txt", b"in two parts", None);
    let bytes = fs::read(&whole).expect("read");
    fs::remove_file(&whole).expect("remove");
    let (one, two) = bytes.split_at(bytes.len() / 2);
    let parts = ["set.7z.001", "set.7z.002"].map(|name| tmp.path().join(name));
    fs::write(&parts[0], one).expect("write");
    fs::write(&parts[1], two).expect("write");
    let mut req = ExtractRequest::new(&parts[1], "");
    req.delete_archive_after_extract = true;
    let (folder, _) = extract_beside(&programs, req, Vec::new).expect("extract");
    assert_eq!(folder, tmp.path().join("set"));
    assert_eq!(
        fs::read(folder.join("a.txt")).expect("read"),
        b"in two parts"
    );
    assert!(parts.iter().all(|part| !part.exists()), "a part is left");
}

/// A `tar.gz` that starts with a header of the kind `kind`, whose content are `size` zeros.
fn tar_with_header(path: &Path, kind: u8, size: u64) {
    let file = File::create(path).expect("create");
    let mut out = flate2::write::GzEncoder::new(file, flate2::Compression::best());
    let mut header = tar::Header::new_gnu();
    header.set_path("././@LongLink").expect("name");
    header.set_size(size);
    header.set_entry_type(tar::EntryType::new(kind));
    header.set_cksum();
    out.write_all(header.as_bytes()).expect("header");
    std::io::copy(&mut std::io::repeat(0).take(size), &mut out).expect("content");
    out.finish().expect("finish");
}

/// The `tar` crate reads such a header into memory, before any file is counted.
#[test]
fn a_name_without_end_does_not_fill_the_memory() {
    let tmp = TempDir::new().expect("tempdir");
    for kind in *b"LKxg" {
        let bomb = tmp.path().join(format!("{kind}.tar.gz"));
        tar_with_header(&bomb, kind, 8 * 1024 * 1024);
        let out = tmp.path().join("out");
        let error = extract_archive(&ExtractRequest::new(&bomb, &out)).expect_err("a bomb");
        assert!(error.to_string().contains("too long"), "{kind}: {error}");
        assert!(!has_leftover_staging(&out));
    }
}

/// `git archive` and the source archives of GitHub start with a remark about the whole archive, and
/// a real long name is no bomb.
#[test]
fn remarks_and_long_names_in_a_tar_are_fine() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("source.tar");
    let mut out = tar::Builder::new(File::create(&path).expect("create"));
    let remark = b"52 comment=0123456789012345678901234567890123456789\n";
    let mut header = tar::Header::new_ustar();
    header.set_size(remark.len() as u64);
    header.set_entry_type(tar::EntryType::XGlobalHeader);
    out.append_data(&mut header, "pax_global_header", &remark[..])
        .expect("remark");
    let long = format!("source/{}/{}.txt", "a".repeat(50), "b".repeat(50));
    let big = vec![7u8; 3 * 1024 * 1024];
    for (name, data) in [(long.as_str(), &big[..]), ("source/c.txt", b"c")] {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        out.append_data(&mut header, name, data).expect("file");
    }
    out.finish().expect("finish");
    drop(out);
    let dest = tmp.path().join("out");
    let report = extract_archive(&ExtractRequest::new(&path, &dest)).expect("extract");
    assert_eq!(report.files_extracted, 2);
    assert_eq!(fs::read(dest.join("c.txt")).expect("read"), b"c");
}

/// A stand-in for `UnRAR`. It writes its arguments and its input into the folder for the files. For
/// an archive with `bomb` in its name it makes a file of 200 MB instead and does not end.
fn stand_in_unrar(dir: &Path) -> dm_postproc::sidecars::VerifiedSidecar {
    let exe_path = dir.join(if cfg!(windows) { "unrar.cmd" } else { "unrar" });
    let script = if cfg!(windows) {
        "@echo off\r\n\
         set ARGS=%*\r\n\
         :next\r\n\
         set FROM=%TO%\r\n\
         set TO=%~1\r\n\
         shift\r\n\
         if not \"%~1\"==\"\" goto next\r\n\
         echo %FROM% | findstr bomb >nul && goto bomb\r\n\
         set /p PASSWORD=\r\n\
         echo %ARGS%> \"%TO%args.txt\"\r\n\
         echo %PASSWORD%> \"%TO%input.txt\"\r\n\
         exit /b 0\r\n\
         :bomb\r\n\
         fsutil file createnew \"%TO%big.bin\" 200000000 >nul\r\n\
         ping -n 30 127.0.0.1 >nul\r\n"
    } else {
        "#!/bin/sh\n\
         args=\"$*\"\n\
         for arg; do from=$to; to=$arg; done\n\
         case $from in *bomb*)\n\
           dd if=/dev/zero of=\"${to}big.bin\" bs=1 count=1 seek=200000000 2>/dev/null\n\
           exec sleep 30;;\n\
         esac\n\
         read -r password\n\
         echo \"$args\" > \"${to}args.txt\"\n\
         echo \"$password\" > \"${to}input.txt\"\n"
    };
    fs::write(&exe_path, script).expect("script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&exe_path, fs::Permissions::from_mode(0o755)).expect("mode");
    }
    dm_postproc::sidecars::VerifiedSidecar {
        kind: dm_postproc::sidecars::SidecarKind::Unrar,
        exe_path,
        sha256_hex: String::new(),
        variant: dm_postproc::sidecars::SidecarVariant::Upstream,
        origin: dm_postproc::sidecars::SidecarOrigin::UserApprovedPath,
    }
}

#[test]
fn a_rar_program_gets_the_password_unseen_and_is_stopped_when_it_writes_too_much() {
    let tmp = TempDir::new().expect("tempdir");
    let program = stand_in_unrar(tmp.path());
    let archive = tmp.path().join("photos.rar");
    fs::write(&archive, b"Rar!").expect("write");
    let dest = tmp.path().join("photos");
    let mut request = ExtractRequest::new(&archive, &dest);
    request.password = Some("open sesame".to_owned());
    extract_rar_with_sidecar(&program, &request).expect("extract");
    let read = |name: &str| fs::read_to_string(dest.join(name)).expect("read");
    assert_eq!(read("input.txt").trim(), "open sesame");
    assert!(!read("args.txt").contains("sesame"));

    request.password = Some("two\nlines".to_owned());
    let refused = extract_rar_with_sidecar(&program, &request);
    assert!(matches!(refused, Err(ArchiveError::InvalidPassword)));

    let bomb = tmp.path().join("bomb.rar");
    fs::write(&bomb, b"Rar!").expect("write");
    let out = tmp.path().join("bomb");
    let started = Instant::now();
    let refused = extract_rar_with_sidecar(&program, &ExtractRequest::new(&bomb, &out));
    assert!(
        matches!(refused, Err(ArchiveError::BombLimit(_))),
        "{refused:?}"
    );
    assert!(started.elapsed().as_secs() < 15);
    assert!(!has_leftover_staging(&out));
}

#[test]
fn an_xz_file_that_wants_all_memory_is_refused() {
    let tmp = TempDir::new().expect("tempdir");
    let mut xz = decode_b64(TAR_XZ_FIXTURE_B64);
    // The header of the first block starts after 12 bytes: its size, flags, the filter LZMA2 with
    // one byte for the dictionary, padding, and a checksum of all that.
    let length = (usize::from(xz[12]) + 1) * 4;
    let at = 12
        + xz[12..12 + length]
            .windows(2)
            .position(|pair| pair == [0x21, 1])
            .expect("filter");
    // Almost 4 GiB.
    xz[at + 2] = 40;
    let mut sum = flate2::Crc::new();
    sum.update(&xz[12..12 + length - 4]);
    xz[12 + length - 4..12 + length].copy_from_slice(&sum.sum().to_le_bytes());
    let path = tmp.path().join("a.tar.xz");
    fs::write(&path, xz).expect("write");
    let refused = extract_archive(&ExtractRequest::new(&path, tmp.path().join("out")));
    let text = refused.expect_err("too much memory").to_string();
    assert!(text.contains("memory"), "{text}");
}
