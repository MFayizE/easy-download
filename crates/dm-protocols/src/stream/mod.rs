//! Native stream engine (Phase 7, Milestone 7.1): saves on-demand HLS and DASH streams as a
//! seekable `.mp4` without `FFmpeg`, `yt-dlp` or any other process.
//!
//! Pipeline: [`hls`] / [`dash`] turn a playlist or manifest into a bounded [`plan::Plan`] →
//! [`fetch`] stores one file per segment (decrypting clear-key `AES-128` with [`aes`]) →
//! [`guard`] checks every container before [`fmp4`] (`shiguredo_mp4`), [`ts`] or [`adts`] reads it →
//! [`muxer`] lays the file out in a metadata-only pass and writes a faststart `.mp4`.
//!
//! **DRM boundary** ([`drm`]): only unencrypted media and full-segment `AES-128` with the
//! `identity` key format are processed. This check is independent of the manifest classifier in
//! `dm-postproc`; either refusal stops a job. No license or decryption-module code exists here.

pub mod adts;
pub mod aes;
pub mod dash;
pub mod drm;
pub mod engine;
pub mod es;
pub mod fetch;
pub mod fmp4;
pub mod guard;
pub mod hls;
pub mod muxer;
pub mod plan;
pub mod ts;

use dm_core::error::NetError;

/// Hard limits (design §2, `M7.1`). Values marked † were confirmed by spikes `S7.1`–`S7.4`.
pub mod limits {
    /// Playlist or manifest.
    pub const MAX_PLAYLIST_BYTES: usize = 2 * 1024 * 1024;
    /// Variants (or representations) offered by one manifest.
    pub const MAX_VARIANTS: usize = 128;
    /// Segments per track.
    pub const MAX_SEGMENTS_PER_TRACK: usize = 20_000;
    /// One segment †.
    pub const MAX_SEGMENT_BYTES: u64 = 256 * 1024 * 1024;
    /// Init section.
    pub const MAX_INIT_BYTES: usize = 1024 * 1024;
    /// Distinct keys per job.
    pub const MAX_KEYS: usize = 1_024;
    /// Samples per segment †.
    pub const MAX_SAMPLES_PER_SEGMENT: u64 = 65_536;
    /// Samples per job †.
    pub const MAX_SAMPLES_PER_JOB: u64 = 2_000_000;
}

/// Why a stream could not be saved. Messages never carry key bytes or header values.
#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    /// A hard limit of [`limits`] was exceeded.
    #[error("stream exceeds a safety limit: {0}")]
    Limit(&'static str),
    /// The playlist or manifest could not be understood.
    #[error("invalid playlist or manifest: {0}")]
    Manifest(String),
    /// Live or not-yet-finished stream.
    #[error("live streams are not supported")]
    Live,
    /// Protected content (see [`drm`]).
    #[error("protected (DRM) content is not supported: {0}")]
    Drm(&'static str),
    /// Valid input that this engine does not handle. Clients may offer `yt-dlp`.
    #[error("unsupported stream: {0}")]
    Unsupported(String),
    /// A URL that the stream policy refuses.
    #[error("refused URL: {0}")]
    Url(&'static str),
    /// A key response that cannot be used.
    #[error("key error: {0}")]
    Key(&'static str),
    /// A media segment that is malformed or does not decrypt.
    #[error("invalid media data: {0}")]
    Media(&'static str),
    /// Network failure, including `SSRF_BLOCKED`.
    #[error(transparent)]
    Net(#[from] NetError),
    /// Local file failure.
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    /// Stopped by pause, cancel or shutdown.
    #[error("cancelled")]
    Cancelled,
}
