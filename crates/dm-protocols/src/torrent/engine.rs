//! The BitTorrent engine from the outside: what a transfer is told, what it reports, and the
//! three things it can do with a torrent. It loads files, fetches the details behind a magnet
//! link, and shares finished files. `swarm` does the work.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dm_core::error::NetError;
use dm_net::connector::enforce_binding_policy;
use dm_net::{BandwidthPacer, SecureHttpTransport};
use dm_platform::{NetworkBindingPolicy, NetworkInterface, OriginMetadata};
use dm_protocol::v1::{Http3Mode, ProxySpec};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::dht::DHT_START_NODES;
use super::layout::{StagedProbe, build_layout};
use super::magnet::torrent_file;
use super::metadata::{MagnetLink, TorrentError, TorrentMetadata, parse_torrent_bytes};
use super::swarm::{Disk, Goal, Outcome, Plan, Swarm, goal_of_ratio};

const DEFAULT_MAX_CONCURRENCY: usize = 4;
const DEFAULT_PEER_TIMEOUT: Duration = Duration::from_secs(5);

/// Most peers a [`PeerSnapshot`] lists (a swarm can be far larger; the view is for humans).
pub const MAX_SNAPSHOT_PEERS: usize = 256;

/// One peer in a [`PeerSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerSnap {
    pub addr: SocketAddr,
    /// Verified payload bytes received from this peer.
    pub bytes: u64,
    /// Bytes that this peer got from us.
    pub uploaded: u64,
    pub connected: bool,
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

/// What a transfer is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TorrentPhase {
    /// Nobody is connected.
    #[default]
    LookingForPeers,
    /// The name, files and hashes behind a magnet link are on their way.
    FetchingDetails,
    Downloading,
    Sharing,
}

/// Live view of a transfer, published through [`TorrentDownloadConfig::snapshot`] every half
/// second and once at the end.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerSnapshot {
    pub phase: TorrentPhase,
    /// Total peers known (may exceed `peers.len()`, which is capped at [`MAX_SNAPSHOT_PEERS`]).
    pub peer_count: u32,
    /// Peers with an open connection.
    pub connected: u32,
    pub peers: Vec<PeerSnap>,
    pub webseeds: Vec<WebSeedSnap>,
    pub bytes_from_peers: u64,
    pub bytes_from_webseeds: u64,
    /// Uploaded in this run.
    pub uploaded_bytes: u64,
    /// Checked bytes of the selected files, also those that were there before.
    pub verified_bytes: u64,
    /// Size of the selected files. 0 while the details are unknown.
    pub total_bytes: u64,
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

/// Network and privacy controls of a transfer.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default)]
pub struct TorrentNetworkPolicy {
    pub bind_interface: Option<String>,
    pub vpn_kill_switch: bool,
    pub allow_private_network: bool,
    pub allow_lan_peers: bool,
    /// Asks public nodes on the internet for peers. Off unless it is asked for.
    pub enable_dht: bool,
    /// Without effect: there is no uTP.
    pub enable_utp: bool,
    /// Also for peers. With a proxy, nothing is sent over UDP.
    pub proxy: Option<ProxySpec>,
    pub http3_mode: Http3Mode,
}

impl TorrentNetworkPolicy {
    fn is_armed(&self) -> bool {
        self.vpn_kill_switch && self.bind_interface.is_some()
    }

    /// Whether UDP trackers and the DHT may be asked.
    pub(super) fn allows_udp(&self) -> bool {
        self.proxy.is_none() && !self.is_armed()
    }
}

/// How peers are found, after the rules of private torrents, proxy and VPN kill switch.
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

/// Computes how peers may be found.
///
/// A private torrent (BEP 27) only asks its trackers. UDP cannot go through a proxy, and an
/// armed kill switch allows none, so the DHT is off then. Local discovery and uTP do not exist.
#[must_use]
pub fn compute_effective_discovery(
    is_private: bool,
    policy: &TorrentNetworkPolicy,
) -> EffectiveDiscoveryPolicy {
    let dht_disabled_reason = if is_private {
        Some("disabled by BEP-27 (private torrent)")
    } else if !policy.enable_dht {
        Some("switched off")
    } else if policy.proxy.is_some() {
        Some("disabled: a proxy is set and UDP cannot go through it")
    } else if policy.is_armed() {
        Some("disabled fail-closed: the VPN kill-switch is active")
    } else {
        None
    };
    EffectiveDiscoveryPolicy {
        dht_enabled: dht_disabled_reason.is_none(),
        pex_enabled: !is_private,
        lsd_enabled: false,
        utp_enabled: false,
        dht_disabled_reason,
        utp_disabled_reason: Some("not supported"),
    }
}

/// Execution parameters of a transfer.
#[derive(Debug, Clone)]
pub struct TorrentDownloadConfig {
    pub network: TorrentNetworkPolicy,
    /// Optional subset of file indices to expose in `dest_dir`. Unselected neighbor
    /// bytes sharing a boundary piece go strictly into `.downdeck-bt-pad-<hash>.ddpart`.
    pub selected_files: Option<Vec<usize>>,
    /// How many times the size of the selected files is uploaded. At `0.0` nothing is.
    pub seed_ratio: f64,
    /// What earlier runs uploaded. It counts for `seed_ratio`.
    pub uploaded_before: u64,
    pub overwrite_existing: bool,
    /// Pieces that web seeds are asked for at once.
    pub max_concurrency: usize,
    pub origin_timestamp_secs: u64,
    /// Optional extra peer endpoints (still filtered by `allow_lan_peers`).
    pub extra_peers: Vec<SocketAddr>,
    /// For dialling and the handshake. A peer that owes blocks gets four times as long.
    pub peer_timeout: Duration,
    /// Resume mode: staged `.ddpart` pieces are re-hashed (SHA-1) and skipped when valid, so a
    /// paused / crashed transfer continues instead of restarting. Never trusts file length alone.
    pub resume: bool,
    /// When set, the engine publishes a live [`PeerSnapshot`] here.
    pub snapshot: Option<watch::Sender<PeerSnapshot>>,
    /// The speed limit in both directions. Without one, the limit of the transport counts.
    pub pacer: Option<Arc<BandwidthPacer>>,
    /// `host:port` of the nodes where a DHT search starts.
    pub dht_nodes: Vec<String>,
    /// For [`TorrentEngine::share`]: the files are as they were when all their bytes were checked
    /// the last time. Then only their sizes are looked at before the sharing starts.
    pub files_checked: bool,
}

impl Default for TorrentDownloadConfig {
    fn default() -> Self {
        Self {
            network: TorrentNetworkPolicy::default(),
            selected_files: None,
            seed_ratio: 0.0,
            uploaded_before: 0,
            overwrite_existing: false,
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
            origin_timestamp_secs: 0,
            extra_peers: Vec::new(),
            peer_timeout: DEFAULT_PEER_TIMEOUT,
            resume: false,
            snapshot: None,
            pacer: None,
            dht_nodes: DHT_START_NODES.map(str::to_owned).to_vec(),
            files_checked: false,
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
    /// Uploaded while the files were loaded.
    pub uploaded_bytes: u64,
    pub poisoned_webseeds: Vec<String>,
    pub ssrf_blocked_sources: Vec<String>,
    pub discovered_peers: usize,
    pub discovery_policy: EffectiveDiscoveryPolicy,
    pub stopped_seeding_immediately: bool,
}

/// What [`TorrentEngine::fetch_metadata`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentDetails {
    /// A complete `.torrent` file with the trackers and web seeds of the link.
    pub torrent: Vec<u8>,
    /// Peers for [`TorrentDownloadConfig::extra_peers`], the best first.
    pub peers: Vec<SocketAddr>,
}

/// Why [`TorrentEngine::share`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareEnd {
    RatioReached,
    /// A file is gone or has other bytes.
    FilesChanged,
    /// Cancelled from outside.
    Stopped,
    /// Nothing can name a peer, or the files hold no whole piece.
    NoPeers,
}

/// Returned by [`TorrentEngine::share`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShareReport {
    /// Uploaded in this run.
    pub uploaded_bytes: u64,
    pub reason: ShareEnd,
}

/// Errors produced by [`TorrentEngine`].
#[derive(Debug, thiserror::Error)]
pub enum TorrentEngineError {
    #[error(transparent)]
    Metadata(#[from] TorrentError),
    #[error("all peers and webseeds exhausted for piece {piece_index}: {last_error}")]
    SourcesExhausted {
        piece_index: u32,
        last_error: String,
    },
    #[error("nobody has the details of this magnet link: {0}")]
    NoDetails(String),
    #[error("cancelled")]
    Cancelled,
    #[error("VPN kill-switch triggered: {0}")]
    KillSwitch(String),
    #[error(transparent)]
    Network(#[from] NetError),
    #[error("platform error: {0}")]
    Platform(#[from] dm_platform::PlatformError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Hybrid BitTorrent + native BEP-19 WebSeed coordinator.
pub struct TorrentEngine {
    transport: SecureHttpTransport,
}

impl TorrentEngine {
    pub const fn new(transport: SecureHttpTransport) -> Self {
        Self { transport }
    }

    /// Loads the selected files into `dest_dir`. Returns when they are complete and have their
    /// final names. While nobody is reachable, it waits; it fails when nothing can help any more.
    pub async fn download(
        &self,
        meta: &TorrentMetadata,
        dest_dir: &Path,
        cfg: TorrentDownloadConfig,
        cancel: CancellationToken,
    ) -> Result<TorrentDownloadReport, TorrentEngineError> {
        let layout = build_layout(meta, dest_dir, cfg.selected_files.as_deref())?;
        check_network(&cfg)?;
        let files = Arc::new(layout.staged_probe());
        let stored = if cfg.resume {
            verify(&files, &cancel, false).await?
        } else {
            Vec::new()
        };
        let disk = Arc::new(Disk::new(layout));
        let mut swarm = self.swarm(
            &cfg,
            Plan {
                goal: Goal::Download,
                info_hash: meta.info_hash_v1,
                is_private: meta.is_private,
                trackers: meta.trackers.clone(),
                dht_nodes: [&meta.dht_nodes[..], &cfg.dht_nodes].concat(),
                peers: cfg.extra_peers.clone(),
                meta: Some(Arc::new(meta.clone())),
                disk: Some(Arc::clone(&disk)),
                files: Some(Arc::clone(&files)),
                stored,
            },
        )?;
        if run(&mut swarm, &cancel).await? != Outcome::Done {
            return Err(TorrentEngineError::SourcesExhausted {
                piece_index: swarm.first_left(),
                last_error: std::mem::take(&mut swarm.last_error),
            });
        }

        let timestamp_secs = if cfg.origin_timestamp_secs == 0 {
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
            timestamp_secs,
        };
        let overwrite = cfg.overwrite_existing;
        let landed_files = in_background(move || disk.land(&origin, overwrite)).await??;
        Ok(TorrentDownloadReport {
            landed_files,
            pieces_verified: files.pieces.iter().filter(|p| p.needed).count() as u64,
            bytes_from_webseeds: swarm.from_webs,
            bytes_from_peers: swarm.from_peers,
            uploaded_bytes: swarm.uploaded(),
            discovered_peers: swarm.known(),
            discovery_policy: swarm.policy().clone(),
            poisoned_webseeds: std::mem::take(&mut swarm.poisoned),
            ssrf_blocked_sources: std::mem::take(&mut swarm.blocked),
            stopped_seeding_immediately: cfg.seed_ratio <= 0.0,
        })
    }

    /// Fetches the details behind a magnet link from its peers and checks them against its hash.
    /// Waits like [`Self::download`] while nobody is reachable.
    pub async fn fetch_metadata(
        &self,
        magnet: &MagnetLink,
        cfg: &TorrentDownloadConfig,
        cancel: CancellationToken,
    ) -> Result<TorrentDetails, TorrentEngineError> {
        let info_hash = magnet.info_hash_v1.ok_or_else(|| {
            TorrentEngineError::NoDetails("links with only a v2 hash are not supported".to_owned())
        })?;
        let mut swarm = self.swarm(
            cfg,
            Plan {
                goal: Goal::Details,
                info_hash,
                // The details tell. They are of no use without somebody who has them.
                is_private: false,
                trackers: magnet.trackers.clone(),
                dht_nodes: cfg.dht_nodes.clone(),
                peers: [&magnet.peers[..], &cfg.extra_peers].concat(),
                meta: None,
                disk: None,
                files: None,
                stored: Vec::new(),
            },
        )?;
        run(&mut swarm, &cancel).await?;
        let Some(info) = swarm.details.take() else {
            let why = std::mem::take(&mut swarm.last_error);
            return Err(TorrentEngineError::NoDetails(why));
        };
        let torrent = torrent_file(&info, &magnet.trackers, &magnet.webseeds);
        let meta = parse_torrent_bytes(&torrent)?;
        if meta.info_hash_v1 != info_hash {
            let why = "the details do not end where they should".to_owned();
            return Err(TorrentEngineError::NoDetails(why));
        }
        Ok(TorrentDetails {
            torrent,
            peers: swarm.good_peers(meta.is_private),
        })
    }

    /// Uploads from finished files until [`TorrentDownloadConfig::seed_ratio`] is reached.
    /// `landed` names the path of each finished file by its index in the torrent. The files are
    /// checked against the hashes first, unless [`TorrentDownloadConfig::files_checked`] is set,
    /// and each piece again before it is given away.
    pub async fn share(
        &self,
        meta: &TorrentMetadata,
        landed: &[(usize, PathBuf)],
        cfg: &TorrentDownloadConfig,
        cancel: CancellationToken,
    ) -> Result<ShareReport, TorrentEngineError> {
        let ended = |uploaded_bytes, reason| {
            Ok(ShareReport {
                uploaded_bytes,
                reason,
            })
        };
        let files = Arc::new(StagedProbe::of_landed(meta, landed)?);
        if goal_of_ratio(cfg.seed_ratio, files.selected_size()) <= cfg.uploaded_before {
            return ended(0, ShareEnd::RatioReached);
        }
        check_network(cfg)?;
        let stored = if cfg.files_checked {
            let looked = Arc::clone(&files);
            let there = in_background(move || looked.files_are_there()).await?;
            vec![true; if there { files.pieces.len() } else { 0 }]
        } else {
            match verify(&files, &cancel, true).await {
                Err(TorrentEngineError::Cancelled) => return ended(0, ShareEnd::Stopped),
                stored => stored?,
            }
        };
        if stored.len() < files.pieces.len() {
            return ended(0, ShareEnd::FilesChanged);
        }
        let pieces = files.pieces.iter().zip(stored);
        let offered: Vec<bool> = pieces
            .filter(|(piece, _)| piece.needed && files.may_offer(piece))
            .map(|(_, right)| right)
            .collect();
        if offered.is_empty() {
            return ended(0, ShareEnd::NoPeers);
        }
        if offered.contains(&false) {
            return ended(0, ShareEnd::FilesChanged);
        }
        let mut swarm = self.swarm(
            cfg,
            Plan {
                goal: Goal::Share,
                info_hash: meta.info_hash_v1,
                is_private: meta.is_private,
                trackers: meta.trackers.clone(),
                dht_nodes: [&meta.dht_nodes[..], &cfg.dht_nodes].concat(),
                peers: cfg.extra_peers.clone(),
                meta: Some(Arc::new(meta.clone())),
                disk: None,
                // The bytes of the others are not whole pieces, so they are never offered.
                stored: files.pieces.iter().map(|piece| piece.needed).collect(),
                files: Some(files),
            },
        )?;
        let reason = match run(&mut swarm, &cancel).await {
            Ok(Outcome::Done) => ShareEnd::RatioReached,
            Ok(Outcome::Hopeless) => ShareEnd::NoPeers,
            Ok(Outcome::Damaged) => ShareEnd::FilesChanged,
            Err(TorrentEngineError::Cancelled) => ShareEnd::Stopped,
            Err(error) => return Err(error),
        };
        ended(swarm.uploaded(), reason)
    }

    /// Starts to look for peers. Before that, before the first packet, the kill switch is asked.
    fn swarm(&self, cfg: &TorrentDownloadConfig, plan: Plan) -> Result<Swarm, TorrentEngineError> {
        let (binding, nic) = check_network(cfg)?;
        Ok(Swarm::new(&self.transport, cfg, binding, nic, plan)?)
    }
}

async fn run(swarm: &mut Swarm, cancel: &CancellationToken) -> Result<Outcome, TorrentEngineError> {
    let result = swarm.run(cancel).await;
    swarm.stop(result.as_ref().copied()).await;
    result
}

/// The network interface to use. An error when the kill switch forbids everything.
fn check_network(
    cfg: &TorrentDownloadConfig,
) -> Result<(NetworkBindingPolicy, Option<NetworkInterface>), TorrentEngineError> {
    let name = cfg.network.bind_interface.as_deref();
    let binding = NetworkBindingPolicy {
        bind_interface: name.and_then(NetworkInterface::from_setting),
        vpn_kill_switch: cfg.network.vpn_kill_switch,
    };
    let nic = enforce_binding_policy(&binding)
        .map_err(|e| TorrentEngineError::KillSwitch(e.to_string()))?;
    Ok((binding, nic))
}

/// Hashes the pieces that are on the disk. If `all_files` have to be there and one is missing or
/// has another size, the list is empty.
async fn verify(
    files: &Arc<StagedProbe>,
    cancel: &CancellationToken,
    all_files: bool,
) -> Result<Vec<bool>, TorrentEngineError> {
    let (files, stop) = (Arc::clone(files), cancel.clone());
    let work = move || {
        if all_files && !files.files_are_there() {
            return Vec::new();
        }
        files.verify_until(&stop)
    };
    let stored = in_background(work).await?;
    if cancel.is_cancelled() {
        return Err(TorrentEngineError::Cancelled);
    }
    Ok(stored)
}

async fn in_background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| std::io::Error::other(format!("worker: {e}")))
}
