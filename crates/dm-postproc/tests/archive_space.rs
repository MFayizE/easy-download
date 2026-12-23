//! Free-space check before extraction (task 5.3).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use dm_postproc::archive::space::declared_total;
use dm_postproc::archive::{
    ArchiveError, ArchiveFormat, BombLimitError, ExtractLimits, ExtractRequest, extract_archive,
};
use tempfile::TempDir;

const MIB: u64 = 1024 * 1024;

fn zip_of(path: &Path, files: &[(&str, usize)]) {
    let mut writer = zip::ZipWriter::new(fs::File::create(path).expect("create zip"));
    for (name, len) in files {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .expect("start file");
        writer.write_all(&vec![b'a'; *len]).expect("write");
    }
    writer.finish().expect("finish");
}

/// Overwrites the unpacked size in the local and central headers of the first entry.
fn declare_zip_size(path: &Path, size: u32) {
    let mut raw = fs::read(path).expect("read zip");
    let local = find(&raw, b"PK\x03\x04");
    raw[local + 22..local + 26].copy_from_slice(&size.to_le_bytes());
    let central = find(&raw, b"PK\x01\x02");
    raw[central + 24..central + 28].copy_from_slice(&size.to_le_bytes());
    fs::write(path, raw).expect("write zip");
}

fn find(raw: &[u8], magic: &[u8]) -> usize {
    raw.windows(magic.len())
        .position(|w| w == magic)
        .expect("header")
}

fn request(archive: &Path, dest: &Path, free: u64) -> ExtractRequest {
    let mut req = ExtractRequest::new(archive, dest);
    req.available_bytes_override_for_test = Some(free);
    req
}

fn entries(dir: &Path) -> usize {
    fs::read_dir(dir).map_or(0, Iterator::count)
}

#[test]
fn an_archive_that_does_not_fit_is_refused_before_anything_is_created() {
    let tmp = TempDir::new().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    zip_of(&archive, &[("a.txt", 1000), ("b.txt", 24)]);
    let dest = tmp.path().join("new").join("folder");

    let needed = 1024 + 64 * MIB;
    let err = extract_archive(&request(&archive, &dest, needed - 1)).expect_err("too large");
    assert!(
        matches!(err, ArchiveError::InsufficientDiskSpace { needed: n, available: a }
            if n == needed && a == needed - 1),
        "{err}"
    );
    assert!(err.to_string().contains(&needed.to_string()));
    assert!(!tmp.path().join("new").exists(), "nothing was created");

    // Exactly enough is enough.
    let report = extract_archive(&request(&archive, &dest, needed)).expect("fits");
    assert_eq!(report.files_extracted, 2);
}

#[test]
fn the_margin_is_five_per_cent_of_a_large_archive() {
    let tmp = TempDir::new().expect("tempdir");
    let archive = tmp.path().join("a.zip");
    zip_of(&archive, &[("a.txt", 10)]);
    let declared = 4_000_000_000u32;
    declare_zip_size(&archive, declared);
    let err = extract_archive(&request(&archive, tmp.path(), 4_100_000_000)).expect_err("margin");
    assert!(
        matches!(err, ArchiveError::InsufficientDiskSpace { needed, .. }
            if needed == u64::from(declared) / 20 * 21),
        "{err}"
    );
}

#[test]
fn a_size_that_fits_is_only_a_claim() {
    let tmp = TempDir::new().expect("tempdir");
    let dest = tmp.path().join("out");
    fs::create_dir(&dest).expect("dest");
    let archive = tmp.path().join("a.zip");
    zip_of(&archive, &[("a.txt", 300_000)]);
    let mut req = request(&archive, &dest, 1024 * MIB);
    req.limits = Some(ExtractLimits {
        max_total_bytes: 100_000,
        ..ExtractLimits::for_archive_size(1000)
    });
    // The byte limit counts what is written, whatever the free-space check said.
    let err = extract_archive(&req).expect_err("limit");
    assert!(
        matches!(
            err,
            ArchiveError::BombLimit(BombLimitError::MaxTotalBytes { .. })
        ),
        "{err}"
    );
    assert_eq!(entries(&dest), 0, "the staging folder is gone");

    // An understated size passes the check and is stopped while it is written.
    declare_zip_size(&archive, 1024);
    assert_eq!(
        declared_total(&req, ArchiveFormat::Zip).expect("total"),
        Some(1024)
    );
    extract_archive(&req).expect_err("understated");
    req.limits = None;
    extract_archive(&req).expect_err("understated without the small limit");
    assert_eq!(entries(&dest), 0, "nothing is left behind");
}

/// RAR 5 number.
fn vint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = u8::try_from(value & 0x7f).expect("7 bits");
        value >>= 7;
        if value == 0 {
            out.push(b);
            return out;
        }
        out.push(b | 0x80);
    }
}

fn rar5(blocks: &[Vec<u8>]) -> Vec<u8> {
    let mut out = b"Rar!\x1a\x07\x01\x00".to_vec();
    for block in blocks {
        out.extend([0u8; 4]);
        out.extend(vint(block.len() as u64));
        out.extend(block);
    }
    out
}

fn rar5_file(header_flags: u64, file_flags: u64, size: u64) -> Vec<u8> {
    [vint(2), vint(header_flags), vint(file_flags), vint(size)].concat()
}

fn rar4(blocks: &[(u8, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"Rar!\x1a\x07\x00".to_vec();
    for (kind, flags, body) in blocks {
        out.extend([0u8; 2]);
        out.push(*kind);
        out.extend(flags.to_le_bytes());
        out.extend(u16::try_from(7 + body.len()).expect("size").to_le_bytes());
        out.extend(body);
    }
    out
}

fn rar4_file(size: u64) -> Vec<u8> {
    let size = size.to_le_bytes();
    let mut body = 0u32.to_le_bytes().to_vec();
    body.extend(&size[..4]);
    body.extend([0u8; 17]);
    body.extend(0u32.to_le_bytes());
    body.extend(&size[4..]);
    body
}

fn declared(name: &str, raw: &[u8], format: ArchiveFormat) -> Result<Option<u64>, ArchiveError> {
    let tmp = TempDir::new().expect("tempdir");
    let path: PathBuf = tmp.path().join(name);
    fs::write(&path, raw).expect("write");
    declared_total(&ExtractRequest::new(&path, tmp.path()), format)
}

#[test]
fn rar_headers_give_the_declared_size() {
    let five = rar5(&[
        [vint(1), vint(0), vint(0)].concat(),
        rar5_file(0, 0, 5_000_000_000),
        // The rest of a file from an earlier volume was counted there.
        rar5_file(0x0008, 0, 700),
        rar5_file(0, 0, 11),
        [vint(5), vint(0), vint(0)].concat(),
    ]);
    assert_eq!(
        declared("a.rar", &five, ArchiveFormat::Rar).expect("rar 5"),
        Some(5_000_000_011)
    );
    let four = rar4(&[
        (0x73, 0, vec![0; 6]),
        (0x74, 0x0100, rar4_file(5_000_000_000)),
        (0x74, 0x0101, rar4_file(9)),
        (0x7b, 0, Vec::new()),
    ]);
    assert_eq!(
        declared("a.rar", &four, ArchiveFormat::Rar).expect("rar 4"),
        Some(5_000_000_000)
    );
}

#[test]
fn sizes_that_overflow_are_refused() {
    let raw = rar5(&[rar5_file(0, 0, u64::MAX), rar5_file(0, 0, 2)]);
    let err = declared("a.rar", &raw, ArchiveFormat::Rar).expect_err("overflow");
    assert!(matches!(err, ArchiveError::Corrupt(_)), "{err}");

    // The margin overflows too.
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("a.zip");
    fs::write(&path, zip64_with_sizes(&[u64::MAX - 5])).expect("write");
    let err = extract_archive(&request(&path, tmp.path(), u64::MAX)).expect_err("margin");
    assert!(matches!(err, ArchiveError::Corrupt(_)), "{err}");
    fs::write(&path, zip64_with_sizes(&[u64::MAX - 5, 6])).expect("write");
    let err = extract_archive(&request(&path, tmp.path(), u64::MAX)).expect_err("sum");
    assert!(matches!(err, ArchiveError::Corrupt(_)), "{err}");
    assert_eq!(entries(tmp.path()), 1, "only the archive is there");
}

/// Empty stored entries whose ZIP64 fields claim `sizes`.
fn zip64_with_sizes(sizes: &[u64]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (index, size) in sizes.iter().enumerate() {
        let name = [b'a' + u8::try_from(index).expect("few")];
        let mut extra = vec![1, 0, 16, 0];
        extra.extend(size.to_le_bytes());
        extra.extend(0u64.to_le_bytes());
        let offset = u32::try_from(out.len()).expect("small");
        let common = |out: &mut Vec<u8>| {
            out.extend([45, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend(u32::MAX.to_le_bytes());
            out.extend(u32::MAX.to_le_bytes());
            out.extend(1u16.to_le_bytes());
            out.extend(20u16.to_le_bytes());
        };
        out.extend(b"PK\x03\x04");
        common(&mut out);
        out.extend(name);
        out.extend(&extra);
        central.extend(b"PK\x01\x02\x2d\x00");
        common(&mut central);
        central.extend([0u8; 10]);
        central.extend(offset.to_le_bytes());
        central.extend(name);
        central.extend(&extra);
    }
    let start = u32::try_from(out.len()).expect("small");
    let count = u16::try_from(sizes.len()).expect("few");
    out.extend(&central);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(u32::try_from(central.len()).expect("small").to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0u8; 2]);
    out
}

#[test]
fn formats_without_a_size_are_extracted_under_the_limits() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("a.tar.gz");
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        fs::File::create(&path).expect("create"),
        flate2::Compression::default(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_size(5);
    header.set_mode(0o644);
    builder
        .append_data(&mut header, "a.txt", &b"hello"[..])
        .expect("append");
    builder.into_inner().expect("tar").finish().expect("gzip");
    let dest = tmp.path().join("out");
    let req = request(&path, &dest, 0);
    assert_eq!(
        declared_total(&req, ArchiveFormat::TarGz).expect("total"),
        None
    );
    extract_archive(&req).expect("extracts");
    assert_eq!(fs::read(dest.join("a.txt")).expect("read"), b"hello");

    // Encrypted headers, an unknown RAR size and damage count as undeclared as well.
    for raw in [
        rar5(&[[vint(4), vint(0), vint(0)].concat()]),
        rar5(&[rar5_file(0, 0x0008, 5)]),
        rar4(&[(0x73, 0x0080, vec![0; 6])]),
        b"Rar!\x1a\x07\x01\x00\0\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff".to_vec(),
        b"nothing".to_vec(),
    ] {
        assert_eq!(
            declared("a.rar", &raw, ArchiveFormat::Rar).expect("undeclared"),
            None
        );
    }
}

#[test]
fn sevenz_and_plain_tar_declare_a_size() {
    let tmp = TempDir::new().expect("tempdir");
    let source = tmp.path().join("source.bin");
    fs::write(&source, vec![7u8; 70_000]).expect("write");
    let path = tmp.path().join("a.7z");
    sevenz_rust2::compress_to_path(&source, &path).expect("7z");
    let req = request(&path, tmp.path(), 64 * MIB);
    assert_eq!(
        declared_total(&req, ArchiveFormat::SevenZ).expect("total"),
        Some(70_000)
    );
    assert!(matches!(
        extract_archive(&req),
        Err(ArchiveError::InsufficientDiskSpace { .. })
    ));
    assert_eq!(
        declared("a.tar", &[0u8; 2048], ArchiveFormat::Tar).expect("tar"),
        Some(2048)
    );
}
