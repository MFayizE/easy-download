//! Hybrid piece-verified BitTorrent engine combining:
//! - BEP-3 peer wire (via `librqbit-peer-protocol`)
//! - `dm-net` HTTP/HTTPS tracker & BEP-15 UDP tracker discovery
//! - Native BEP-19 WebSeed racing with poisoned-mirror eviction
//! - Strict BEP-27 private-torrent isolation (`OD-5.4`)
//! - Default stop-seeding (`seed_ratio = 0.0`, `OD-5.4`)
//! - Fail-closed VPN kill-switch UDP policy (`T28`)
//! - Partial `selected_files` boundary pad isolation + unconditional OS MOTW (`T24`)

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dm_net::SecureHttpTransport;
use dm_net::connector::{dial_tcp_tuned, enforce_binding_policy};
use dm_platform::{NetworkBindingPolicy, NetworkInterface, OriginMetadata};
use dm_protocol::v1::{Http3Mode, ProxySpec};
use librqbit_core::hash_id::Id20;
use librqbit_peer_protocol::extended::PeerExtendedMessageIds;
use librqbit_peer_protocol::{Handshake, MAX_MSG_LEN, Message, Request as PeerRequest};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::torrent::layout::{PieceSpan, StagingPadGuard, build_layout, finalize_selected_files};
use crate::torrent::metadata::{TorrentError, TorrentMetadata, sha1_bytes};
use crate::torrent::tracker::{
    TrackerAnnounceRequest, TrackerError, announce_http_tracker,
    announce_udp_tracker_with_resolver, is_peer_ip_allowed,
};
use crate::torrent::webseed::{WebSeedClient, WebSeedError};

const DEFAULT_MAX_CONCURRENCY: usize = 4;
const HARD_MAX_CONCURRENCY: usize = 8;
const MAX_INFLIGHT_PIECE_BYTES: u64 = 32 * 1024 * 1024;
const PEER_BLOCK_SIZE: u32 = 16 * 1024;
const DEFAULT_PEER_TIMEOUT: Duration = Duration::from_secs(5);
/// Minimum spacing between in-download VPN kill-switch re-validations.
const KILL_SWITCH_RECHECK_INTERVAL: Duration = Duration::from_secs(1);

/// Most peers a [`PeerSnapshot`] lists (a swarm can be far larger; the view is for humans).
pub const MAX_SNAPSHOT_PEERS: usize = 256;

/// One peer in a [`PeerSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerSnap {
    pub addr: SocketAddr,
    /// Verified payload bytes received from this peer.
    pub bytes: u64,
    pub evicted: bool,
}

/// One BEP-19 web seed in a [`PeerSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSeedSnap {
    /// Host (and non-default port) only: the URL path may carry signed tokens.
    pub host: String,
    pub bytes: u64,
    pub evicted: bool,
}

/// Live swarm view published through [`TorrentDownloadConfig::snapshot`] while a download runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerSnapshot {
    /// Total peers known (may exceed `peers.len()`, which is capped at [`MAX_SNAPSHOT_PEERS`]).
    pub peer_count: u32,
    pub peers: Vec<PeerSnap>,
    pub webseeds: Vec<WebSeedSnap>,
    pub bytes_from_peers: u64,
    pub bytes_from_webseeds: u64,
}

/// Host (+ explicit port) of a web-seed URL, without scheme, userinfo, path or query.
#[must_use]
pub fn webseed_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
        .to_owned()
}

/// Network and privacy controls for a BitTorrent download.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct TorrentNetworkPolicy {
    pub bind_interface: Option<String>,
    pub vpn_kill_switch: bool,
    pub allow_private_network: bool,
    pub allow_lan_peers: bool,
    pub enable_dht: bool,
    pub enable_utp: bool,
    pub proxy: Option<ProxySpec>,
    pub http3_mode: Http3Mode,
}

impl Default for TorrentNetworkPolicy {
    fn default() -> Self {
        Self {
            bind_interface: None,
            vpn_kill_switch: false,
            allow_private_network: false,
            allow_lan_peers: false,
            enable_dht: true,
            enable_utp: true,
            proxy: None,
            http3_mode: Http3Mode::Auto,
        }
    }
}

/// Effective discovery flags after enforcing BEP-27 and VPN kill-switch rules.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveDiscoveryPolicy {
    pub dht_enabled: bool,
    pub pex_enabled: bool,
    pub lsd_enabled: bool,
    pub utp_enabled: bool,
    pub dht_disabled_reason: Option<&'static str>,
    pub utp_disabled_reason: Option<&'static str>,
}

/// Computes effective discovery & UDP transport permissions fail-closed.
///
/// - **BEP-27 (`OD-5.4`):** Private torrents (`info.private == Some(1)`)
///   unconditionally disable DHT, PEX, and LSD regardless of user config.
/// - **VPN kill-switch (`T28`):** When `vpn_kill_switch == true && bind_interface.is_some()`
///   and `prebound_udp_supported == false`, DHT and uTP are forced OFF so zero
///   unbound UDP packets ever leak onto the default route.
pub const fn compute_effective_discovery(
    is_private: bool,
    policy: &TorrentNetworkPolicy,
    prebound_udp_supported: bool,
) -> EffectiveDiscoveryPolicy {
    let dht_enabled = false;
    let mut pex_enabled = true;
    let mut lsd_enabled = true;
    let utp_enabled = false;
    let mut dht_disabled_reason =
        Some("deferred until upstream librqbit-dht drops unmaintained chrono (RUSTSEC-2026-0543)");
    let mut utp_disabled_reason =
        Some("deferred until upstream librqbit-utp upgrades ringbuf >= 0.5.2 (RUSTSEC-2026-0293)");

    if is_private {
        pex_enabled = false;
        lsd_enabled = false;
        dht_disabled_reason = Some("disabled by BEP-27 (private torrent)");
    }

    if policy.vpn_kill_switch && policy.bind_interface.is_some() && !prebound_udp_supported {
        if policy.enable_dht {
            dht_disabled_reason = Some(
                "disabled fail-closed: VPN kill-switch active and pre-bound NIC UDP hook unavailable",
            );
        }
        if policy.enable_utp {
            utp_disabled_reason = Some(
                "disabled fail-closed: VPN kill-switch active and pre-bound NIC UDP hook unavailable",
            );
        }
    }

    EffectiveDiscoveryPolicy {
        dht_enabled,
        pex_enabled,
        lsd_enabled,
        utp_enabled,
        dht_disabled_reason,
        utp_disabled_reason,
    }
}

/// Execution parameters for [`TorrentEngine::download`].
#[derive(Debug, Clone)]
pub struct TorrentDownloadConfig {
    pub network: TorrentNetworkPolicy,
    /// Optional subset of file indices to expose in `dest_dir`. Unselected neighbor
    /// bytes sharing a boundary piece go strictly into `.downdeck-bt-pad-<hash>.ddpart`.
    pub selected_files: Option<Vec<usize>>,
    /// Stop uploading immediately at `0.0` (default per `OD-5.4`).
    pub seed_ratio: f64,
    pub overwrite_existing: bool,
    pub max_concurrency: usize,
    pub origin_timestamp_secs: u64,
    /// Optional extra peer endpoints (still filtered by `allow_lan_peers`).
    pub extra_peers: Vec<SocketAddr>,
    pub peer_timeout: Duration,
    /// Resume mode: staged `.ddpart` pieces are re-hashed (SHA-1) and skipped when valid, so a
    /// paused / crashed transfer continues instead of restarting. Never trusts file length alone.
    pub resume: bool,
    /// When set, the engine publishes a live [`PeerSnapshot`] here (initial value after peer
    /// discovery, then after every verified / evicted source event).
    pub snapshot: Option<watch::Sender<PeerSnapshot>>,
}

impl Default for TorrentDownloadConfig {
    fn default() -> Self {
        Self {
            network: TorrentNetworkPolicy::default(),
            selected_files: None,
            seed_ratio: 0.0,
            overwrite_existing: false,
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
            origin_timestamp_secs: 0,
            extra_peers: Vec::new(),
            peer_timeout: DEFAULT_PEER_TIMEOUT,
            resume: false,
            snapshot: None,
        }
    }
}

/// Completion telemetry returned by [`TorrentEngine::download`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentDownloadReport {
    pub landed_files: Vec<PathBuf>,
    pub pieces_verified: u64,
    pub bytes_from_webseeds: u64,
    pub bytes_from_peers: u64,
    pub poisoned_webseeds: Vec<String>,
    pub ssrf_blocked_sources: Vec<String>,
    pub discovered_peers: usize,
    pub discovery_policy: EffectiveDiscoveryPolicy,
    pub stopped_seeding_immediately: bool,
}

/// Errors produced by [`TorrentEngine::download`].
#[derive(Debug, thiserror::Error)]
pub enum TorrentEngineError {
    #[error(transparent)]
    Metadata(#[from] TorrentError),
    #[error("all peers and webseeds exhausted for piece {piece_index}: {last_error}")]
    SourcesExhausted {
        piece_index: u32,
        last_error: String,
    },
    #[error("cancelled")]
    Cancelled,
    #[error("VPN kill-switch triggered: {0}")]
    KillSwitch(String),
    #[error("platform error: {0}")]
    Platform(#[from] dm_platform::PlatformError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone)]
enum Source {
    WebSeed { idx: usize, base_url: String },
    Peer(SocketAddr),
}

enum PieceResult {
    Verified {
        start: u64,
        bytes: Vec<u8>,
        source: Source,
    },
    PoisonedWebSeed {
        piece: PieceSpan,
        attempts: u32,
        ws_idx: usize,
        url: String,
    },
    PoisonedPeer {
        piece: PieceSpan,
        attempts: u32,
        peer: SocketAddr,
    },
    SsrfBlocked {
        piece: PieceSpan,
        attempts: u32,
        ws_idx: Option<usize>,
        peer: Option<SocketAddr>,
        source_label: String,
        reason: String,
    },
    Failed {
        piece: PieceSpan,
        attempts: u32,
        reason: String,
    },
    Cancelled,
}

/// Hybrid BitTorrent + native BEP-19 WebSeed coordinator.
pub struct TorrentEngine {
    transport: SecureHttpTransport,
}

impl TorrentEngine {
    pub const fn new(transport: SecureHttpTransport) -> Self {
        Self { transport }
    }

    #[allow(clippy::too_many_lines)]
    pub async fn download(
        &self,
        meta: &TorrentMetadata,
        dest_dir: &Path,
        cfg: TorrentDownloadConfig,
        cancel: CancellationToken,
    ) -> Result<TorrentDownloadReport, TorrentEngineError> {
        let layout = build_layout(meta, dest_dir, cfg.selected_files.as_deref())?;
        let binding_policy = NetworkBindingPolicy {
            bind_interface: cfg
                .network
                .bind_interface
                .as_deref()
                .and_then(NetworkInterface::from_setting),
            vpn_kill_switch: cfg.network.vpn_kill_switch,
        };
        // Fail-closed BEFORE any tracker announce (HTTP/UDP) or peer/webseed dial.
        let active_nic = enforce_binding_policy(&binding_policy)
            .map_err(|e| TorrentEngineError::KillSwitch(e.to_string()))?;
        let discovery_policy = compute_effective_discovery(meta.is_private, &cfg.network, false);
        let peer_id = generate_peer_id();

        let mut ssrf_blocked_sources = Vec::new();
        let mut poisoned_webseeds = Vec::new();
        let mut peers: Vec<SocketAddr> = Vec::new();
        let mut seen_peers: HashSet<SocketAddr> = HashSet::new();

        for &sa in &cfg.extra_peers {
            if is_peer_ip_allowed(sa.ip(), cfg.network.allow_lan_peers) && seen_peers.insert(sa) {
                peers.push(sa);
            }
        }

        // Tracker discovery (HTTP/HTTPS via dm-net; UDP BEP-15 skipped under kill-switch without pre-bound socket).
        let skip_udp_tracker = cfg.network.vpn_kill_switch && cfg.network.bind_interface.is_some();
        for tr_url in &meta.trackers {
            if cancel.is_cancelled() {
                return Err(TorrentEngineError::Cancelled);
            }
            let req = TrackerAnnounceRequest {
                url: tr_url.clone(),
                info_hash: meta.info_hash_v1,
                peer_id,
                port: 0,
                uploaded: 0,
                downloaded: 0,
                left: meta.total_length,
                event: Some("started"),
                allow_private_network: cfg.network.allow_private_network,
                allow_lan_peers: cfg.network.allow_lan_peers,
                proxy: cfg.network.proxy.clone(),
                http3_mode: cfg.network.http3_mode,
            };
            let res = if tr_url.starts_with("udp://") {
                if skip_udp_tracker {
                    continue;
                }
                announce_udp_tracker_with_resolver(
                    self.transport.resolver().as_ref(),
                    &req,
                    cancel.clone(),
                )
                .await
            } else {
                announce_http_tracker(&self.transport, &req, cancel.clone()).await
            };
            match res {
                Ok((found, _interval)) => {
                    for sa in found {
                        if seen_peers.insert(sa) {
                            peers.push(sa);
                        }
                    }
                }
                Err(TrackerError::SsrfBlocked(_)) => {
                    push_unique(&mut ssrf_blocked_sources, tr_url.clone());
                }
                Err(TrackerError::Cancelled) => return Err(TorrentEngineError::Cancelled),
                Err(err) => {
                    tracing::debug!(tracker = %tr_url, error = %err, "tracker announce failed");
                }
            }
        }

        let already_verified: Vec<bool> = if cfg.resume {
            let probe = layout.staged_probe();
            tokio::task::spawn_blocking(move || probe.verify())
                .await
                .map_err(|e| {
                    TorrentEngineError::Io(std::io::Error::other(format!("resume verify: {e}")))
                })?
        } else {
            Vec::new()
        };
        let needed: Vec<PieceSpan> = layout.pieces.iter().filter(|p| p.needed).cloned().collect();
        let total_needed = needed.len() as u64;
        let mut verified_count = 0u64;
        let mut queue: VecDeque<(PieceSpan, u32)> = VecDeque::with_capacity(needed.len());
        for p in needed {
            let done = already_verified
                .get(usize::try_from(p.index).unwrap_or(usize::MAX))
                .copied()
                .unwrap_or(false);
            if done {
                verified_count = verified_count.saturating_add(1);
            } else {
                queue.push_back((p, 0));
            }
        }
        let mut bytes_from_webseeds = 0u64;
        let mut bytes_from_peers = 0u64;
        let mut evicted_webseeds: HashSet<usize> = HashSet::new();
        let mut evicted_peers: HashSet<SocketAddr> = HashSet::new();
        let mut peer_bytes: HashMap<SocketAddr, u64> = HashMap::new();
        let mut webseed_bytes: Vec<u64> = vec![0; meta.webseeds.len()];
        let mut pad_guard: Option<StagingPadGuard> = None;

        let max_eff_conc = cfg.max_concurrency.clamp(1, HARD_MAX_CONCURRENCY).min(
            usize::try_from((MAX_INFLIGHT_PIECE_BYTES / meta.piece_length.max(1)).max(1))
                .unwrap_or(1),
        );
        let max_attempts =
            u32::try_from((meta.webseeds.len() + peers.len()).saturating_mul(2).max(4))
                .unwrap_or(u32::MAX);
        let mut rr_cursor = 0usize;
        let mut last_error = String::from("no reachable peers or webseeds");
        let mut in_flight: JoinSet<PieceResult> = JoinSet::new();

        let ws_client = WebSeedClient::new(
            self.transport.clone(),
            cfg.network.allow_private_network,
            cfg.network.proxy.clone(),
            cfg.network.http3_mode,
        );

        publish_snapshot(
            cfg.snapshot.as_ref(),
            &SwarmView {
                peers: &peers,
                evicted_peers: &evicted_peers,
                peer_bytes: &peer_bytes,
                webseeds: &meta.webseeds,
                evicted_webseeds: &evicted_webseeds,
                webseed_bytes: &webseed_bytes,
                bytes_from_peers,
                bytes_from_webseeds,
            },
        );
        let mut last_kill_switch_check = std::time::Instant::now();
        while verified_count < total_needed {
            if cancel.is_cancelled() {
                in_flight.abort_all();
                return Err(TorrentEngineError::Cancelled);
            }
            // Re-validate the armed kill-switch at most once per second before dialing more peers
            // (OS adapter enumeration is synchronous, so it runs on the blocking pool).
            if binding_policy.vpn_kill_switch
                && binding_policy.bind_interface.is_some()
                && last_kill_switch_check.elapsed() >= KILL_SWITCH_RECHECK_INTERVAL
            {
                last_kill_switch_check = std::time::Instant::now();
                let policy = binding_policy.clone();
                let verdict = tokio::task::spawn_blocking(move || enforce_binding_policy(&policy))
                    .await
                    .map_err(|e| {
                        TorrentEngineError::Io(std::io::Error::other(format!(
                            "kill-switch check: {e}"
                        )))
                    })?;
                if let Err(e) = verdict {
                    in_flight.abort_all();
                    return Err(TorrentEngineError::KillSwitch(e.to_string()));
                }
            }

            while in_flight.len() < max_eff_conc && !queue.is_empty() {
                let Some((piece, attempts)) = queue.pop_front() else {
                    break;
                };
                if attempts >= max_attempts {
                    in_flight.abort_all();
                    return Err(TorrentEngineError::SourcesExhausted {
                        piece_index: piece.index,
                        last_error,
                    });
                }
                let Some(src) = pick_source(
                    &meta.webseeds,
                    &evicted_webseeds,
                    &peers,
                    &evicted_peers,
                    &mut rr_cursor,
                ) else {
                    in_flight.abort_all();
                    return Err(TorrentEngineError::SourcesExhausted {
                        piece_index: piece.index,
                        last_error,
                    });
                };

                spawn_source_worker(
                    &mut in_flight,
                    src,
                    ws_client.clone(),
                    meta.clone(),
                    peer_id,
                    piece,
                    attempts.saturating_add(1),
                    cfg.network.allow_lan_peers,
                    cfg.peer_timeout,
                    active_nic.clone(),
                    cancel.clone(),
                );
            }

            let Some(join_res) = in_flight.join_next().await else {
                break;
            };
            let result = join_res.map_err(|e| {
                TorrentEngineError::Io(std::io::Error::other(format!("worker: {e}")))
            })?;

            let publish_after =
                !matches!(result, PieceResult::Failed { .. } | PieceResult::Cancelled);
            match result {
                PieceResult::Verified {
                    start,
                    bytes,
                    source,
                } => {
                    layout.write_verified_piece(start, &bytes, &mut pad_guard)?;
                    let len = bytes.len() as u64;
                    match source {
                        Source::WebSeed { idx, .. } => {
                            bytes_from_webseeds = bytes_from_webseeds.saturating_add(len);
                            if let Some(slot) = webseed_bytes.get_mut(idx) {
                                *slot = slot.saturating_add(len);
                            }
                        }
                        Source::Peer(addr) => {
                            bytes_from_peers = bytes_from_peers.saturating_add(len);
                            let slot = peer_bytes.entry(addr).or_insert(0);
                            *slot = slot.saturating_add(len);
                        }
                    }
                    verified_count = verified_count.saturating_add(1);
                }
                PieceResult::PoisonedWebSeed {
                    piece,
                    attempts,
                    ws_idx,
                    url,
                } => {
                    tracing::warn!(piece_index = piece.index, webseed = %url, "evicting poisoned BEP-19 webseed");
                    evicted_webseeds.insert(ws_idx);
                    push_unique(&mut poisoned_webseeds, url);
                    "webseed piece hash mismatch".clone_into(&mut last_error);
                    queue.push_front((piece, attempts));
                }
                PieceResult::PoisonedPeer {
                    piece,
                    attempts,
                    peer,
                } => {
                    tracing::warn!(piece_index = piece.index, %peer, "evicting poisoned BitTorrent peer");
                    evicted_peers.insert(peer);
                    last_error = format!("peer {peer} piece SHA-1 mismatch (evicted)");
                    queue.push_front((piece, attempts));
                }
                PieceResult::SsrfBlocked {
                    piece,
                    attempts,
                    ws_idx,
                    peer,
                    source_label,
                    reason,
                } => {
                    if let Some(idx) = ws_idx {
                        evicted_webseeds.insert(idx);
                    }
                    if let Some(addr) = peer {
                        evicted_peers.insert(addr);
                    }
                    push_unique(&mut ssrf_blocked_sources, source_label);
                    last_error = format!("SSRF blocked: {reason}");
                    queue.push_front((piece, attempts));
                }
                PieceResult::Failed {
                    piece,
                    attempts,
                    reason,
                } => {
                    last_error = reason;
                    queue.push_back((piece, attempts));
                }
                PieceResult::Cancelled => {
                    in_flight.abort_all();
                    return Err(TorrentEngineError::Cancelled);
                }
            }
            if publish_after {
                publish_snapshot(
                    cfg.snapshot.as_ref(),
                    &SwarmView {
                        peers: &peers,
                        evicted_peers: &evicted_peers,
                        peer_bytes: &peer_bytes,
                        webseeds: &meta.webseeds,
                        evicted_webseeds: &evicted_webseeds,
                        webseed_bytes: &webseed_bytes,
                        bytes_from_peers,
                        bytes_from_webseeds,
                    },
                );
            }
        }

        // OD-5.4: default seed_ratio == 0.0 stops immediately at 100% without seeding.
        let stopped_seeding_immediately = cfg.seed_ratio <= 0.0;

        let ts = if cfg.origin_timestamp_secs == 0 {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        } else {
            cfg.origin_timestamp_secs
        };
        let origin = OriginMetadata {
            host_url: meta.sanitized_origin_uri(),
            referrer_url: None,
            timestamp_secs: ts,
        };
        let landed_files =
            finalize_selected_files(&layout, &origin, cfg.overwrite_existing, &mut pad_guard)?;

        Ok(TorrentDownloadReport {
            landed_files,
            pieces_verified: verified_count,
            bytes_from_webseeds,
            bytes_from_peers,
            poisoned_webseeds,
            ssrf_blocked_sources,
            discovered_peers: peers.len(),
            discovery_policy,
            stopped_seeding_immediately,
        })
    }
}

/// Borrowed view of the engine's swarm bookkeeping.
struct SwarmView<'a> {
    peers: &'a [SocketAddr],
    evicted_peers: &'a HashSet<SocketAddr>,
    peer_bytes: &'a HashMap<SocketAddr, u64>,
    webseeds: &'a [String],
    evicted_webseeds: &'a HashSet<usize>,
    webseed_bytes: &'a [u64],
    bytes_from_peers: u64,
    bytes_from_webseeds: u64,
}

/// Publishes the current swarm view (no-op without a subscriber channel).
fn publish_snapshot(tx: Option<&watch::Sender<PeerSnapshot>>, v: &SwarmView<'_>) {
    let Some(tx) = tx else { return };
    let mut peers: Vec<PeerSnap> = v
        .peers
        .iter()
        .map(|addr| PeerSnap {
            addr: *addr,
            bytes: v.peer_bytes.get(addr).copied().unwrap_or(0),
            evicted: v.evicted_peers.contains(addr),
        })
        .collect();
    // Most useful first: peers that actually delivered data, then the rest.
    peers.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.addr.cmp(&b.addr)));
    let peer_count = u32::try_from(peers.len()).unwrap_or(u32::MAX);
    peers.truncate(MAX_SNAPSHOT_PEERS);
    let webseeds = v
        .webseeds
        .iter()
        .enumerate()
        .map(|(idx, url)| WebSeedSnap {
            host: webseed_host(url),
            bytes: v.webseed_bytes.get(idx).copied().unwrap_or(0),
            evicted: v.evicted_webseeds.contains(&idx),
        })
        .collect();
    tx.send_replace(PeerSnapshot {
        peer_count,
        peers,
        webseeds,
        bytes_from_peers: v.bytes_from_peers,
        bytes_from_webseeds: v.bytes_from_webseeds,
    });
}

fn pick_source(
    webseeds: &[String],
    evicted_ws: &HashSet<usize>,
    peers: &[SocketAddr],
    evicted_peers: &HashSet<SocketAddr>,
    cursor: &mut usize,
) -> Option<Source> {
    let mut active = Vec::with_capacity(webseeds.len() + peers.len());
    for (idx, url) in webseeds.iter().enumerate() {
        if !evicted_ws.contains(&idx) {
            active.push(Source::WebSeed {
                idx,
                base_url: url.clone(),
            });
        }
    }
    for &sa in peers {
        if !evicted_peers.contains(&sa) {
            active.push(Source::Peer(sa));
        }
    }
    if active.is_empty() {
        return None;
    }
    let choice = active[*cursor % active.len()].clone();
    *cursor = (*cursor).wrapping_add(1);
    Some(choice)
}

#[allow(clippy::too_many_arguments)]
fn spawn_source_worker(
    in_flight: &mut JoinSet<PieceResult>,
    source: Source,
    ws_client: WebSeedClient,
    meta: TorrentMetadata,
    peer_id: [u8; 20],
    piece: PieceSpan,
    attempts: u32,
    allow_lan_peers: bool,
    peer_timeout: Duration,
    active_nic: Option<NetworkInterface>,
    cancel: CancellationToken,
) {
    in_flight.spawn(async move {
        let Ok(piece_len) = usize::try_from(piece.length) else {
            return PieceResult::Failed {
                piece,
                attempts,
                reason: "piece length exceeds addressable memory".to_owned(),
            };
        };

        match source {
            Source::WebSeed { idx, base_url } => {
                match ws_client
                    .fetch_piece(
                        &base_url,
                        &meta,
                        piece.index,
                        piece.start,
                        piece_len,
                        piece.expected_sha1,
                        cancel,
                    )
                    .await
                {
                    Ok(bytes) => PieceResult::Verified {
                        start: piece.start,
                        bytes,
                        source: Source::WebSeed { idx, base_url },
                    },
                    Err(WebSeedError::HashMismatch { .. }) => PieceResult::PoisonedWebSeed {
                        piece,
                        attempts,
                        ws_idx: idx,
                        url: base_url,
                    },
                    Err(WebSeedError::SsrfBlocked(reason)) => PieceResult::SsrfBlocked {
                        piece,
                        attempts,
                        ws_idx: Some(idx),
                        peer: None,
                        source_label: base_url,
                        reason,
                    },
                    Err(WebSeedError::Cancelled) => PieceResult::Cancelled,
                    Err(err) => PieceResult::Failed {
                        piece,
                        attempts,
                        reason: err.to_string(),
                    },
                }
            }
            Source::Peer(addr) => {
                match tokio::time::timeout(
                    peer_timeout,
                    fetch_piece_from_peer(
                        addr,
                        meta.info_hash_v1,
                        peer_id,
                        piece.index,
                        piece_len,
                        piece.expected_sha1,
                        allow_lan_peers,
                        active_nic.as_ref(),
                        cancel,
                    ),
                )
                .await
                {
                    Ok(Ok(bytes)) => PieceResult::Verified {
                        start: piece.start,
                        bytes,
                        source: Source::Peer(addr),
                    },
                    Ok(Err(PeerFetchErr::Cancelled)) => PieceResult::Cancelled,
                    Ok(Err(PeerFetchErr::HashMismatch)) => PieceResult::PoisonedPeer {
                        piece,
                        attempts,
                        peer: addr,
                    },
                    Ok(Err(PeerFetchErr::SsrfBlocked(reason))) => PieceResult::SsrfBlocked {
                        piece,
                        attempts,
                        ws_idx: None,
                        peer: Some(addr),
                        source_label: addr.to_string(),
                        reason,
                    },
                    Ok(Err(PeerFetchErr::Other(reason))) => PieceResult::Failed {
                        piece,
                        attempts,
                        reason,
                    },
                    Err(_) => PieceResult::Failed {
                        piece,
                        attempts,
                        reason: format!("peer {addr} timed out"),
                    },
                }
            }
        }
    });
}

enum PeerFetchErr {
    Cancelled,
    HashMismatch,
    SsrfBlocked(String),
    Other(String),
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn fetch_piece_from_peer(
    addr: SocketAddr,
    info_hash: [u8; 20],
    peer_id: [u8; 20],
    piece_index: u32,
    piece_len: usize,
    expected_sha1: [u8; 20],
    allow_lan_peers: bool,
    active_nic: Option<&NetworkInterface>,
    cancel: CancellationToken,
) -> Result<Vec<u8>, PeerFetchErr> {
    if !is_peer_ip_allowed(addr.ip(), allow_lan_peers) {
        return Err(PeerFetchErr::SsrfBlocked(format!(
            "peer IP {} disallowed by SSRF/LAN policy",
            addr.ip()
        )));
    }
    let mut stream = tokio::select! {
        () = cancel.cancelled() => return Err(PeerFetchErr::Cancelled),
        res = dial_tcp_tuned(addr, active_nic, DEFAULT_PEER_TIMEOUT) => res.map_err(|e| PeerFetchErr::Other(e.to_string()))?,
    };

    // BEP-3 handshake via librqbit-peer-protocol
    let hs = Handshake::new(Id20::new(info_hash), Id20::new(peer_id));
    let mut hs_buf = [0u8; 68];
    let hs_len = hs.serialize_unchecked_len(&mut hs_buf);
    stream
        .write_all(&hs_buf[..hs_len])
        .await
        .map_err(|e| PeerFetchErr::Other(e.to_string()))?;

    let mut reply_buf = [0u8; 68];
    stream
        .read_exact(&mut reply_buf)
        .await
        .map_err(|e| PeerFetchErr::Other(e.to_string()))?;
    let (remote_hs, _) =
        Handshake::deserialize(&reply_buf).map_err(|e| PeerFetchErr::Other(e.to_string()))?;
    if remote_hs.info_hash.0 != info_hash {
        return Err(PeerFetchErr::Other("peer info_hash mismatch".to_owned()));
    }

    // Send Interested
    let mut out_buf = [0u8; 64];
    let ext_none = PeerExtendedMessageIds::default;
    let n = Message::Interested
        .serialize(&mut out_buf, &ext_none)
        .map_err(|e| PeerFetchErr::Other(e.to_string()))?;
    stream
        .write_all(&out_buf[..n])
        .await
        .map_err(|e| PeerFetchErr::Other(e.to_string()))?;

    let mut piece_data = vec![0u8; piece_len];
    let mut expected_blocks: std::collections::HashMap<u32, usize> =
        std::collections::HashMap::new();
    let mut fulfilled_blocks: HashSet<u32> = HashSet::new();
    let mut received_bytes = 0usize;
    let mut requests_sent = false;
    let mut frame_buf = Vec::new();
    let mut len_hdr = [0u8; 4];

    while received_bytes < piece_len {
        tokio::select! {
            () = cancel.cancelled() => return Err(PeerFetchErr::Cancelled),
            res = stream.read_exact(&mut len_hdr) => {
                res.map_err(|e| PeerFetchErr::Other(e.to_string()))?;
            }
        }
        let msg_len = u32::from_be_bytes(len_hdr) as usize;
        if msg_len == 0 {
            continue; // keep-alive
        }
        if msg_len > MAX_MSG_LEN + 64 {
            return Err(PeerFetchErr::Other(
                "peer frame exceeds MAX_MSG_LEN".to_owned(),
            ));
        }
        frame_buf.resize(4 + msg_len, 0);
        frame_buf[0..4].copy_from_slice(&len_hdr);
        stream
            .read_exact(&mut frame_buf[4..])
            .await
            .map_err(|e| PeerFetchErr::Other(e.to_string()))?;

        // BEP 10: `<length><20><extended id>` and a bencoded dictionary.
        if frame_buf.get(4) == Some(&20)
            && !super::numbers::numbers_fit(frame_buf.get(6..).unwrap_or(&[]))
        {
            return Err(PeerFetchErr::Other("a number is too large".to_owned()));
        }
        let (msg, _) = Message::deserialize(&frame_buf, &[])
            .map_err(|e| PeerFetchErr::Other(e.to_string()))?;
        match msg {
            Message::Unchoke => {
                if !requests_sent {
                    requests_sent = true;
                    let mut begin = 0u32;
                    let total_u32 = u32::try_from(piece_len)
                        .map_err(|_| PeerFetchErr::Other("piece exceeds u32".to_owned()))?;
                    while begin < total_u32 {
                        let req_len = total_u32.saturating_sub(begin).min(PEER_BLOCK_SIZE);
                        let req = Message::Request(PeerRequest {
                            index: piece_index,
                            begin,
                            length: req_len,
                        });
                        expected_blocks.insert(begin, req_len as usize);
                        let rn = req
                            .serialize(&mut out_buf, &ext_none)
                            .map_err(|e| PeerFetchErr::Other(e.to_string()))?;
                        stream
                            .write_all(&out_buf[..rn])
                            .await
                            .map_err(|e| PeerFetchErr::Other(e.to_string()))?;
                        begin = begin.saturating_add(req_len);
                    }
                }
            }
            Message::Piece(p) if p.index == piece_index => {
                let Some(&expected_len) = expected_blocks.get(&p.begin) else {
                    return Err(PeerFetchErr::Other(
                        "peer sent unexpected block offset".to_owned(),
                    ));
                };
                let start = p.begin as usize;
                let plen = p.len();
                if plen != expected_len || start.saturating_add(plen) > piece_len {
                    return Err(PeerFetchErr::Other(
                        "peer piece block length mismatch or out of bounds".to_owned(),
                    ));
                }
                if fulfilled_blocks.insert(p.begin) {
                    let mut tmp = vec![0u8; 8 + plen];
                    p.serialize_unchecked_len(&mut tmp);
                    piece_data[start..start + plen].copy_from_slice(&tmp[8..]);
                    received_bytes = received_bytes.saturating_add(plen);
                }
            }
            _ => {}
        }
    }

    let actual = sha1_bytes(&piece_data);
    if actual != expected_sha1 {
        return Err(PeerFetchErr::HashMismatch);
    }
    Ok(piece_data)
}

fn generate_peer_id() -> [u8; 20] {
    let mut id = [0u8; 20];
    id[0..8].copy_from_slice(b"-EZ0100-");
    let _ = aws_lc_rs::rand::fill(&mut id[8..]);
    id
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.iter().any(|existing| existing == &item) {
        list.push(item);
    }
}
