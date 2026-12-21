use std::convert::Infallible;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use dm_net::{SecureHttpTransport, TransportConfig};
use dm_protocol::v1::Http3Mode;
use dm_protocols::metalink::{
    MAX_METALINK_BYTES, MAX_MIRRORS_PER_FILE, MetalinkError, MetalinkHashAlgo, MetalinkVersion,
    MultiMirrorSwarm, SwarmConfig, SwarmError, parse_metalink, parse_metalink_str,
};
use http::{HeaderMap, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use proptest::prelude::*;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

struct MockMirror {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    _task: tokio::task::JoinHandle<()>,
}

impl MockMirror {
    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.addr, path)
    }
}

fn parse_range(headers: &HeaderMap, total: usize) -> Option<(usize, usize)> {
    let raw = headers.get(http::header::RANGE)?.to_str().ok()?;
    let spec = raw.strip_prefix("bytes=")?;
    let (s, e) = spec.split_once('-')?;
    let start: usize = s.parse().ok()?;
    let end: usize = e.parse().ok()?;
    if start <= end && end < total {
        Some((start, end))
    } else {
        None
    }
}

async fn spawn_mock_mirror(payload: Vec<u8>, corrupt_range_starts: Vec<usize>) -> MockMirror {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&hits);
    let data = Arc::new(payload);
    let corrupt = Arc::new(corrupt_range_starts);

    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let hits_conn = Arc::clone(&hits_srv);
            let data_conn = Arc::clone(&data);
            let corrupt_conn = Arc::clone(&corrupt);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    hits_conn.fetch_add(1, Ordering::SeqCst);
                    let body_src = Arc::clone(&data_conn);
                    let corrupt_set = Arc::clone(&corrupt_conn);
                    async move {
                        let total = body_src.len();
                        let (status, mut slice, content_range) =
                            if let Some((start, end)) = parse_range(req.headers(), total) {
                                (
                                    StatusCode::PARTIAL_CONTENT,
                                    body_src[start..=end].to_vec(),
                                    Some((start, end, total)),
                                )
                            } else {
                                (StatusCode::OK, body_src.to_vec(), None)
                            };

                        let req_start = content_range.map_or(0, |(s, _, _)| s);
                        if corrupt_set.contains(&req_start) && !slice.is_empty() {
                            slice[0] ^= 0xFF;
                        }

                        let mut builder = Response::builder()
                            .status(status)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::CONTENT_LENGTH, slice.len().to_string());
                        if let Some((s, e, t)) = content_range {
                            builder = builder
                                .header(http::header::CONTENT_RANGE, format!("bytes {s}-{e}/{t}"));
                        }
                        Ok::<_, Infallible>(
                            builder.body(Full::new(Bytes::from(slice))).expect("resp"),
                        )
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    MockMirror {
        addr,
        hits,
        _task: task,
    }
}

fn make_fixture(piece_len: usize, num_pieces: usize) -> (Vec<u8>, Vec<String>, String) {
    let total = piece_len * num_pieces;
    let mut data = Vec::with_capacity(total);
    for i in 0..total {
        data.push(u8::try_from((i.wrapping_mul(31).wrapping_add(i / 257)) & 0xFF).expect("byte"));
    }
    let piece_hashes = data
        .chunks(piece_len)
        .map(|chunk| MetalinkHashAlgo::Sha256.compute_hex(chunk))
        .collect();
    let full_sha256 = MetalinkHashAlgo::Sha256.compute_hex(&data);
    (data, piece_hashes, full_sha256)
}

fn build_meta4(
    filename: &str,
    size: usize,
    full_sha256: &str,
    piece_len: usize,
    piece_hashes: &[String],
    mirrors: &[&str],
) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<metalink xmlns="urn:ietf:params:xml:ns:metalink">
  <file name="{filename}">
    <size>{size}</size>
    <hash type="md5">00000000000000000000000000000000</hash>
    <hash type="sha-256">{full_sha256}</hash>
    <pieces length="{piece_len}" type="sha-256">
"#
    );
    for h in piece_hashes {
        let _ = writeln!(xml, "      <hash>{h}</hash>");
    }
    xml.push_str("    </pieces>\n");
    for (idx, m) in mirrors.iter().enumerate() {
        let _ = writeln!(
            xml,
            "    <url priority=\"{}\" location=\"us\">{m}</url>",
            idx + 1
        );
    }
    xml.push_str("  </file>\n</metalink>\n");
    xml
}

#[test]
fn parses_rfc5854_meta4_with_priority_and_strongest_hash() {
    let sha256 = "a".repeat(64);
    let sha512 = "b".repeat(128);
    let md5 = "c".repeat(32);
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<metalink xmlns="urn:ietf:params:xml:ns:metalink">
  <file name="ubuntu-24.04.iso">
    <size>32768</size>
    <hash type="md5">{md5}</hash>
    <hash type="sha-256">{sha256}</hash>
    <hash type="sha-512">{sha512}</hash>
    <pieces length="16384" type="sha-256">
      <hash>{}</hash>
      <hash>{}</hash>
    </pieces>
    <url priority="20" location="de">https://de.example.org/ubuntu.iso</url>
    <url priority="5" location="us">https://us.example.org/ubuntu.iso</url>
    <url priority="1">ftp://ignored.example.org/ubuntu.iso</url>
    <url priority="2">https://user:pass@creds.example.org/ubuntu.iso</url>
    <url priority="3">file:///etc/passwd</url>
    <url priority="4">javascript:alert(1)</url>
  </file>
</metalink>"#,
        "1".repeat(64),
        "2".repeat(64)
    );

    let doc = parse_metalink_str(&xml).expect("valid meta4");
    assert_eq!(doc.version, MetalinkVersion::V4);
    assert_eq!(doc.files.len(), 1);
    let f = &doc.files[0];
    assert_eq!(f.name, "ubuntu-24.04.iso");
    assert_eq!(f.size, Some(32_768));
    assert_eq!(
        f.preferred_hash.as_ref().expect("preferred").algo,
        MetalinkHashAlgo::Sha512
    );
    assert_eq!(f.mirrors.len(), 2);
    assert_eq!(f.mirrors[0].url, "https://us.example.org/ubuntu.iso");
    assert_eq!(f.mirrors[1].url, "https://de.example.org/ubuntu.iso");
}

#[test]
fn parses_legacy_v3_metalink_with_preference_and_indexed_pieces() {
    let sha1 = "d".repeat(40);
    let p0 = "0".repeat(40);
    let p1 = "1".repeat(40);
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<metalink version="3.0" xmlns="http://www.metalinker.org/">
  <files>
    <file name="archive.tar.xz">
      <size>32768</size>
      <verification>
        <hash type="sha1">{sha1}</hash>
        <pieces length="16384" type="sha1">
          <hash piece="1">{p1}</hash>
          <hash piece="0">{p0}</hash>
        </pieces>
      </verification>
      <resources>
        <url type="http" preference="40">http://slow.example.org/archive.tar.xz</url>
        <url type="https" preference="95">https://fast.example.org/archive.tar.xz</url>
        <url type="ftp" preference="100">ftp://skip.example.org/archive.tar.xz</url>
      </resources>
    </file>
  </files>
</metalink>"#
    );

    let doc = parse_metalink_str(&xml).expect("valid v3");
    assert_eq!(doc.version, MetalinkVersion::V3);
    let f = &doc.files[0];
    assert_eq!(f.mirrors.len(), 2);
    assert_eq!(f.mirrors[0].url, "https://fast.example.org/archive.tar.xz");
    assert_eq!(f.mirrors[1].url, "http://slow.example.org/archive.tar.xz");
    let pieces = f.pieces.as_ref().expect("pieces");
    assert_eq!(pieces.hashes, vec![p0, p1]);
}

#[test]
fn rejects_oversized_xxe_billion_laughs_and_hostile_filenames() {
    let oversized = vec![b' '; MAX_METALINK_BYTES + 1];
    assert!(matches!(
        parse_metalink(&oversized),
        Err(MetalinkError::TooLarge(_))
    ));

    let xxe = r#"<?xml version="1.0"?>
<!DOCTYPE metalink [ <!ENTITY xxe SYSTEM "file:///etc/passwd"> ]>
<metalink xmlns="urn:ietf:params:xml:ns:metalink">
  <file name="ok.bin"><url>https://example.org/&xxe;</url></file>
</metalink>"#;
    assert!(matches!(
        parse_metalink_str(xxe),
        Err(MetalinkError::InvalidXml(_))
    ));

    let laughs = r#"<?xml version="1.0"?>
<!DOCTYPE lolz [
  <!ENTITY lol "lol">
  <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
  <!ENTITY lol3 "&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;">
]>
<metalink xmlns="urn:ietf:params:xml:ns:metalink">
  <file name="&lol3;.bin"><url>https://example.org/a</url></file>
</metalink>"#;
    assert!(matches!(
        parse_metalink_str(laughs),
        Err(MetalinkError::InvalidXml(_))
    ));

    for evil in [
        "../../evil.exe",
        "/etc/passwd",
        r"\\server\share\evil.dll",
        "foo:Zone.Identifier",
        "CON.txt",
        "nul",
        "LPT9.iso",
        "bad\u{202E}fdp.exe",
        "trailing.",
        "trailing ",
    ] {
        let xml = format!(
            r#"<metalink xmlns="urn:ietf:params:xml:ns:metalink"><file name="{evil}"><url>https://example.org/a</url></file></metalink>"#
        );
        assert!(
            parse_metalink_str(&xml).is_err(),
            "hostile filename `{evil}` must be rejected"
        );
    }
}

#[tokio::test]
async fn multi_mirror_swarm_downloads_across_three_mirrors_and_applies_motw() {
    let piece_len = 16 * 1024;
    let (data, piece_hashes, full_sha256) = make_fixture(piece_len, 6);

    let m1 = spawn_mock_mirror(data.clone(), vec![]).await;
    let m2 = spawn_mock_mirror(data.clone(), vec![]).await;
    let m3 = spawn_mock_mirror(data.clone(), vec![]).await;

    let u1 = m1.url("/file.bin");
    let u2 = m2.url("/file.bin");
    let u3 = m3.url("/file.bin");
    let xml = build_meta4(
        "swarm-output.bin",
        data.len(),
        &full_sha256,
        piece_len,
        &piece_hashes,
        &[&u1, &u2, &u3],
    );
    let doc = parse_metalink_str(&xml).expect("parse");

    let dir = TempDir::new().expect("tempdir");
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let swarm = MultiMirrorSwarm::new(
        transport,
        SwarmConfig {
            max_concurrency: 3,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
            ..SwarmConfig::default()
        },
    );

    let report = swarm
        .download(&doc.files[0], dir.path(), CancellationToken::new())
        .await
        .expect("swarm download");

    assert_eq!(report.total_bytes, data.len() as u64);
    assert_eq!(report.piece_count, 6);
    assert_eq!(report.poisoned_mirrors, Vec::<String>::new());
    assert_eq!(report.ssrf_blocked_mirrors, Vec::<String>::new());
    assert!(
        report.bytes_per_mirror.len() >= 2,
        "expected concurrent multi-mirror distribution, got {:?}",
        report.bytes_per_mirror
    );
    assert_eq!(std::fs::read(&report.final_path).expect("read"), data);
    #[cfg(windows)]
    {
        let ads = format!("{}:Zone.Identifier", report.final_path.display());
        let zone = std::fs::read_to_string(ads).expect("Zone.Identifier ADS present");
        assert!(zone.contains("ZoneId=3"));
    }
    #[cfg(target_os = "macos")]
    {
        let raw = dm_platform::read_origin_or_raw_motw(&report.final_path, None)
            .expect("read macOS quarantine xattr");
        assert!(raw.is_some(), "expected com.apple.quarantine xattr");
    }
}

#[tokio::test]
async fn poisoned_mirror_is_evicted_and_healthy_mirror_recovers_bit_exact() {
    let piece_len = 16 * 1024;
    let (data, piece_hashes, full_sha256) = make_fixture(piece_len, 4);

    // Mirror A corrupts pieces 0 and 1 (guarantees deterministic detection under any
    // round-robin/concurrency ordering); Mirror B serves clean bytes.
    let bad = spawn_mock_mirror(data.clone(), vec![0, piece_len]).await;
    let good = spawn_mock_mirror(data.clone(), vec![]).await;

    let bad_url = bad.url("/iso.bin");
    let good_url = good.url("/iso.bin");
    let xml = build_meta4(
        "recovered.bin",
        data.len(),
        &full_sha256,
        piece_len,
        &piece_hashes,
        &[&bad_url, &good_url],
    );
    let doc = parse_metalink_str(&xml).expect("parse");

    let dir = TempDir::new().expect("tempdir");
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let swarm = MultiMirrorSwarm::new(
        transport,
        SwarmConfig {
            max_concurrency: 2,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
            ..SwarmConfig::default()
        },
    );

    let report = swarm
        .download(&doc.files[0], dir.path(), CancellationToken::new())
        .await
        .expect("recovered download");

    assert_eq!(report.poisoned_mirrors, vec![bad_url]);
    assert_eq!(std::fs::read(&report.final_path).expect("read"), data);
    assert_eq!(
        MetalinkHashAlgo::Sha256.compute_hex(&std::fs::read(&report.final_path).expect("read")),
        full_sha256
    );
}

#[tokio::test]
async fn loopback_mirror_is_rejected_by_dm_net_ssrf_without_contacting_server() {
    let piece_len = 16 * 1024;
    let (data, piece_hashes, full_sha256) = make_fixture(piece_len, 2);
    let loopback = spawn_mock_mirror(data.clone(), vec![]).await;
    let loopback_url = loopback.url("/secret");
    let imds_url = "http://169.254.169.254/latest/meta-data/";
    let rfc1918_url = "http://10.0.0.1/internal.bin";

    let xml = build_meta4(
        "ssrf-test.bin",
        data.len(),
        &full_sha256,
        piece_len,
        &piece_hashes,
        &[&loopback_url, imds_url, rfc1918_url],
    );
    let doc = parse_metalink_str(&xml).expect("parse");

    let dir = TempDir::new().expect("tempdir");
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let swarm = MultiMirrorSwarm::new(
        transport,
        SwarmConfig {
            allow_private_network: false,
            http3_mode: Http3Mode::Disabled,
            ..SwarmConfig::default()
        },
    );

    let err = swarm
        .download(&doc.files[0], dir.path(), CancellationToken::new())
        .await
        .expect_err("loopback must be blocked by SSRF");
    assert!(matches!(err, SwarmError::AllMirrorsExhausted { .. }));
    assert!(
        err.to_string().contains("SSRF"),
        "expected SSRF error, got: {err}"
    );
    assert_eq!(
        loopback.hits.load(Ordering::SeqCst),
        0,
        "loopback mock server must never be contacted"
    );
}

proptest! {
    #[test]
    fn arbitrary_bytes_never_panic_and_valid_outputs_satisfy_invariants(input in proptest::collection::vec(any::<u8>(), 0..2048)) {
        if let Ok(doc) = parse_metalink(&input) {
            prop_assert!(!doc.files.is_empty());
            for f in &doc.files {
                prop_assert!(!f.name.is_empty());
                prop_assert!(!f.name.contains(".."));
                prop_assert!(!f.name.contains(':'));
                prop_assert!(!f.name.contains('\0'));
                prop_assert!(!f.mirrors.is_empty());
                prop_assert!(f.mirrors.len() <= MAX_MIRRORS_PER_FILE);
                for m in &f.mirrors {
                    prop_assert!(m.url.starts_with("http://") || m.url.starts_with("https://"));
                }
                if let Some(ref p) = f.pieces {
                    prop_assert!(!p.hashes.is_empty());
                    for h in &p.hashes {
                        prop_assert_eq!(h.len(), p.algo.expected_hex_len());
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Phase 6 M6.1: piece-verified resume
// ---------------------------------------------------------------------------------------------

fn resume_swarm(resume: bool, keep_partial: bool) -> MultiMirrorSwarm {
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    MultiMirrorSwarm::new(
        transport,
        SwarmConfig {
            max_concurrency: 2,
            allow_private_network: true,
            http3_mode: Http3Mode::Disabled,
            resume,
            keep_partial,
            ..SwarmConfig::default()
        },
    )
}

#[tokio::test]
async fn resume_reuses_verified_pieces_refetches_corrupt_ones_and_accepts_landed_file() {
    let piece_len = 16 * 1024;
    let (data, piece_hashes, full_sha256) = make_fixture(piece_len, 8);
    let mirror = spawn_mock_mirror(data.clone(), vec![]).await;
    let url = mirror.url("/r.bin");
    let xml = build_meta4(
        "r.bin",
        data.len(),
        &full_sha256,
        piece_len,
        &piece_hashes,
        &[&url],
    );
    let doc = parse_metalink_str(&xml).expect("parse");

    // A paused transfer left a same-sized `.edpart`: pieces 0,1,2 intact except 1 (bit-rot),
    // everything else zero-filled (never downloaded).
    let dir = TempDir::new().expect("tempdir");
    let part = dir.path().join("r.bin.edpart");
    let mut staged = vec![0u8; data.len()];
    staged[..3 * piece_len].copy_from_slice(&data[..3 * piece_len]);
    staged[piece_len + 5] ^= 0xFF;
    std::fs::write(&part, &staged).expect("stage");

    let hits_before = mirror.hits.load(Ordering::SeqCst);
    let report = resume_swarm(true, false)
        .download(&doc.files[0], dir.path(), CancellationToken::new())
        .await
        .expect("resumed download");
    assert_eq!(std::fs::read(&report.final_path).expect("final"), data);
    assert_eq!(report.total_bytes, data.len() as u64);
    let fetched_pieces: u64 = report.bytes_per_mirror.values().sum::<u64>() / piece_len as u64;
    assert_eq!(
        fetched_pieces, 6,
        "pieces 0 and 2 are reused; corrupt piece 1 and pieces 3..8 are fetched"
    );
    assert!(mirror.hits.load(Ordering::SeqCst) > hits_before);

    // The finished file is accepted by a repeated resume (verified) instead of `DestinationExists`.
    let again = resume_swarm(true, false)
        .download(&doc.files[0], dir.path(), CancellationToken::new())
        .await
        .expect("already-complete verified file");
    assert_eq!(again.total_bytes, data.len() as u64);

    // Without `resume` an existing destination is still a conflict.
    let err = resume_swarm(false, true)
        .download(&doc.files[0], dir.path(), CancellationToken::new())
        .await
        .expect_err("non-resume keeps the non-clobbering contract");
    assert!(matches!(err, SwarmError::DestinationExists(_)), "{err:?}");
}

#[tokio::test]
async fn keep_partial_preserves_edpart_on_cancel_but_default_discards_it() {
    let piece_len = 16 * 1024;
    let (data, piece_hashes, full_sha256) = make_fixture(piece_len, 4);
    let mirror = spawn_mock_mirror(data.clone(), vec![]).await;
    let url = mirror.url("/k.bin");
    let xml = build_meta4(
        "k.bin",
        data.len(),
        &full_sha256,
        piece_len,
        &piece_hashes,
        &[&url],
    );
    let doc = parse_metalink_str(&xml).expect("parse");

    for (keep, expect_left) in [(true, true), (false, false)] {
        let dir = TempDir::new().expect("tempdir");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = resume_swarm(false, keep)
            .download(&doc.files[0], dir.path(), cancel)
            .await
            .expect_err("pre-cancelled");
        assert!(matches!(err, SwarmError::Cancelled), "{err:?}");
        assert_eq!(
            dir.path().join("k.bin.edpart").exists(),
            expect_left,
            "keep_partial={keep}"
        );
    }
}
