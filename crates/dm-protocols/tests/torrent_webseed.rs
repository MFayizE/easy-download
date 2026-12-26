use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use dm_net::{SecureHttpTransport, TransportConfig};
use dm_protocol::v1::{Http3Mode, ProxyScheme, ProxySpec};
use dm_protocols::torrent::engine::compute_effective_discovery;
use dm_protocols::torrent::metadata::sha1_bytes;
use dm_protocols::torrent::{
    InfoHash, MAX_TORRENT_BYTES, MAX_TORRENT_FILES, TorrentDownloadConfig, TorrentEngine,
    TorrentError, TorrentNetworkPolicy, TrackerAnnounceRequest, announce_http_tracker,
    announce_udp_tracker, build_webseed_url, parse_magnet_uri, parse_torrent_bytes,
    percent_encode_path_segment, verify_bep9_info_dict,
};
use http::{HeaderMap, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use librqbit_core::hash_id::Id20;
use librqbit_peer_protocol::extended::PeerExtendedMessageIds;
use librqbit_peer_protocol::{Handshake, MAX_MSG_LEN, Message, Piece};
use proptest::prelude::*;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, UdpSocket};
use tokio_util::sync::CancellationToken;

fn benc_bytes(b: &[u8]) -> Vec<u8> {
    let mut out = format!("{}:", b.len()).into_bytes();
    out.extend_from_slice(b);
    out
}

fn benc_str(s: &str) -> Vec<u8> {
    benc_bytes(s.as_bytes())
}

fn benc_int(v: i64) -> Vec<u8> {
    format!("i{v}e").into_bytes()
}

fn benc_dict(entries: Vec<(&str, Vec<u8>)>) -> Vec<u8> {
    let mut sorted = entries;
    sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut out = vec![b'd'];
    for (k, v) in sorted {
        out.extend_from_slice(&benc_str(k));
        out.extend_from_slice(&v);
    }
    out.push(b'e');
    out
}

fn benc_list(items: Vec<Vec<u8>>) -> Vec<u8> {
    let mut out = vec![b'l'];
    for i in items {
        out.extend_from_slice(&i);
    }
    out.push(b'e');
    out
}

fn compute_pieces_v1(data: &[u8], piece_len: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in data.chunks(piece_len) {
        out.extend_from_slice(&sha1_bytes(chunk));
    }
    out
}

fn make_single_file_torrent(
    name: &str,
    data: &[u8],
    piece_len: usize,
    private: bool,
    trackers: &[&str],
    webseeds: &[&str],
) -> (Vec<u8>, Vec<u8>, [u8; 20]) {
    let mut info_entries = vec![
        ("length", benc_int(i64::try_from(data.len()).expect("len"))),
        ("name", benc_str(name)),
        (
            "piece length",
            benc_int(i64::try_from(piece_len).expect("pl")),
        ),
        ("pieces", benc_bytes(&compute_pieces_v1(data, piece_len))),
    ];
    if private {
        info_entries.push(("private", benc_int(1)));
    }
    let info_bytes = benc_dict(info_entries);
    let info_hash = sha1_bytes(&info_bytes);

    let mut root = vec![("info", info_bytes.clone())];
    if let Some(first) = trackers.first() {
        root.push(("announce", benc_str(first)));
    }
    if !webseeds.is_empty() {
        let list = webseeds.iter().map(|w| benc_str(w)).collect();
        root.push(("url-list", benc_list(list)));
    }
    (benc_dict(root), info_bytes, info_hash)
}

fn make_multi_file_torrent(
    root_name: &str,
    files: &[(&[&str], &[u8])],
    piece_len: usize,
    trackers: &[&str],
    webseeds: &[&str],
) -> Vec<u8> {
    let mut concat = Vec::new();
    let mut b_files = Vec::new();
    for (segs, body) in files {
        concat.extend_from_slice(body);
        let path_list = segs.iter().map(|s| benc_str(s)).collect();
        b_files.push(benc_dict(vec![
            ("length", benc_int(i64::try_from(body.len()).expect("len"))),
            ("path", benc_list(path_list)),
        ]));
    }
    let info = benc_dict(vec![
        ("files", benc_list(b_files)),
        ("name", benc_str(root_name)),
        (
            "piece length",
            benc_int(i64::try_from(piece_len).expect("pl")),
        ),
        ("pieces", benc_bytes(&compute_pieces_v1(&concat, piece_len))),
    ]);
    let mut root = vec![("info", info)];
    if let Some(first) = trackers.first() {
        root.push(("announce", benc_str(first)));
    }
    if !webseeds.is_empty() {
        let list = webseeds.iter().map(|w| benc_str(w)).collect();
        root.push(("url-list", benc_list(list)));
    }
    benc_dict(root)
}

fn make_pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| u8::try_from((i.wrapping_mul(37).wrapping_add(seed as usize)) & 0xFF).expect("u8"))
        .collect()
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

async fn spawn_http_file_server(
    routes: BTreeMap<String, Vec<u8>>,
    corrupt_path_prefix: Option<String>,
) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_s = Arc::clone(&hits);
    let table = Arc::new(routes);
    let corrupt = Arc::new(corrupt_path_prefix);

    let handle = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let h = Arc::clone(&hits_s);
            let tbl = Arc::clone(&table);
            let corr = Arc::clone(&corrupt);
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    h.fetch_add(1, Ordering::SeqCst);
                    let tbl = Arc::clone(&tbl);
                    let corr = Arc::clone(&corr);
                    async move {
                        let path = req.uri().path().to_owned();
                        let Some(data) = tbl.get(&path) else {
                            return Ok::<_, Infallible>(
                                Response::builder()
                                    .status(StatusCode::NOT_FOUND)
                                    .body(Full::new(Bytes::new()))
                                    .expect("404"),
                            );
                        };
                        let total = data.len();
                        let (status, mut body, cr) =
                            if let Some((s, e)) = parse_range(req.headers(), total) {
                                (
                                    StatusCode::PARTIAL_CONTENT,
                                    data[s..=e].to_vec(),
                                    Some((s, e, total)),
                                )
                            } else {
                                (StatusCode::OK, data.clone(), None)
                            };
                        if let Some(ref prefix) = *corr
                            && path.starts_with(prefix)
                            && !body.is_empty()
                        {
                            body[0] ^= 0xFF;
                        }
                        let mut b = Response::builder()
                            .status(status)
                            .header(http::header::ACCEPT_RANGES, "bytes")
                            .header(http::header::CONTENT_LENGTH, body.len().to_string());
                        if let Some((s, e, t)) = cr {
                            b = b.header(http::header::CONTENT_RANGE, format!("bytes {s}-{e}/{t}"));
                        }
                        Ok(b.body(Full::new(Bytes::from(body))).expect("resp"))
                    }
                });
                let _ = AutoServerBuilder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    (addr, hits, handle)
}

async fn spawn_mock_peer(
    info_hash: [u8; 20],
    payload: Vec<u8>,
    piece_len: usize,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind peer");
    let addr = listener.local_addr().expect("peer addr");
    let data = Arc::new(payload);

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let d = Arc::clone(&data);
            tokio::spawn(async move {
                let mut hs_in = [0u8; 68];
                if sock.read_exact(&mut hs_in).await.is_err() {
                    return;
                }
                let Ok((remote, _)) = Handshake::deserialize(&hs_in) else {
                    return;
                };
                if remote.info_hash.0 != info_hash {
                    return;
                }
                let hs_out = Handshake::new(Id20::new(info_hash), Id20::new([7u8; 20]));
                let mut hs_buf = [0u8; 68];
                let n = hs_out.serialize_unchecked_len(&mut hs_buf);
                if sock.write_all(&hs_buf[..n]).await.is_err() {
                    return;
                }
                // All pieces, then immediately Unchoke
                let pieces = d.len().div_ceil(piece_len);
                let have: Vec<u8> = (0..pieces.div_ceil(8))
                    .map(|at| {
                        if at * 8 + 8 <= pieces {
                            0xFF
                        } else {
                            !(0xFF >> (pieces % 8))
                        }
                    })
                    .collect();
                let len = u32::try_from(1 + have.len()).expect("len");
                let bitfield = [&len.to_be_bytes()[..], &[5], &have].concat();
                if sock.write_all(&bitfield).await.is_err() {
                    return;
                }
                let mut out = vec![0u8; MAX_MSG_LEN + 64];
                let ext = PeerExtendedMessageIds::default;
                let un = Message::Unchoke.serialize(&mut out, &ext).expect("unchoke");
                if sock.write_all(&out[..un]).await.is_err() {
                    return;
                }
                let mut hdr = [0u8; 4];
                let mut frame = Vec::new();
                while sock.read_exact(&mut hdr).await.is_ok() {
                    let len = u32::from_be_bytes(hdr) as usize;
                    if len == 0 {
                        continue;
                    }
                    frame.resize(4 + len, 0);
                    frame[0..4].copy_from_slice(&hdr);
                    if sock.read_exact(&mut frame[4..]).await.is_err() {
                        break;
                    }
                    let Ok((msg, _)) = Message::deserialize(&frame, &[]) else {
                        break;
                    };
                    if let Message::Request(r) = msg {
                        let start = (r.index as usize) * piece_len + (r.begin as usize);
                        let end = (start + r.length as usize).min(d.len());
                        if start < end {
                            let piece =
                                Message::Piece(Piece::from_data(r.index, r.begin, &d[start..end]));
                            if let Ok(pn) = piece.serialize(&mut out, &ext) {
                                let _ = sock.write_all(&out[..pn]).await;
                            }
                        }
                    }
                }
            });
        }
    });
    (addr, handle)
}

async fn spawn_mock_http_tracker(
    peer: SocketAddr,
) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind tracker");
    let addr = listener.local_addr().expect("tracker addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_s = Arc::clone(&hits);
    let mut compact = Vec::with_capacity(6);
    if let SocketAddr::V4(v4) = peer {
        compact.extend_from_slice(&v4.ip().octets());
        compact.extend_from_slice(&v4.port().to_be_bytes());
    }
    let body = benc_dict(vec![
        ("interval", benc_int(60)),
        ("peers", benc_bytes(&compact)),
    ]);

    let handle = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let h = Arc::clone(&hits_s);
            let b = body.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |_req: Request<Incoming>| {
                    h.fetch_add(1, Ordering::SeqCst);
                    let resp_body = b.clone();
                    async move {
                        Ok::<_, Infallible>(
                            Response::builder()
                                .status(StatusCode::OK)
                                .body(Full::new(Bytes::from(resp_body)))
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
    (addr, hits, handle)
}

async fn spawn_mock_udp_tracker(
    peer: SocketAddr,
) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind udp");
    let addr = sock.local_addr().expect("udp addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_s = Arc::clone(&hits);
    let peer_v4 = match peer {
        SocketAddr::V4(v4) => v4,
        SocketAddr::V6(_) => panic!("ipv4 expected"),
    };

    let handle = tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        loop {
            let Ok((n, src)) = sock.recv_from(&mut buf).await else {
                break;
            };
            hits_s.fetch_add(1, Ordering::SeqCst);
            if n == 16 {
                let mut reply = [0u8; 16];
                reply[0..4].copy_from_slice(&0u32.to_be_bytes());
                reply[4..8].copy_from_slice(&buf[12..16]);
                reply[8..16].copy_from_slice(&0x1234_5678_9ABC_DEF0u64.to_be_bytes());
                let _ = sock.send_to(&reply, src).await;
            } else if n >= 98 {
                let mut reply = Vec::with_capacity(26);
                reply.extend_from_slice(&1u32.to_be_bytes());
                reply.extend_from_slice(&buf[12..16]);
                reply.extend_from_slice(&60u32.to_be_bytes()); // interval
                reply.extend_from_slice(&1u32.to_be_bytes()); // leechers
                reply.extend_from_slice(&1u32.to_be_bytes()); // seeders
                reply.extend_from_slice(&peer_v4.ip().octets());
                reply.extend_from_slice(&peer_v4.port().to_be_bytes());
                let _ = sock.send_to(&reply, src).await;
            }
        }
    });
    (addr, hits, handle)
}

#[test]
fn rejects_hostile_multifile_torrents_and_forged_bep9() {
    let oversized = vec![b'd'; MAX_TORRENT_BYTES + 1];
    assert!(matches!(
        parse_torrent_bytes(&oversized),
        Err(TorrentError::TooLarge(_))
    ));

    // Hostile paths: .., ADS :, CON.txt, BiDi, case-insensitive duplicate, symlink
    let piece_len = 16 * 1024;
    let body = make_pattern(piece_len, 1);
    for bad_seg in ["..", "foo:Zone.Identifier", "CON.txt", "a\u{202E}fdp.exe"] {
        let raw = make_multi_file_torrent("pkg", &[(&[bad_seg], &body)], piece_len, &[], &[]);
        assert!(
            parse_torrent_bytes(&raw).is_err(),
            "hostile segment `{bad_seg}` must fail closed"
        );
    }

    let dup = make_multi_file_torrent(
        "pkg",
        &[(&["Readme.txt"], &body), (&["readme.txt"], &body)],
        piece_len,
        &[],
        &[],
    );
    assert!(matches!(
        parse_torrent_bytes(&dup),
        Err(TorrentError::DuplicatePath(_))
    ));

    // > MAX_TORRENT_FILES rejected
    let many_files: Vec<Vec<u8>> = (0..=MAX_TORRENT_FILES)
        .map(|i| {
            benc_dict(vec![
                ("length", benc_int(0)),
                ("path", benc_list(vec![benc_str(&format!("f{i}"))])),
            ])
        })
        .collect();
    let too_many_info = benc_dict(vec![
        ("files", benc_list(many_files)),
        ("name", benc_str("many")),
        ("piece length", benc_int(16 * 1024)),
        ("pieces", benc_bytes(&[0u8; 20])),
    ]);
    let too_many = benc_dict(vec![("info", too_many_info)]);
    assert!(matches!(
        parse_torrent_bytes(&too_many),
        Err(TorrentError::TooManyFiles)
    ));

    // BEP-9 forged info dict mismatch
    let (_, info_bytes, valid_hash) =
        make_single_file_torrent("valid.bin", &body, piece_len, false, &[], &[]);
    let mut forged = info_bytes.clone();
    if let Some(last) = forged.last_mut() {
        *last ^= 0x01;
    }
    assert!(matches!(
        verify_bep9_info_dict(&InfoHash::V1(valid_hash), &forged),
        Err(TorrentError::InfoHashMismatch { .. })
    ));
    let verified = verify_bep9_info_dict(&InfoHash::V1(valid_hash), &info_bytes).expect("valid");
    assert_eq!(verified.info_hash_v1, valid_hash);

    // Magnet parsing (hex + base32 + btmh)
    let hex_ih = dm_storage::encode_hex_lower(&valid_hash);
    let m = parse_magnet_uri(&format!(
        "magnet:?xt=urn:btih:{hex_ih}&dn=test.iso&tr=https://tr.example.org/ann&tr=javascript:alert(1)&ws=https://cdn.example.org/test.iso"
    ))
    .expect("magnet");
    assert_eq!(m.info_hash_v1, Some(valid_hash));
    assert_eq!(m.trackers, vec!["https://tr.example.org/ann"]);
    assert_eq!(m.webseeds, vec!["https://cdn.example.org/test.iso"]);

    let b32 =
        parse_magnet_uri("magnet:?xt=urn:btih:MFRGGZDFMZTWQ2LKNNWG23TPOBYXE43U").expect("b32");
    assert!(b32.info_hash_v1.is_some());
}

#[test]
fn bep27_private_torrent_and_vpn_killswitch_disable_discovery_and_udp() {
    let policy = TorrentNetworkPolicy {
        bind_interface: Some("wg0".to_owned()),
        vpn_kill_switch: true,
        enable_dht: true,
        enable_utp: true,
        ..TorrentNetworkPolicy::default()
    };
    let private = compute_effective_discovery(true, &policy);
    assert!(!private.dht_enabled && !private.pex_enabled && !private.lsd_enabled);
    let reason = private.dht_disabled_reason.expect("reason");
    assert!(reason.contains("private"), "{reason}");

    let armed = compute_effective_discovery(false, &policy);
    assert!(!armed.dht_enabled && armed.pex_enabled);
    let reason = armed.dht_disabled_reason.expect("reason");
    assert!(reason.contains("kill-switch"), "{reason}");

    let open = TorrentNetworkPolicy {
        vpn_kill_switch: false,
        ..policy
    };
    let bound = compute_effective_discovery(false, &open);
    assert!(bound.dht_enabled && bound.pex_enabled);
    assert_eq!(bound.dht_disabled_reason, None);
    // There is neither local discovery nor uTP, whatever the settings say.
    assert!(!bound.lsd_enabled && !bound.utp_enabled);
    assert!(bound.utp_disabled_reason.is_some());

    let proxied = TorrentNetworkPolicy {
        proxy: Some(ProxySpec {
            scheme: ProxyScheme::Socks5,
            host: "127.0.0.1".to_owned(),
            port: 1080,
            username: None,
            password: None,
        }),
        ..open.clone()
    };
    let reason = compute_effective_discovery(false, &proxied).dht_disabled_reason;
    assert!(reason.is_some_and(|reason| reason.contains("proxy")));
    let off = TorrentNetworkPolicy {
        enable_dht: false,
        ..open
    };
    assert!(!compute_effective_discovery(false, &off).dht_enabled);
    // Public nodes are asked only when that is switched on.
    let default = TorrentNetworkPolicy::default();
    assert!(!compute_effective_discovery(false, &default).dht_enabled);
}

#[tokio::test]
async fn bep19_webseed_multifile_percent_encodes_evicts_poisoned_and_applies_motw() {
    let piece_len = 16 * 1024;
    let f0 = make_pattern(20_000, 3);
    let f1 = make_pattern(18_000, 9);

    let seg0 = ["my dir", "part #1 (alpha).bin"];
    let seg1 = ["second file.bin"];
    assert_eq!(
        percent_encode_path_segment("part #1 (alpha).bin"),
        "part%20%231%20%28alpha%29.bin"
    );
    let ws_url_check = build_webseed_url(
        "https://cdn.example.org/files",
        true,
        &[
            "bundle".to_owned(),
            "my dir".to_owned(),
            "part #1 (alpha).bin".to_owned(),
        ],
    )
    .expect("ws url");
    assert_eq!(
        ws_url_check,
        "https://cdn.example.org/files/bundle/my%20dir/part%20%231%20%28alpha%29.bin"
    );

    let mut routes = BTreeMap::new();
    routes.insert(
        "/files/bundle/my%20dir/part%20%231%20%28alpha%29.bin".to_owned(),
        f0.clone(),
    );
    routes.insert("/files/bundle/second%20file.bin".to_owned(), f1.clone());

    let (bad_addr, _bh, _bt) =
        spawn_http_file_server(routes.clone(), Some("/files/".to_owned())).await;
    let (good_addr, _gh, _gt) = spawn_http_file_server(routes, None).await;
    let bad_ws = format!("http://{bad_addr}/files/");
    let good_ws = format!("http://{good_addr}/files/");

    let raw = make_multi_file_torrent(
        "bundle",
        &[(&seg0[..], &f0), (&seg1[..], &f1)],
        piece_len,
        &[],
        &[&bad_ws, &good_ws],
    );
    let meta = parse_torrent_bytes(&raw).expect("parse multi");

    let dir = TempDir::new().expect("tempdir");
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let engine = TorrentEngine::new(transport);
    let cfg = TorrentDownloadConfig {
        network: TorrentNetworkPolicy {
            allow_private_network: true,
            allow_lan_peers: true,
            http3_mode: Http3Mode::Disabled,
            ..TorrentNetworkPolicy::default()
        },
        ..TorrentDownloadConfig::default()
    };

    let report = engine
        .download(&meta, dir.path(), cfg, CancellationToken::new())
        .await
        .expect("webseed download");

    assert_eq!(report.poisoned_webseeds, vec![bad_ws]);
    assert!(report.stopped_seeding_immediately);
    assert_eq!(report.landed_files.len(), 2);
    assert_eq!(std::fs::read(&report.landed_files[0]).expect("f0"), f0);
    assert_eq!(std::fs::read(&report.landed_files[1]).expect("f1"), f1);

    #[cfg(windows)]
    for p in &report.landed_files {
        let ads = format!("{}:Zone.Identifier", p.display());
        let zone = std::fs::read_to_string(ads).expect("Zone.Identifier ADS");
        assert!(zone.contains("ZoneId=3"));
    }
    #[cfg(target_os = "macos")]
    for p in &report.landed_files {
        let raw_motw = dm_platform::read_origin_or_raw_motw(p, None).expect("read motw");
        assert!(raw_motw.is_some());
    }
}

#[tokio::test]
async fn hybrid_peer_http_udp_tracker_and_partial_selection_pad_isolation() {
    let piece_len = 16 * 1024;
    // File 0 (selected): 10 KiB; File 1 (UNSELECTED neighbor sharing piece 0!): 26 KiB.
    let f0 = make_pattern(10_000, 11);
    let f1 = make_pattern(26_000, 22);
    let mut full = f0.clone();
    full.extend_from_slice(&f1);

    let tmp_raw = make_multi_file_torrent(
        "split",
        &[(&["want.bin"], &f0), (&["skip.bin"], &f1)],
        piece_len,
        &[],
        &[],
    );
    let tmp_meta = parse_torrent_bytes(&tmp_raw).expect("tmp parse");
    let (peer_addr, _pt) = spawn_mock_peer(tmp_meta.info_hash_v1, full, piece_len).await;
    let (http_tr_addr, http_tr_hits, _ht) = spawn_mock_http_tracker(peer_addr).await;
    let (udp_tr_addr, udp_tr_hits, _ut) = spawn_mock_udp_tracker(peer_addr).await;

    let http_tr_url = format!("http://{http_tr_addr}/announce");
    let udp_tr_url = format!("udp://{udp_tr_addr}/announce");
    let raw = make_multi_file_torrent(
        "split",
        &[(&["want.bin"], &f0), (&["skip.bin"], &f1)],
        piece_len,
        &[&http_tr_url, &udp_tr_url],
        &[],
    );
    let meta = parse_torrent_bytes(&raw).expect("parse");

    // Verify UDP BEP-15 tracker directly returns our peer.
    let (udp_peers, _) = announce_udp_tracker(
        &TrackerAnnounceRequest {
            url: udp_tr_url,
            info_hash: meta.info_hash_v1,
            peer_id: [1u8; 20],
            port: 0,
            uploaded: 0,
            downloaded: 0,
            left: meta.total_length,
            event: Some("started"),
            allow_private_network: true,
            allow_lan_peers: true,
            proxy: None,
            http3_mode: Http3Mode::Disabled,
            nic: None,
        },
        CancellationToken::new(),
    )
    .await
    .expect("udp announce");
    assert_eq!(udp_peers, vec![peer_addr]);
    assert!(udp_tr_hits.load(Ordering::SeqCst) >= 2);

    let dir = TempDir::new().expect("tempdir");
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let engine = TorrentEngine::new(transport);
    let report = engine
        .download(
            &meta,
            dir.path(),
            TorrentDownloadConfig {
                network: TorrentNetworkPolicy {
                    allow_private_network: true,
                    allow_lan_peers: true,
                    http3_mode: Http3Mode::Disabled,
                    ..TorrentNetworkPolicy::default()
                },
                selected_files: Some(vec![0]),
                seed_ratio: 0.0,
                ..TorrentDownloadConfig::default()
            },
            CancellationToken::new(),
        )
        .await
        .expect("partial torrent download");

    assert!(http_tr_hits.load(Ordering::SeqCst) >= 1);
    assert!(report.bytes_from_peers > 0);
    assert!(report.stopped_seeding_immediately);
    assert_eq!(report.landed_files.len(), 1);
    assert_eq!(
        std::fs::read(&report.landed_files[0]).expect("want.bin"),
        f0
    );
    assert!(
        !dir.path().join("split").join("skip.bin").exists(),
        "unselected neighbor file MUST never appear in dest_dir"
    );
    let pad_path = dir
        .path()
        .join(format!(".downdeck-bt-pad-{}.ddpart", meta.info_hash_hex()));
    assert!(
        !pad_path.exists(),
        "hidden pad file MUST be deleted on completion"
    );
}

#[tokio::test]
async fn tracker_and_webseed_refuse_loopback_ssrf_with_zero_hits() {
    let piece_len = 16 * 1024;
    let body = make_pattern(piece_len, 5);
    let mut routes = BTreeMap::new();
    routes.insert("/file.bin".to_owned(), body.clone());
    let (ws_addr, ws_hits, _wt) = spawn_http_file_server(routes, None).await;
    let (tr_addr, tr_hits, _tt) =
        spawn_mock_http_tracker(SocketAddr::from((Ipv4Addr::LOCALHOST, 6881))).await;

    let tr_url = format!("http://{tr_addr}/announce");
    let ws_url = format!("http://{ws_addr}/file.bin");
    let (raw, _, _) =
        make_single_file_torrent("ssrf.bin", &body, piece_len, false, &[&tr_url], &[&ws_url]);
    let meta = parse_torrent_bytes(&raw).expect("parse");

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let tr_err = announce_http_tracker(
        &transport,
        &TrackerAnnounceRequest {
            url: tr_url.clone(),
            info_hash: meta.info_hash_v1,
            peer_id: [2u8; 20],
            port: 0,
            uploaded: 0,
            downloaded: 0,
            left: meta.total_length,
            event: None,
            allow_private_network: false,
            allow_lan_peers: false,
            proxy: None,
            http3_mode: Http3Mode::Disabled,
            nic: None,
        },
        CancellationToken::new(),
    )
    .await;
    assert!(tr_err.is_err());

    let dir = TempDir::new().expect("tempdir");
    let engine = TorrentEngine::new(transport);
    let err = engine
        .download(
            &meta,
            dir.path(),
            TorrentDownloadConfig::default(),
            CancellationToken::new(),
        )
        .await;
    assert!(err.is_err());
    assert_eq!(ws_hits.load(Ordering::SeqCst), 0);
    assert_eq!(tr_hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn poisoned_or_failing_peer_terminates_cleanly_with_sources_exhausted() {
    let piece_len = 16 * 1024;
    let body = make_pattern(piece_len, 42);
    let mut poisoned = body.clone();
    poisoned[0] ^= 0xAA;

    let (raw, _, info_hash) =
        make_single_file_torrent("poison.bin", &body, piece_len, false, &[], &[]);
    let meta = parse_torrent_bytes(&raw).expect("parse");

    // 1. Poisoned peer serving corrupt SHA-1 piece is evicted cleanly.
    let (bad_peer, _bp) = spawn_mock_peer(info_hash, poisoned, piece_len).await;
    let dir = TempDir::new().expect("tempdir");
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let engine = TorrentEngine::new(transport.clone());
    let err = engine
        .download(
            &meta,
            dir.path(),
            TorrentDownloadConfig {
                network: TorrentNetworkPolicy {
                    allow_private_network: true,
                    allow_lan_peers: true,
                    http3_mode: Http3Mode::Disabled,
                    ..TorrentNetworkPolicy::default()
                },
                extra_peers: vec![bad_peer],
                peer_timeout: std::time::Duration::from_secs(2),
                ..TorrentDownloadConfig::default()
            },
            CancellationToken::new(),
        )
        .await
        .expect_err("poisoned peer must fail cleanly");
    assert!(
        err.to_string().contains("exhausted"),
        "expected SourcesExhausted, got: {err}"
    );
    assert!(
        !dir.path().join("poison.bin").exists(),
        "poisoned bytes must never land on disk"
    );

    // 2. Unreachable/failing peer increments retries and exits with SourcesExhausted (no infinite loop).
    let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let dead_addr = dead_listener.local_addr().expect("addr");
    drop(dead_listener);
    let err2 = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        engine.download(
            &meta,
            dir.path(),
            TorrentDownloadConfig {
                network: TorrentNetworkPolicy {
                    allow_private_network: true,
                    allow_lan_peers: true,
                    http3_mode: Http3Mode::Disabled,
                    ..TorrentNetworkPolicy::default()
                },
                extra_peers: vec![dead_addr],
                peer_timeout: std::time::Duration::from_millis(500),
                ..TorrentDownloadConfig::default()
            },
            CancellationToken::new(),
        ),
    )
    .await
    .expect("must not hang in infinite retry loop")
    .expect_err("dead peer must fail with SourcesExhausted");
    assert!(
        err2.to_string().contains("exhausted"),
        "expected SourcesExhausted, got: {err2}"
    );
}

proptest! {
    #[test]
    fn arbitrary_torrent_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
        if let Ok(meta) = parse_torrent_bytes(&data) {
            prop_assert!(!meta.files.is_empty());
            prop_assert!(!meta.piece_hashes_v1.is_empty());
            for f in &meta.files {
                prop_assert!(!f.relative_path.contains(".."));
                prop_assert!(!f.relative_path.contains(':'));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Phase 6 M6.1: dual-stack UDP tracker + piece-verified torrent resume
// ---------------------------------------------------------------------------------------------

/// Resolver returning a fixed address list (so a test can put an unreachable address first).
struct FixedResolver(Vec<SocketAddr>);

impl dm_core::traits::DnsResolver for FixedResolver {
    fn resolve<'a>(
        &'a self,
        _host: &'a str,
        _port: u16,
    ) -> dm_core::traits::BoxFuture<'a, Result<Vec<SocketAddr>, dm_core::error::NetError>> {
        let addrs = self.0.clone();
        Box::pin(async move { Ok(addrs) })
    }
}

#[tokio::test]
async fn udp_tracker_announce_tries_every_validated_address_not_just_the_first() {
    let peer = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 9), 6881));
    let (live_addr, live_hits, _live) = spawn_mock_udp_tracker(peer).await;

    // First candidate address accepts datagrams but never answers (a dead / filtered family).
    let dead = UdpSocket::bind("127.0.0.1:0").await.expect("bind dead");
    let dead_addr = dead.local_addr().expect("dead addr");
    let dead_hits = Arc::new(AtomicUsize::new(0));
    let dead_hits_s = Arc::clone(&dead_hits);
    let _dead_task = tokio::spawn(async move {
        let mut buf = [0u8; 512];
        while dead.recv_from(&mut buf).await.is_ok() {
            dead_hits_s.fetch_add(1, Ordering::SeqCst);
        }
    });

    let resolver = FixedResolver(vec![dead_addr, live_addr]);
    let req = TrackerAnnounceRequest {
        url: format!("udp://tracker.test:{}/announce", live_addr.port()),
        info_hash: [7u8; 20],
        peer_id: [8u8; 20],
        port: 0,
        uploaded: 0,
        downloaded: 0,
        left: 1,
        event: Some("started"),
        allow_private_network: true,
        allow_lan_peers: true,
        proxy: None,
        http3_mode: Http3Mode::Disabled,
        nic: None,
    };
    let (peers, interval) = dm_protocols::torrent::tracker::announce_udp_tracker_with_resolver(
        &resolver,
        &req,
        CancellationToken::new(),
    )
    .await
    .expect("announce must fall through to the second validated address");
    assert_eq!(peers, vec![peer]);
    assert_eq!(interval, Some(60));
    assert!(
        dead_hits.load(Ordering::SeqCst) >= 1,
        "the unreachable first address must actually have been tried"
    );
    assert!(
        live_hits.load(Ordering::SeqCst) >= 2,
        "connect + announce reached the live tracker"
    );
}

#[tokio::test]
async fn torrent_resume_skips_verified_staged_pieces_and_refetches_corrupt_ones() {
    let piece_len = 16 * 1024;
    let body = make_pattern(piece_len * 8, 5);
    let mut routes = BTreeMap::new();
    routes.insert("/res.bin".to_owned(), body.clone());
    let (ws_addr, ws_hits, _ws) = spawn_http_file_server(routes, None).await;
    let ws_url = format!("http://{ws_addr}/res.bin");
    let (raw, _, _) = make_single_file_torrent("res.bin", &body, piece_len, false, &[], &[&ws_url]);
    let meta = parse_torrent_bytes(&raw).expect("parse");

    // Stage pieces 0..3 as a paused transfer would have left them, then corrupt piece 1.
    let dir = TempDir::new().expect("tempdir");
    let layout = dm_protocols::torrent::build_layout(&meta, dir.path(), None).expect("layout");
    let mut pad = None;
    for i in 0..3usize {
        layout
            .write_verified_piece(
                (i * piece_len) as u64,
                &body[i * piece_len..(i + 1) * piece_len],
                &mut pad,
            )
            .expect("stage piece");
    }
    layout
        .write_verified_piece(piece_len as u64, &vec![0xEE; piece_len], &mut pad)
        .expect("corrupt piece 1");
    let probe = layout.staged_probe().verify();
    assert_eq!(
        probe,
        vec![true, false, true, false, false, false, false, false],
        "probe must accept only intact staged pieces"
    );

    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let engine = TorrentEngine::new(transport);
    let cfg = TorrentDownloadConfig {
        network: TorrentNetworkPolicy {
            allow_private_network: true,
            allow_lan_peers: true,
            http3_mode: Http3Mode::Disabled,
            ..TorrentNetworkPolicy::default()
        },
        resume: true,
        ..TorrentDownloadConfig::default()
    };
    let report = engine
        .download(&meta, dir.path(), cfg.clone(), CancellationToken::new())
        .await
        .expect("resumed download");
    assert_eq!(std::fs::read(&report.landed_files[0]).expect("final"), body);
    assert_eq!(report.pieces_verified, 8, "reused pieces count as verified");
    assert_eq!(
        report.bytes_from_webseeds,
        (6 * piece_len) as u64,
        "only the corrupt piece 1 and the 5 never-staged pieces may be fetched"
    );
    assert!(ws_hits.load(Ordering::SeqCst) >= 1);

    // Without `resume`, the same staged data is ignored and everything is fetched.
    let dir2 = TempDir::new().expect("tempdir2");
    let layout2 = dm_protocols::torrent::build_layout(&meta, dir2.path(), None).expect("layout2");
    let mut pad2 = None;
    layout2
        .write_verified_piece(0, &body[..piece_len], &mut pad2)
        .expect("stage");
    let transport2 = SecureHttpTransport::new(TransportConfig::default()).expect("transport2");
    let report2 = TorrentEngine::new(transport2)
        .download(
            &meta,
            dir2.path(),
            TorrentDownloadConfig {
                resume: false,
                ..cfg
            },
            CancellationToken::new(),
        )
        .await
        .expect("fresh download");
    assert_eq!(report2.bytes_from_webseeds, body.len() as u64);
}

#[tokio::test]
async fn engine_publishes_a_live_peer_and_webseed_snapshot_with_host_only_webseeds() {
    let piece_len = 16 * 1024;
    let body = make_pattern(piece_len * 6, 9);
    let mut routes = BTreeMap::new();
    routes.insert("/snap.bin".to_owned(), body.clone());
    let (ws_addr, _hits, _ws) = spawn_http_file_server(routes, None).await;
    // A path with a token-looking segment: the snapshot must expose the host only.
    let ws_url = format!("http://{ws_addr}/snap.bin");
    let (raw, _, _) =
        make_single_file_torrent("snap.bin", &body, piece_len, false, &[], &[&ws_url]);
    let meta = parse_torrent_bytes(&raw).expect("parse");
    let dir = TempDir::new().expect("tempdir");

    let (tx, rx) = tokio::sync::watch::channel(dm_protocols::torrent::PeerSnapshot::default());
    let cfg = TorrentDownloadConfig {
        network: TorrentNetworkPolicy {
            allow_private_network: true,
            allow_lan_peers: true,
            http3_mode: Http3Mode::Disabled,
            ..TorrentNetworkPolicy::default()
        },
        snapshot: Some(tx),
        ..TorrentDownloadConfig::default()
    };
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let report = TorrentEngine::new(transport)
        .download(&meta, dir.path(), cfg, CancellationToken::new())
        .await
        .expect("download");
    assert_eq!(std::fs::read(&report.landed_files[0]).expect("final"), body);

    let snap = rx.borrow().clone();
    assert_eq!(snap.bytes_from_webseeds, body.len() as u64);
    assert_eq!(snap.bytes_from_peers, 0);
    assert_eq!(snap.webseeds.len(), 1);
    assert_eq!(snap.webseeds[0].host, ws_addr.to_string(), "host only");
    assert_eq!(snap.webseeds[0].bytes, body.len() as u64);
    assert!(!snap.webseeds[0].evicted);
    assert!(!snap.webseeds[0].host.contains("snap.bin"));
    assert_eq!(snap.verified_bytes, body.len() as u64);
    assert_eq!(snap.total_bytes, body.len() as u64);
    assert_eq!((snap.connected, snap.uploaded_bytes), (0, 0));
    assert_eq!(snap.phase, dm_protocols::torrent::TorrentPhase::Downloading);
}

#[tokio::test]
async fn a_web_seed_and_a_peer_load_one_torrent_together() {
    let piece_len = 32 * 1024;
    let body = make_pattern(piece_len * 50 + 11, 3);
    let routes = BTreeMap::from([("/both.bin".to_owned(), body.clone())]);
    let (web, _hits, _web) = spawn_http_file_server(routes, None).await;
    let url = format!("http://{web}/both.bin");
    let (raw, _, hash) =
        make_single_file_torrent("both.bin", &body, piece_len, false, &[], &[&url]);
    let meta = parse_torrent_bytes(&raw).expect("parse");
    let (peer, _peer) = spawn_mock_peer(hash, body.clone(), piece_len).await;
    let dir = TempDir::new().expect("tempdir");
    let cfg = TorrentDownloadConfig {
        network: TorrentNetworkPolicy {
            allow_private_network: true,
            allow_lan_peers: true,
            http3_mode: Http3Mode::Disabled,
            ..TorrentNetworkPolicy::default()
        },
        extra_peers: vec![peer],
        ..TorrentDownloadConfig::default()
    };
    let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
    let report = TorrentEngine::new(transport)
        .download(&meta, dir.path(), cfg, CancellationToken::new())
        .await
        .expect("download");
    assert_eq!(std::fs::read(&report.landed_files[0]).expect("final"), body);
    let (webs, peers) = (report.bytes_from_webseeds, report.bytes_from_peers);
    assert!(webs > 0, "the web seed starts at once");
    assert_eq!(webs + peers, body.len() as u64, "every piece counts once");
}

#[test]
fn webseed_host_strips_scheme_userinfo_path_and_query() {
    use dm_protocols::torrent::webseed_host;
    assert_eq!(
        webseed_host("https://cdn.example.org/a/b?token=SECRET"),
        "cdn.example.org"
    );
    assert_eq!(
        webseed_host("http://user:pw@mirror.example:8080/x"),
        "mirror.example:8080"
    );
    assert_eq!(webseed_host("mirror.example/x"), "mirror.example");
}
