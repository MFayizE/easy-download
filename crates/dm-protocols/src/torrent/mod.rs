//! Modular BitTorrent (BEP-3/9/10/15/19/23/27), safe multi-file layout with
//! partial-selection pad isolation, unconditional OS MOTW, and VPN kill-switch
//! fail-closed discovery policy (`ADR-022`, `OD-5.1`, `OD-5.4`, `T24`, `T25`, `T28`).
//!
//! Strictly zero torrent search engines, indexers, or scrapers (Non-Goal #4).

pub mod engine;
pub mod layout;
pub mod metadata;
mod numbers;
pub mod tracker;
pub mod webseed;

pub use engine::{
    EffectiveDiscoveryPolicy, MAX_SNAPSHOT_PEERS, PeerSnap, PeerSnapshot, TorrentDownloadConfig,
    TorrentDownloadReport, TorrentEngine, TorrentEngineError, TorrentNetworkPolicy, WebSeedSnap,
    webseed_host,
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
pub use tracker::{TrackerAnnounceRequest, announce_http_tracker, announce_udp_tracker};
pub use webseed::{WebSeedClient, WebSeedError, build_webseed_url, percent_encode_path_segment};
