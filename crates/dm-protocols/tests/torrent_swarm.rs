//! The torrent engine against local peers, trackers, DHT nodes and proxies. Nothing here leaves
//! 127.0.0.1.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dm_net::{BandwidthPacer, SecureHttpTransport, TransportConfig};
use dm_protocol::v1::{Http3Mode, ProxyScheme};
use dm_protocols::torrent::metadata::sha1_bytes;
use dm_protocols::torrent::{
    MagnetLink, PeerSnapshot, ShareEnd, TorrentDetails, TorrentDownloadConfig,
    TorrentDownloadReport, TorrentEngine, TorrentEngineError, TorrentNetworkPolicy, TorrentPhase,
    parse_magnet_uri, parse_torrent_bytes,
};
use tempfile::TempDir;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

mod swarm;
use swarm::*;

// ---- The engine ----

fn engine() -> TorrentEngine {
    TorrentEngine::new(SecureHttpTransport::new(TransportConfig::default()).expect("transport"))
}

fn config(peers: &[SocketAddr]) -> TorrentDownloadConfig {
    TorrentDownloadConfig {
        network: TorrentNetworkPolicy {
            allow_private_network: true,
            allow_lan_peers: true,
            http3_mode: Http3Mode::Disabled,
            ..TorrentNetworkPolicy::default()
        },
        extra_peers: peers.to_vec(),
        // Never the public nodes.
        dht_nodes: Vec::new(),
        ..TorrentDownloadConfig::default()
    }
}

async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(100), work)
        .await
        .expect("this takes too long")
}

async fn fetch(
    magnet: &MagnetLink,
    cfg: &TorrentDownloadConfig,
) -> Result<TorrentDetails, TorrentEngineError> {
    let engine = engine();
    within(engine.fetch_metadata(magnet, cfg, CancellationToken::new())).await
}

/// Downloads everything, checks the files, and returns the report with the last snapshot.
async fn download(
    torrent: &Torrent,
    trackers: &[String],
    mut cfg: TorrentDownloadConfig,
) -> (TorrentDownloadReport, PeerSnapshot) {
    let dir = TempDir::new().expect("folder");
    let (tell, snapshot) = watch::channel(PeerSnapshot::default());
    cfg.snapshot = Some(tell);
    let meta = torrent.meta(trackers);
    let report = within(engine().download(&meta, dir.path(), cfg, CancellationToken::new()))
        .await
        .expect("download");
    let files: Vec<u8> = report
        .landed_files
        .iter()
        .flat_map(|path| std::fs::read(path).expect("file"))
        .collect();
    assert!(files == torrent.data, "the files are not the right ones");
    let last = snapshot.borrow().clone();
    assert_eq!(last.verified_bytes, torrent.data.len() as u64);
    assert_eq!(last.total_bytes, torrent.data.len() as u64);
    (report, last)
}

fn is_evicted(snapshot: &PeerSnapshot, addr: SocketAddr) -> bool {
    let peer = snapshot.peers.iter().find(|peer| peer.addr == addr);
    peer.expect("known peer").evicted
}

// ---- Loading ----

#[tokio::test]
async fn many_pieces_come_over_one_connection() {
    let torrent = Torrent::new(&[100 * 40 * KIB + 7], 40 * KIB, false);
    let peer = Peer::new(&torrent).start().await;
    let (report, last) = download(&torrent, &[], config(&[peer.addr])).await;
    assert_eq!(peer.seen.connections(), 1);
    assert_eq!(report.pieces_verified, 101);
    assert_eq!(report.bytes_from_peers, torrent.data.len() as u64);
    assert_eq!(last.peers[0].bytes, torrent.data.len() as u64);
    assert_eq!(last.phase, TorrentPhase::Downloading);
    assert_eq!(report.uploaded_bytes, 0);
}

#[tokio::test]
async fn peers_with_different_pieces_complete_each_other() {
    let torrent = Torrent::new(&[41 * 32 * KIB], 32 * KIB, false);
    let mut even = Peer::new(&torrent);
    let mut odd = even.clone();
    for at in 0..torrent.pieces() {
        even.have[at] = at % 2 == 0;
        odd.have[at] = at % 2 == 1;
    }
    let (even, odd) = (even.start().await, odd.start().await);
    let (_, last) = download(&torrent, &[], config(&[even.addr, odd.addr])).await;
    let of = |addr| {
        last.peers
            .iter()
            .find(|peer| peer.addr == addr)
            .expect("peer")
            .bytes
    };
    assert_eq!(of(even.addr), 21 * 32 * KIB as u64);
    assert_eq!(of(odd.addr), 20 * 32 * KIB as u64);
}

#[tokio::test]
async fn a_peer_that_chokes_or_leaves_is_used_again() {
    let torrent = Torrent::new(&[60 * 32 * KIB], 32 * KIB, false);
    let mut chokes = Peer::new(&torrent);
    chokes.chokes_after = 7;
    chokes.have[..30].fill(false);
    let mut leaves = Peer::new(&torrent);
    leaves.leaves_after = 25;
    leaves.have[30..].fill(false);
    let (chokes, leaves) = (chokes.start().await, leaves.start().await);
    let (_, last) = download(&torrent, &[], config(&[chokes.addr, leaves.addr])).await;
    assert_eq!(chokes.seen.connections(), 1);
    assert!(leaves.seen.connections() >= 3);
    assert!(!is_evicted(&last, chokes.addr) && !is_evicted(&last, leaves.addr));
}

#[tokio::test]
async fn a_peer_with_wrong_blocks_is_found_and_never_called_again() {
    // One large piece, so that both give blocks of it.
    let torrent = Torrent::new(&[2 * 1024 * KIB], 2 * 1024 * KIB, false);
    let honest = Peer::new(&torrent).start().await;
    let mut liar = Peer::new(&torrent);
    liar.lies = true;
    let liar = liar.start().await;
    let (report, last) = download(&torrent, &[], config(&[liar.addr, honest.addr])).await;
    assert_eq!(report.bytes_from_peers, torrent.data.len() as u64);
    assert!(is_evicted(&last, liar.addr) || liar.seen.gave() == 0);
    assert!(!is_evicted(&last, honest.addr));
    assert_eq!(liar.seen.connections(), 1);
}

#[tokio::test]
async fn peers_that_break_the_rules_are_dropped_at_once() {
    let torrent = Torrent::new(&[9 * 32 * KIB], 32 * KIB, false);
    let piece = |index: u32, begin: u32, len: usize| {
        let head = [index.to_be_bytes(), begin.to_be_bytes()].concat();
        frame(7, &[head, vec![0; len]].concat())
    };
    let request = |numbers: [u32; 3]| frame(6, &numbers.map(u32::to_be_bytes).concat());
    let broken: Vec<Vec<u8>> = vec![
        vec![0xFF; 64],
        [&(32 * 1024 + 1u32).to_be_bytes()[..], &[7]].concat(),
        frame(4, &9u32.to_be_bytes()),
        frame(4, &[1, 2, 3]),
        frame(5, &[0xFF; 3]),
        [frame(5, &[0; 2]), frame(5, &[0; 2])].concat(),
        frame(1, &[1]),
        [frame(1, &[]), frame(0, &[])].concat().repeat(200),
        piece(9, 0, BLOCK),
        piece(u32::MAX, u32::MAX, BLOCK),
        piece(0, 5, BLOCK),
        piece(0, 0, 100),
        request([0, 0, 1 << 20]),
        request([8, 32 * 1024 - 4, 5]),
        request([u32::MAX, u32::MAX, u32::MAX]),
    ];
    let harmless: Vec<Vec<u8>> = vec![
        extended(0, b"d1:mi99999999999999999999999999999999ee"),
        extended(0, b"d13:metadata_sizei-5e4:reqqi-1ee"),
        extended(UT_PEX, b"d5:added5:abcdee"),
        extended(99, b"nonsense"),
        extended(UT_METADATA, b"d8:msg_typei1e5:piecei0ee"),
        frame(77, &[1, 2, 3]),
        vec![0; 4],
    ];
    let (open_up, open) = watch::channel(false);
    let mut honest = Peer::new(&torrent);
    honest.open = open;
    let honest = honest.start().await;
    let mut addrs = vec![honest.addr];
    let mut bad = Vec::new();
    for says in broken {
        let mut peer = Peer::new(&torrent);
        peer.says = says;
        bad.push(peer.start().await);
    }
    let mut odd = Vec::new();
    for says in harmless {
        let mut peer = Peer::new(&torrent);
        peer.says = says;
        odd.push(peer.start().await);
    }
    addrs.extend(bad.iter().chain(&odd).map(|peer| peer.addr));
    let cfg = config(&addrs);
    let loads = download(&torrent, &[], cfg);
    let opens = async {
        for peer in &bad {
            until("the end of a bad peer", || {
                peer.seen.ended.load(Ordering::SeqCst) == 1
            })
            .await;
        }
        for peer in &odd {
            until("a call", || peer.seen.connections() == 1).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        for peer in &odd {
            assert_eq!(
                peer.seen.ended.load(Ordering::SeqCst),
                0,
                "it did nothing wrong"
            );
        }
        open_up.send_replace(true);
    };
    let ((_, last), ()) = tokio::join!(loads, opens);
    for (at, peer) in bad.iter().enumerate() {
        assert!(is_evicted(&last, peer.addr), "number {at}");
        assert_eq!(peer.seen.connections(), 1, "number {at}");
    }
    assert!(odd.iter().all(|peer| !is_evicted(&last, peer.addr)));
}

#[tokio::test]
async fn a_download_continues_with_the_pieces_that_are_there() {
    let torrent = Torrent::new(&[40 * 32 * KIB], 32 * KIB, false);
    let dir = TempDir::new().expect("folder");
    let mut half = Peer::new(&torrent);
    half.have[25..].fill(false);
    let half = half.start().await;
    let meta = torrent.meta(&[]);
    let (tell, mut snapshot) = watch::channel(PeerSnapshot::default());
    let mut cfg = config(&[half.addr]);
    cfg.resume = true;
    cfg.snapshot = Some(tell);
    let cancel = CancellationToken::new();
    let engine = engine();
    let stops = async {
        let wanted = 25 * 32 * KIB as u64;
        let all = snapshot.wait_for(|snapshot| snapshot.verified_bytes == wanted);
        assert_eq!(all.await.expect("snapshot").connected, 1);
        cancel.cancel();
    };
    let loads = engine.download(&meta, dir.path(), cfg.clone(), cancel.clone());
    let (ended, ()) = within(async { tokio::join!(loads, stops) }).await;
    assert!(matches!(ended, Err(TorrentEngineError::Cancelled)));

    let whole = Peer::new(&torrent).start().await;
    cfg.extra_peers = vec![whole.addr];
    let report = within(engine.download(&meta, dir.path(), cfg, CancellationToken::new()));
    let report = report.await.expect("download");
    assert_eq!(report.bytes_from_peers, 15 * 32 * KIB as u64);
    assert_eq!(report.pieces_verified, 40);
    assert!(std::fs::read(&report.landed_files[0]).expect("file") == torrent.data);
}

#[tokio::test]
async fn a_dead_web_seed_does_not_hold_up_the_peers() {
    let torrent = Torrent::new(&[20 * 32 * KIB], 32 * KIB, false);
    let peer = Peer::new(&torrent).start().await;
    let mut meta = torrent.meta(&[]);
    meta.webseeds = vec![format!("http://{}/data", nobody().await)];
    let dir = TempDir::new().expect("folder");
    let engine = engine();
    let cfg = config(&[peer.addr]);
    let report = within(engine.download(&meta, dir.path(), cfg, CancellationToken::new()));
    let report = report.await.expect("download");
    assert_eq!(report.bytes_from_peers, torrent.data.len() as u64);
    assert_eq!(report.bytes_from_webseeds, 0);
    assert_eq!(report.poisoned_webseeds, [""; 0]);

    // Without the peer, nothing is left to wait for.
    let dir = TempDir::new().expect("folder");
    let failed = within(engine.download(&meta, dir.path(), config(&[]), CancellationToken::new()));
    let failed = failed.await.expect_err("nobody has it");
    assert!(
        matches!(failed, TorrentEngineError::SourcesExhausted { .. }),
        "{failed:?}"
    );
}

// ---- Finding peers ----

#[test]
fn links_and_files_name_only_plain_addresses() {
    let torrent = Torrent::new(&[32 * KIB], 32 * KIB, false);
    let link = format!(
        "{}&x.pe=10.0.0.1:7&x.pe=host.example:7&x.pe=10.0.0.1&x.pe=[::1]:9&x.pe=10.0.0.1:99999",
        torrent.magnet()
    );
    let peers = parse_magnet_uri(&link).expect("link").peers;
    assert_eq!(
        peers.iter().map(ToString::to_string).collect::<Vec<_>>(),
        ["10.0.0.1:7", "[::1]:9"]
    );
    let many = format!("{}{}", torrent.magnet(), "&x.pe=10.0.0.1:7".repeat(999));
    assert!(parse_magnet_uri(&many).expect("link").peers.len() <= 32);

    let with_nodes = |nodes: &str| {
        let file = [
            b"d4:info",
            &torrent.info[..],
            b"5:nodes",
            nodes.as_bytes(),
            b"e",
        ]
        .concat();
        parse_torrent_bytes(&file)
            .expect("still a torrent")
            .dht_nodes
    };
    let nodes = "ll9:127.0.0.1i7eel6:a.b/@ci7eel1:ai0eel1:ai-1eel1:ai65536eel1:aei5e3:abcl1:bi6eee";
    assert_eq!(with_nodes(nodes), ["127.0.0.1:7", "b:6"]);
    assert_eq!(with_nodes("i5e"), [""; 0]);
    assert!(with_nodes(&format!("l{}e", "l1:ai7ee".repeat(999))).len() <= 32);
}

#[tokio::test]
async fn a_tracker_is_asked_again_until_it_names_a_peer() {
    let torrent = Torrent::new(&[3 * 32 * KIB], 32 * KIB, false);
    let peer = Peer::new(&torrent).start().await;
    let tracker = tracker(vec![Vec::new(), vec![peer.addr]]).await;
    download(&torrent, std::slice::from_ref(&tracker.url), config(&[])).await;
    until("the goodbye", || {
        tracker.asked.lock().expect("lock").len() >= 3
    })
    .await;
    let asked = tracker.asked.lock().expect("lock").clone();
    assert!(
        asked[0].contains("event=started") && asked[0].contains("port=1&"),
        "{asked:?}"
    );
    assert!(!asked[1].contains("event="), "{asked:?}");
    let last = asked.last().expect("question");
    assert!(
        last.contains("event=completed") && last.contains("left=0"),
        "{asked:?}"
    );
}

#[tokio::test]
async fn a_download_waits_while_a_tracker_may_still_help() {
    let torrent = Torrent::new(&[32 * KIB], 32 * KIB, false);
    let dead = [format!("http://{}/announce", nobody().await)];
    let dir = TempDir::new().expect("folder");
    let (tell, snapshot) = watch::channel(PeerSnapshot::default());
    let mut cfg = config(&[nobody().await]);
    cfg.peer_timeout = Duration::from_millis(200);
    cfg.snapshot = Some(tell);
    let cancel = CancellationToken::new();
    let (engine, meta) = (engine(), torrent.meta(&dead));
    let waits = engine.download(&meta, dir.path(), cfg, cancel.clone());
    tokio::pin!(waits);
    let early = tokio::time::timeout(Duration::from_secs(4), &mut waits).await;
    assert!(early.is_err(), "it ended: {early:?}");
    let seen = snapshot.borrow().clone();
    assert_eq!(
        (seen.phase, seen.connected),
        (TorrentPhase::LookingForPeers, 0)
    );
    cancel.cancel();
    let ended = within(waits).await;
    assert!(matches!(ended, Err(TorrentEngineError::Cancelled)));
}

#[tokio::test]
async fn pex_names_a_peer_with_the_missing_pieces() {
    let torrent = Torrent::new(&[10 * 32 * KIB], 32 * KIB, false);
    let hidden = Peer::new(&torrent).start().await;
    let mut known = Peer::new(&torrent);
    known.have[4..].fill(false);
    known.names = vec![hidden.addr];
    let known = known.start().await;
    let (report, _) = download(&torrent, &[], config(&[known.addr])).await;
    assert_eq!(hidden.seen.connections(), 1);
    assert_eq!(report.discovered_peers, 2);
}

#[tokio::test]
async fn a_dht_node_names_a_peer() {
    let torrent = Torrent::new(&[4 * 32 * KIB], 32 * KIB, false);
    let peer = Peer::new(&torrent).start().await;
    let (node, packets) = udp_node(peer.addr).await;
    let mut cfg = config(&[]);
    cfg.network.enable_dht = true;
    cfg.dht_nodes = vec![node.to_string()];
    let (report, _) = download(&torrent, &[], cfg).await;
    assert!(report.discovery_policy.dht_enabled);
    assert_eq!(packets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_private_torrent_uses_neither_pex_nor_dht() {
    let torrent = Torrent::new(&[10 * 32 * KIB], 32 * KIB, true);
    let stranger = Peer::new(&torrent).start().await;
    let (node, packets) = udp_node(stranger.addr).await;
    let mut known = Peer::new(&torrent);
    known.names = vec![stranger.addr];
    known.leaves_after = 11;
    let known = known.start().await;
    let mut cfg = config(&[known.addr]);
    cfg.network.enable_dht = true;
    cfg.dht_nodes = vec![node.to_string()];
    let (report, _) = download(&torrent, &[], cfg).await;
    assert!(!report.discovery_policy.dht_enabled && !report.discovery_policy.pex_enabled);
    assert!(known.seen.connections() >= 2);
    assert_eq!(stranger.seen.connections(), 0);
    assert_eq!(packets.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_armed_kill_switch_stops_everything_before_the_first_packet() {
    let torrent = Torrent::new(&[32 * KIB], 32 * KIB, false);
    let peer = Peer::new(&torrent).start().await;
    let tracker = tracker(vec![vec![peer.addr]]).await;
    let mut cfg = config(&[peer.addr]);
    cfg.network.bind_interface = Some("no-such-network-0".to_owned());
    cfg.network.vpn_kill_switch = true;
    cfg.seed_ratio = 1.0;
    let dir = TempDir::new().expect("folder");
    let path = dir.path().join("done");
    std::fs::write(&path, &torrent.data).expect("file");
    let (engine, meta) = (engine(), torrent.meta(std::slice::from_ref(&tracker.url)));
    let magnet = format!("{}&tr={}&x.pe={}", torrent.magnet(), tracker.url, peer.addr);
    let magnet = parse_magnet_uri(&magnet).expect("link");
    let cancel = CancellationToken::new;
    let loads = within(engine.download(&meta, dir.path(), cfg.clone(), cancel())).await;
    assert!(
        matches!(loads, Err(TorrentEngineError::KillSwitch(_))),
        "{loads:?}"
    );
    let details = within(engine.fetch_metadata(&magnet, &cfg, cancel())).await;
    assert!(
        matches!(details, Err(TorrentEngineError::KillSwitch(_))),
        "{details:?}"
    );
    let shares = within(engine.share(&meta, &[(0, path)], &cfg, cancel())).await;
    assert!(
        matches!(shares, Err(TorrentEngineError::KillSwitch(_))),
        "{shares:?}"
    );
    assert_eq!(peer.seen.connections(), 0);
    assert!(tracker.asked.lock().expect("lock").is_empty());
}

#[tokio::test]
async fn peers_are_reached_through_the_proxy_and_nothing_goes_over_udp() {
    let torrent = Torrent::new(&[20 * 32 * KIB], 32 * KIB, false);
    for scheme in [ProxyScheme::Socks5, ProxyScheme::Socks5h, ProxyScheme::Http] {
        let peer = Peer::new(&torrent).start().await;
        let (node, dht_packets) = udp_node(peer.addr).await;
        let (udp_tracker, tracker_packets) = udp_node(peer.addr).await;
        let (spec, connections) = proxy(scheme).await;
        let mut cfg = config(&[peer.addr]);
        cfg.network.proxy = Some(spec);
        cfg.network.enable_dht = true;
        cfg.dht_nodes = vec![node.to_string()];
        let trackers = [format!("udp://{udp_tracker}/announce")];
        download(&torrent, &trackers, cfg).await;
        assert_eq!(connections.load(Ordering::SeqCst), peer.seen.connections());
        assert_eq!(peer.seen.connections(), 1);
        assert_eq!(dht_packets.load(Ordering::SeqCst), 0);
        assert_eq!(tracker_packets.load(Ordering::SeqCst), 0);
    }
}

// ---- Magnet links ----

/// Details of three blocks. Nobody has the files.
fn many_pieces() -> Arc<Torrent> {
    let hashes = random_bytes(20 * 2000, 5);
    let mut info = format!("d6:lengthi{}e4:name4:data", 2000 * BLOCK).into_bytes();
    info.extend(format!("12:piece lengthi{BLOCK}e6:pieces{}:", hashes.len()).bytes());
    info.extend(&hashes);
    info.push(b'e');
    Arc::new(Torrent {
        data: Vec::new(),
        piece_len: BLOCK,
        hash: sha1_bytes(&info),
        info,
    })
}

#[tokio::test]
async fn magnet_details_come_from_a_peer_and_are_a_complete_torrent_file() {
    let torrent = many_pieces();
    let peer = Peer::new(&torrent).start().await;
    let tracker = tracker(vec![vec![peer.addr]]).await;
    let link = format!(
        "{}&tr={}&ws=http%3A%2F%2F127.0.0.1%3A9%2Fdata",
        torrent.magnet(),
        tracker.url
    );
    let magnet = parse_magnet_uri(&link).expect("link");
    let (tell, snapshot) = watch::channel(PeerSnapshot::default());
    let mut cfg = config(&[]);
    cfg.snapshot = Some(tell);
    let details = fetch(&magnet, &cfg).await.expect("details");
    let meta = parse_torrent_bytes(&details.torrent).expect("torrent file");
    assert_eq!(meta.info_hash_v1, torrent.hash);
    assert_eq!(meta.raw_info_bytes, torrent.info);
    assert_eq!(meta.trackers, magnet.trackers);
    assert_eq!(meta.webseeds, magnet.webseeds);
    assert_eq!(details.peers, [peer.addr]);
    assert_eq!(peer.seen.details_given.load(Ordering::SeqCst), 3);
    assert_eq!(snapshot.borrow().total_bytes, 0);
}

#[tokio::test]
async fn magnet_link_without_a_tracker_becomes_a_download() {
    let torrent = Torrent::new(&[90 * KIB, 200 * KIB], 32 * KIB, false);
    let peer = Peer::new(&torrent).start().await;
    let (node, _) = udp_node(peer.addr).await;
    let magnet = parse_magnet_uri(&torrent.magnet()).expect("link");
    let mut cfg = config(&[]);
    cfg.network.enable_dht = true;
    cfg.dht_nodes = vec![node.to_string()];
    let details = fetch(&magnet, &cfg).await.expect("details");
    let meta = parse_torrent_bytes(&details.torrent).expect("torrent file");
    // The peer is known now, so that the download need not search again.
    let dir = TempDir::new().expect("folder");
    let engine = engine();
    let cfg = config(&details.peers);
    let report = within(engine.download(&meta, dir.path(), cfg, CancellationToken::new()));
    let report = report.await.expect("download");
    assert_eq!(report.landed_files.len(), 2);
    let second = std::fs::read(&report.landed_files[1]).expect("file");
    assert!(second == torrent.data[90 * KIB..]);
}

#[tokio::test]
async fn magnet_details_that_are_wrong_or_too_large_are_refused() {
    let torrent = many_pieces();
    let mut wrong = Peer::new(&torrent);
    wrong.details[100] ^= 1;
    let mut large = Peer::new(&torrent);
    large.details_size = 16 * 1024 * KIB + 1;
    let mut empty = Peer::new(&torrent);
    empty.details_size = 0;
    let mut short = Peer::new(&torrent);
    short.details.truncate(2 * BLOCK + 3);
    let mut bad = Vec::new();
    for peer in [wrong, large, empty, short] {
        bad.push(peer.start().await);
    }
    let magnet = parse_magnet_uri(&torrent.magnet()).expect("link");
    let addrs: Vec<_> = bad.iter().map(|peer| peer.addr).collect();
    let (tell, snapshot) = watch::channel(PeerSnapshot::default());
    let mut cfg = config(&addrs);
    cfg.snapshot = Some(tell);
    // Nobody else can help.
    let failed = fetch(&magnet, &cfg).await;
    assert!(
        matches!(failed, Err(TorrentEngineError::NoDetails(_))),
        "{failed:?}"
    );
    assert!(
        addrs
            .iter()
            .all(|addr| is_evicted(&snapshot.borrow(), *addr))
    );
    assert!(bad.iter().all(|peer| peer.seen.connections() == 1));

    // With an honest peer it works, and the bad ones are not handed on.
    let honest = Peer::new(&torrent).start().await;
    cfg.extra_peers.push(honest.addr);
    let details = fetch(&magnet, &cfg).await;
    let details = details.expect("details");
    assert!(details.peers.contains(&honest.addr));
}

#[tokio::test]
async fn magnet_details_come_from_the_second_peer_when_the_first_gives_up() {
    let torrent = many_pieces();
    let mut half = Peer::new(&torrent);
    half.details_blocks = 1;
    let half = half.start().await;
    let whole = Peer::new(&torrent).start().await;
    let magnet = format!("{}&x.pe={}", torrent.magnet(), half.addr);
    let mut magnet = parse_magnet_uri(&magnet).expect("link");
    let tracker = tracker(vec![Vec::new(), vec![whole.addr]]).await;
    magnet.trackers = vec![tracker.url];
    let details = fetch(&magnet, &config(&[])).await;
    assert!(details.expect("details").peers.contains(&whole.addr));
    assert_eq!(half.seen.details_given.load(Ordering::SeqCst), 1);
    assert_eq!(whole.seen.details_given.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn magnet_details_can_be_cancelled_in_the_middle() {
    let torrent = many_pieces();
    // It says that it has the details, and then nothing more.
    let mut silent = Peer::new(&torrent);
    silent.says = extended(0, b"d1:md11:ut_metadatai200ee13:metadata_sizei40000ee");
    let silent = silent.start().await;
    let magnet = parse_magnet_uri(&torrent.magnet()).expect("link");
    let (tell, mut snapshot) = watch::channel(PeerSnapshot::default());
    let mut cfg = config(&[silent.addr]);
    cfg.snapshot = Some(tell);
    let cancel = CancellationToken::new();
    let engine = engine();
    let stops = async {
        let phase = |seen: &PeerSnapshot| seen.phase == TorrentPhase::FetchingDetails;
        assert!(snapshot.wait_for(phase).await.is_ok());
        cancel.cancel();
        Instant::now()
    };
    let fetches = async {
        let ended = engine.fetch_metadata(&magnet, &cfg, cancel.clone()).await;
        (ended, Instant::now())
    };
    let ((ended, at), cancelled) = within(async { tokio::join!(fetches, stops) }).await;
    assert!(matches!(ended, Err(TorrentEngineError::Cancelled)));
    assert!(at - cancelled < Duration::from_secs(3));
}

#[tokio::test]
async fn magnet_details_of_a_private_torrent_hand_on_no_strangers() {
    let torrent = Torrent::new(&[32 * KIB], 32 * KIB, true);
    let mut known = Peer::new(&torrent);
    known.names = vec![nobody().await];
    let known = known.start().await;
    let magnet = parse_magnet_uri(&torrent.magnet()).expect("link");
    let cfg = config(&[known.addr]);
    let details = fetch(&magnet, &cfg).await;
    assert_eq!(details.expect("details").peers, [known.addr]);
}

// ---- Sharing ----

struct Finished {
    _dir: TempDir,
    landed: Vec<(usize, PathBuf)>,
}

/// The files of a torrent under other names.
fn finished(torrent: &Torrent, files: &[usize]) -> Finished {
    let dir = TempDir::new().expect("folder");
    let mut at = 0;
    let mut landed = Vec::new();
    for (index, len) in files.iter().enumerate() {
        let path = dir.path().join(format!("moved ({index}).bin"));
        std::fs::write(&path, &torrent.data[at..at + len]).expect("file");
        landed.push((index, path));
        at += len;
    }
    Finished { _dir: dir, landed }
}

#[tokio::test]
async fn sharing_without_a_ratio_gives_nothing() {
    let torrent = Torrent::new(&[30 * 32 * KIB], 32 * KIB, false);
    let greedy = Peer::taker(&torrent, Takes::Always).start().await;
    let mut slow = Peer::new(&torrent);
    let (open_up, open) = watch::channel(false);
    slow.open = open;
    slow.leaves_after = 40;
    let slow = slow.start().await;
    let opens = async {
        until("a call", || greedy.seen.connections() > 0).await;
        open_up.send_replace(true);
    };
    let loads = download(&torrent, &[], config(&[greedy.addr, slow.addr]));
    let ((report, last), ()) = tokio::join!(loads, opens);
    assert_eq!((report.uploaded_bytes, last.uploaded_bytes), (0, 0));
    assert!(report.stopped_seeding_immediately);
    assert!(!greedy.seen.unchoked.load(Ordering::SeqCst));
    assert_eq!(greedy.seen.got_bytes(), 0);
    assert_eq!(greedy.seen.offered(), [0usize; 0]);

    // Afterwards, sharing ends before it calls anybody.
    let calls = greedy.seen.connections();
    let files = finished(&torrent, &[torrent.data.len()]);
    let shares = engine();
    let meta = torrent.meta(&[]);
    let cfg = config(&[greedy.addr]);
    let shares = shares.share(&meta, &files.landed, &cfg, CancellationToken::new());
    let report = within(shares).await.expect("share");
    assert_eq!(
        (report.uploaded_bytes, report.reason),
        (0, ShareEnd::RatioReached)
    );
    assert_eq!(greedy.seen.connections(), calls);
}

#[tokio::test]
async fn sharing_ends_when_the_ratio_is_reached() {
    let files = [50 * KIB, 0, 300 * KIB, 9 * KIB];
    let size = files.iter().sum::<usize>();
    let torrent = Torrent::new(&files, 32 * KIB, false);
    let on_disk = finished(&torrent, &files);
    let meta = torrent.meta(&[]);
    let taker = Peer::taker(&torrent, Takes::Politely).start().await;
    let (tell, snapshot) = watch::channel(PeerSnapshot::default());
    let mut cfg = config(&[taker.addr]);
    cfg.seed_ratio = 1.0;
    cfg.snapshot = Some(tell);
    let engine = engine();
    let report = within(engine.share(&meta, &on_disk.landed, &cfg, CancellationToken::new()));
    let report = report.await.expect("share");
    assert_eq!(report.reason, ShareEnd::RatioReached);
    assert_eq!(report.uploaded_bytes, size as u64);
    assert_eq!(taker.seen.got_bytes(), size);
    taker.seen.assert_right(&torrent);
    let last = snapshot.borrow().clone();
    assert_eq!(
        (last.phase, last.uploaded_bytes),
        (TorrentPhase::Sharing, size as u64)
    );
    assert_eq!(
        (last.verified_bytes, last.total_bytes),
        (size as u64, size as u64)
    );
    assert_eq!(last.peers[0].uploaded, size as u64);

    // What was uploaded before counts. A block is never cut, so it can be a little more.
    let taker = Peer::taker(&torrent, Takes::Politely).start().await;
    cfg.extra_peers = vec![taker.addr];
    cfg.uploaded_before = size as u64 - 20_000;
    let report = within(engine.share(&meta, &on_disk.landed, &cfg, CancellationToken::new()));
    let report = report.await.expect("share");
    assert_eq!(report.reason, ShareEnd::RatioReached);
    assert!((20_000..20_000 + BLOCK as u64).contains(&report.uploaded_bytes));
    cfg.uploaded_before = size as u64;
    let report = within(engine.share(&meta, &on_disk.landed, &cfg, CancellationToken::new()));
    assert_eq!(report.await.expect("share").uploaded_bytes, 0);
    assert_eq!(taker.seen.connections(), 1);
}

#[tokio::test]
async fn sharing_offers_only_pieces_that_are_complete_in_the_chosen_files() {
    // The second file starts and ends in the middle of a piece.
    let files = [40 * KIB, 100 * KIB, 60 * KIB];
    let torrent = Torrent::new(&files, 32 * KIB, false);
    let mut on_disk = finished(&torrent, &files);
    on_disk.landed.retain(|(index, _)| *index == 1);
    let meta = torrent.meta(&[]);
    let taker = Peer::taker(&torrent, Takes::Politely).start().await;
    let mut cfg = config(&[taker.addr]);
    cfg.seed_ratio = 5.0;
    let cancel = CancellationToken::new();
    let engine = engine();
    let shares = engine.share(&meta, &on_disk.landed, &cfg, cancel.clone());
    let stops = async {
        until("two pieces", || taker.seen.got_bytes() == 2 * 32 * KIB).await;
        cancel.cancel();
    };
    let (report, ()) = within(async { tokio::join!(shares, stops) }).await;
    let report = report.expect("a stopped share is no error");
    assert_eq!(report.reason, ShareEnd::Stopped);
    assert_eq!(report.uploaded_bytes, 2 * 32 * KIB as u64);
    // Pieces 1 and 4 also hold bytes of the neighbours.
    assert_eq!(taker.seen.offered(), [2, 3]);
    taker.seen.assert_right(&torrent);
}

#[tokio::test]
async fn sharing_ends_when_a_file_is_changed_or_gone() {
    let files = [8 * 32 * KIB, 8 * 32 * KIB];
    let torrent = Torrent::new(&files, 32 * KIB, false);
    let meta = torrent.meta(&[]);
    let engine = engine();
    let mut cfg = config(&[]);
    cfg.seed_ratio = 3.0;

    // Before the start: other bytes, another size, no file.
    for change in 0..3 {
        let taker = Peer::taker(&torrent, Takes::Politely).start().await;
        cfg.extra_peers = vec![taker.addr];
        let on_disk = finished(&torrent, &files);
        let path = &on_disk.landed[1].1;
        let mut bytes = std::fs::read(path).expect("file");
        match change {
            0 => bytes[70_000] ^= 1,
            1 => bytes.push(0),
            _ => std::fs::remove_file(path).expect("remove"),
        }
        if change < 2 {
            std::fs::write(path, bytes).expect("write");
        }
        let report = within(engine.share(&meta, &on_disk.landed, &cfg, CancellationToken::new()));
        let report = report.await.expect("share");
        assert_eq!(
            (report.uploaded_bytes, report.reason),
            (0, ShareEnd::FilesChanged)
        );
        assert_eq!(taker.seen.connections(), 0);
    }

    // While it is shared: the taker gets what is right, and never a wrong byte.
    let on_disk = finished(&torrent, &files);
    let (_, landed) = (&on_disk, on_disk.landed.clone());
    let pacer = Arc::new(BandwidthPacer::default());
    pacer.set_limit(Some(200_000));
    cfg.pacer = Some(pacer);
    let taker = Peer::taker(&torrent, Takes::Politely).start().await;
    cfg.extra_peers = vec![taker.addr];
    let changes = async {
        until("the first block", || taker.seen.got_bytes() > 0).await;
        let mut bytes = std::fs::read(&landed[1].1).expect("file");
        for byte in &mut bytes {
            *byte ^= 0x55;
        }
        std::fs::write(&landed[1].1, bytes).expect("write");
    };
    let shares = engine.share(&meta, &landed, &cfg, CancellationToken::new());
    let (report, ()) = within(async { tokio::join!(shares, changes) }).await;
    let report = report.expect("share");
    assert_eq!(report.reason, ShareEnd::FilesChanged);
    assert!(report.uploaded_bytes > 0);
    taker.seen.assert_right(&torrent);
}

#[tokio::test]
async fn sharing_starts_while_the_files_are_still_loaded() {
    let torrent = Torrent::new(&[40 * 32 * KIB], 32 * KIB, false);
    // One has the first half and wants the second. The other one has only that.
    let mut trades = Peer::taker(&torrent, Takes::Politely);
    trades.have[..20].fill(true);
    let trades = trades.start().await;
    let mut gives = Peer::new(&torrent);
    gives.have[..20].fill(false);
    let gives = gives.start().await;
    let mut cfg = config(&[trades.addr, gives.addr]);
    cfg.seed_ratio = 2.0;
    // Slow enough that the upload has begun before the last piece is there.
    let pacer = Arc::new(BandwidthPacer::default());
    pacer.set_limit(Some(1_000_000));
    cfg.pacer = Some(pacer);
    let (report, last) = download(&torrent, &[], cfg).await;
    assert!(report.uploaded_bytes > 0);
    assert!(!report.stopped_seeding_immediately);
    assert_eq!(last.uploaded_bytes, report.uploaded_bytes);
    assert!(trades.seen.got_bytes() > 0);
    assert!(trades.seen.offered().iter().all(|piece| *piece < 40));
    trades.seen.assert_right(&torrent);
}

/// Connects the peers that call it with each other: two of our own engines accept no
/// connections, so something has to stand between them.
async fn meeting_point() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("address");
    tokio::spawn(async move {
        let mut waiting: Option<TcpStream> = None;
        while let Ok((mut stream, _)) = listener.accept().await {
            if let Some(mut other) = waiting.take() {
                tokio::spawn(async move { copy_bidirectional(&mut stream, &mut other).await });
            } else {
                waiting = Some(stream);
            }
        }
    });
    addr
}

#[tokio::test]
async fn sharing_and_loading_between_two_of_our_own_engines() {
    let files = [700 * KIB, 5, 800 * KIB];
    let torrent = Torrent::new(&files, 64 * KIB, false);
    let size = files.iter().sum::<usize>() as u64;
    let on_disk = finished(&torrent, &files);
    let tracker = tracker(vec![vec![meeting_point().await]]).await;
    let trackers = [tracker.url.clone()];
    let mut cfg = config(&[]);
    cfg.peer_timeout = Duration::from_secs(30);
    cfg.seed_ratio = 1.0;
    let (engine, meta) = (engine(), torrent.meta(&trackers));
    let shares = engine.share(&meta, &on_disk.landed, &cfg, CancellationToken::new());
    let mut takes = cfg.clone();
    takes.seed_ratio = 0.0;
    let loads = download(&torrent, &trackers, takes);
    let both = Box::pin(async { tokio::join!(shares, loads) });
    let (given, (loaded, _)) = within(both).await;
    let given = given.expect("share");
    assert_eq!(
        (given.uploaded_bytes, given.reason),
        (size, ShareEnd::RatioReached)
    );
    assert_eq!(loaded.bytes_from_peers, size);
}

// ---- Speed ----

#[tokio::test]
async fn the_speed_limit_counts_in_both_directions() {
    let torrent = Torrent::new(&[32 * 32 * KIB], 32 * KIB, false);
    let pacer = Arc::new(BandwidthPacer::default());
    // A megabyte takes a second.
    pacer.set_limit(Some(1024 * KIB as u64));
    let least = Duration::from_millis(700);
    let peer = Peer::new(&torrent).start().await;
    let mut cfg = config(&[peer.addr]);
    cfg.pacer = Some(Arc::clone(&pacer));
    let start = Instant::now();
    download(&torrent, &[], cfg).await;
    assert!(start.elapsed() > least, "down in {:?}", start.elapsed());

    let on_disk = finished(&torrent, &[torrent.data.len()]);
    let taker = Peer::taker(&torrent, Takes::Politely).start().await;
    let mut cfg = config(&[taker.addr]);
    cfg.pacer = Some(pacer);
    cfg.seed_ratio = 1.0;
    let start = Instant::now();
    let (engine, meta) = (engine(), torrent.meta(&[]));
    let shares = engine.share(&meta, &on_disk.landed, &cfg, CancellationToken::new());
    let report = within(shares).await.expect("share");
    assert_eq!(report.uploaded_bytes, torrent.data.len() as u64);
    assert!(start.elapsed() > least, "up in {:?}", start.elapsed());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fast_peer_is_used_well() {
    let torrent = Torrent::new(&[64 * 1024 * KIB], 256 * KIB, false);
    let size = torrent.data.len() as u64;
    let peer = Peer::new(&torrent).start().await;
    let dir = TempDir::new().expect("folder");
    let (tell, mut snapshot) = watch::channel(PeerSnapshot::default());
    let mut cfg = config(&[peer.addr]);
    cfg.snapshot = Some(tell);
    let (engine, meta) = (engine(), torrent.meta(&[]));
    let start = Instant::now();
    let loads = async {
        let report = engine.download(&meta, dir.path(), cfg, CancellationToken::new());
        (report.await.expect("download"), start.elapsed())
    };
    // Until the last piece is checked and written. After that, the drive empties its cache.
    let watches = async {
        let all = snapshot.wait_for(|snapshot| snapshot.verified_bytes == size);
        assert!(all.await.is_ok());
        start.elapsed()
    };
    let ((report, landed), checked) = within(async { tokio::join!(loads, watches) }).await;
    let speed = |time: Duration| 64.0 / time.as_secs_f64();
    println!(
        "64 MiB from one local peer: {:.0} MiB/s checked and written, {:.0} MiB/s until landed",
        speed(checked),
        speed(landed)
    );
    assert_eq!(report.pieces_verified, 256);
    assert_eq!(peer.seen.connections(), 1);
    assert!(std::fs::read(&report.landed_files[0]).expect("file") == torrent.data);
    // Far below what any drive reaches: this only finds a pipeline that waits.
    assert!(speed(checked) > 1.0, "{checked:?}");
}
