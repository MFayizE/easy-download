//! Modular BitTorrent (BEP-3/5/9/10/11/15/19/23/27/43), safe multi-file layout with
//! partial-selection pad isolation, unconditional OS MOTW, and VPN kill-switch
//! fail-closed discovery policy (`ADR-022`, `OD-5.1`, `OD-5.4`, `T24`, `T25`, `T28`).
//!
//! Strictly zero torrent search engines, indexers, or scrapers (Non-Goal #4).

mod dht;
mod discovery;
pub mod engine;
pub mod layout;
mod magnet;
pub mod metadata;
mod numbers;
mod picker;
mod session;
mod swarm;
pub mod tracker;
pub mod webseed;
mod wire;

pub use dht::DHT_START_NODES;
pub use engine::{
    EffectiveDiscoveryPolicy, MAX_SNAPSHOT_PEERS, PeerSnap, PeerSnapshot, ShareEnd, ShareReport,
    TorrentDetails, TorrentDownloadConfig, TorrentDownloadReport, TorrentEngine,
    TorrentEngineError, TorrentNetworkPolicy, TorrentPhase, WebSeedSnap, webseed_host,
};
pub use layout::{
    FileSlice, LayoutFile, PieceSpan, StagingPadGuard, TorrentLayout, build_layout,
    finalize_selected_files,
};
pub use metadata::{
    InfoHash, MAX_TORRENT_BYTES, MAX_TORRENT_FILES, MAX_TORRENT_PIECE_LENGTH_BYTES,
    MAX_TORRENT_PIECES, MIN_TORRENT_PIECE_LENGTH_BYTES, MagnetLink, TorrentError, TorrentFileEntry,
    TorrentMetadata, parse_magnet_uri, parse_torrent_bytes, verify_bep9_info_dict,
};
pub use swarm::goal_of_ratio;
pub use tracker::{TrackerAnnounceRequest, announce_http_tracker, announce_udp_tracker};
pub use webseed::{WebSeedClient, WebSeedError, build_webseed_url, percent_encode_path_segment};
