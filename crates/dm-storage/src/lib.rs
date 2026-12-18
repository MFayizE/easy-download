#![forbid(unsafe_code)]

//! Bounded reduced-copy coalesced positioned disk writer, audited
//! `blake3::hazmat` Merkle root folding, optional `SHA-256`/`SHA-512`/`MD5`
//! verification, and TOCTOU-safe OS MOTW + atomic finalization for `EASY DOWNLOAD`.

pub mod finalize;
pub mod integrity;
pub mod merkle;
pub mod storage;
pub mod writer;

pub use dm_core;
pub use dm_platform;
pub use finalize::{FinalizeHooks, OsFinalizeHooks, execute_finalize};
pub use integrity::{
    LocalIntegrityVerifier, compute_file_digest_sync, encode_hex_lower, verify_file_checksum_sync,
};
pub use merkle::{
    MERKLE_BLOCK_SIZE, MERKLE_BLOCK_SIZE_U64, fold_chaining_values, hash_block_chaining_value,
    hash_single_block_file,
};
pub use storage::{
    CoalescedPositionedStorage, DEFAULT_FREE_SPACE_MARGIN_BYTES, OsVolumeProber, VolumeProber,
};
pub use writer::{
    COALESCE_FLUSH_THRESHOLD_BYTES, CompletedWriterSummary, DEFAULT_WRITE_BUFFER_BYTES,
    DownloadWriterHandle, MAX_WRITE_BUFFER_BYTES, PERMIT_UNIT_BYTES,
};
