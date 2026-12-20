//! Bounded, XXE-safe Metalink v4 (RFC 5854) and v3 XML parsing plus
//! concurrent multi-mirror swarming over `dm-net` (`T23`, `ADR-024`).

pub mod parser;
pub mod swarm;

pub use parser::{
    MAX_FILENAME_BYTES, MAX_FILES_PER_METALINK, MAX_METALINK_BYTES, MAX_MIRROR_URL_BYTES,
    MAX_MIRRORS_PER_FILE, MAX_PIECE_LENGTH_BYTES, MAX_PIECES_PER_FILE, MIN_PIECE_LENGTH_BYTES,
    MetalinkDocument, MetalinkError, MetalinkFile, MetalinkHash, MetalinkHashAlgo, MetalinkMirror,
    MetalinkPieces, MetalinkVersion, parse_metalink, parse_metalink_str,
    validate_metalink_filename,
};
pub use swarm::{MultiMirrorSwarm, SwarmConfig, SwarmError, SwarmReport};
