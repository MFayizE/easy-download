//! Native BEP-19 WebSeed (`url-list` / `ws=`) client over `dm-net`
//! (`SecureHttpTransport`) with percent-encoded multi-file path segments,
//! piece-aligned `Range` verification, and poisoned-mirror eviction (`T25`).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use dm_core::error::NetError;
use dm_core::traits::RangeRequest;
use dm_net::{BandwidthPacer, SecureHttpTransport};
use dm_protocol::v1::{Http3Mode, ProxySpec};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::torrent::metadata::{TorrentMetadata, sha1_bytes};

/// Errors produced by BEP-19 WebSeed piece transfers.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WebSeedError {
    #[error("invalid webseed URL: {0}")]
    InvalidUrl(String),
    #[error("webseed blocked by SSRF policy: {0}")]
    SsrfBlocked(String),
    #[error("webseed piece {piece_index} hash mismatch (mirror poisoned)")]
    HashMismatch { piece_index: u32 },
    #[error("webseed HTTP/range error: {0}")]
    Http(String),
    #[error("cancelled")]
    Cancelled,
}

/// Percent-encodes a single path segment strictly per RFC 3986 unreserved set
/// (`ALPHA / DIGIT / "-" / "." / "_" / "~"`), preventing `#`, `?`, spaces, or
/// Unicode characters from corrupting BEP-19 URL construction.
pub fn percent_encode_path_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for b in segment.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

/// Builds a validated BEP-19 WebSeed target URL for a torrent file entry.
///
/// - Single-file torrents use `base_url` verbatim (after scheme/credential checks).
/// - Multi-file torrents append percent-encoded `<name>/<seg1>/<seg2>...` onto a
///   trailing-`/` base URL (appending `/` if omitted).
pub fn build_webseed_url(
    base_url: &str,
    is_multi_file: bool,
    segments: &[String],
) -> Result<String, WebSeedError> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(WebSeedError::InvalidUrl(
            "empty or control-char webseed URL".to_owned(),
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|e| WebSeedError::InvalidUrl(e.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(WebSeedError::InvalidUrl(
            "webseed requires http:// or https:// scheme".to_owned(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(WebSeedError::InvalidUrl(
            "userinfo credentials forbidden in webseed URL".to_owned(),
        ));
    }
    if !is_multi_file {
        return Ok(parsed.as_str().to_owned());
    }
    let mut out = parsed.as_str().to_owned();
    if !out.ends_with('/') {
        out.push('/');
    }
    let encoded = segments
        .iter()
        .map(|s| percent_encode_path_segment(s))
        .collect::<Vec<_>>()
        .join("/");
    out.push_str(&encoded);
    Ok(out)
}

/// Native BEP-19 WebSeed client strictly routed through `dm-net`.
#[derive(Clone)]
pub struct WebSeedClient {
    transport: SecureHttpTransport,
    allow_private_network: bool,
    proxy: Option<ProxySpec>,
    http3_mode: Http3Mode,
    pacer: Arc<BandwidthPacer>,
}

impl WebSeedClient {
    /// Every byte passes `pacer`.
    pub const fn new(
        transport: SecureHttpTransport,
        allow_private_network: bool,
        proxy: Option<ProxySpec>,
        http3_mode: Http3Mode,
        pacer: Arc<BandwidthPacer>,
    ) -> Self {
        Self {
            transport,
            allow_private_network,
            proxy,
            http3_mode,
            pacer,
        }
    }

    /// Fetches all bytes for a single torrent piece across one or more files from
    /// `base_url` using piece-aligned `Range` requests, verifying SHA-1 in memory
    /// **before** returning bytes to the caller.
    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_piece(
        &self,
        base_url: &str,
        meta: &TorrentMetadata,
        piece_index: u32,
        piece_start: u64,
        piece_len: usize,
        expected_sha1: [u8; 20],
        cancel: CancellationToken,
    ) -> Result<Vec<u8>, WebSeedError> {
        let load = Box::pin(self.load(base_url, meta, piece_start, piece_len));
        let loaded = cancel.run_until_cancelled(load).await;
        let buf = loaded.unwrap_or(Err(WebSeedError::Cancelled))?;
        if sha1_bytes(&buf) != expected_sha1 {
            return Err(WebSeedError::HashMismatch { piece_index });
        }
        Ok(buf)
    }

    async fn load(
        &self,
        base_url: &str,
        meta: &TorrentMetadata,
        piece_start: u64,
        piece_len: usize,
    ) -> Result<Vec<u8>, WebSeedError> {
        let piece_end = piece_start.saturating_add(piece_len as u64);
        let mut buf = vec![0u8; piece_len];

        for f in &meta.files {
            if f.length == 0 {
                continue;
            }
            let f_start = f.offset;
            let f_end = f.offset.saturating_add(f.length);
            if !(piece_start < f_end && f_start < piece_end) {
                continue;
            }
            let overlap_start = piece_start.max(f_start);
            let overlap_end = piece_end.min(f_end);
            let file_req_start = overlap_start.saturating_sub(f_start);
            let file_req_end_incl = overlap_end.saturating_sub(f_start).saturating_sub(1);
            let dst_offset = usize::try_from(overlap_start.saturating_sub(piece_start))
                .map_err(|_| WebSeedError::Http("piece offset overflow".to_owned()))?;
            let need_len = usize::try_from(overlap_end.saturating_sub(overlap_start))
                .map_err(|_| WebSeedError::Http("slice length overflow".to_owned()))?;

            let url = build_webseed_url(base_url, meta.is_multi_file, &f.segments)?;
            let is_whole_file =
                file_req_start == 0 && file_req_end_incl.saturating_add(1) == f.length;

            let req = RangeRequest {
                url,
                referrer_url: None,
                headers: BTreeMap::new(),
                proxy: self.proxy.clone(),
                allow_private_network: self.allow_private_network,
                http3_mode: self.http3_mode,
                range: Some((file_req_start, file_req_end_incl)),
                if_range: None,
            };

            let mut stream = self
                .transport
                .open_range_stream_with_cancel(req, CancellationToken::new())
                .await
                .map_err(|e| match e {
                    NetError::SsrfBlocked(msg) => WebSeedError::SsrfBlocked(msg),
                    NetError::Cancelled => WebSeedError::Cancelled,
                    other => WebSeedError::Http(other.to_string()),
                })?;

            let status = stream.status_code();
            if status != 206 && !(is_whole_file && status == 200) {
                return Err(WebSeedError::Http(format!(
                    "expected HTTP 206 for webseed range, got {status}"
                )));
            }

            let mut written = 0usize;
            while let Some(chunk_res) = stream.next_chunk().await {
                let chunk = chunk_res.map_err(|e| match e {
                    NetError::Cancelled => WebSeedError::Cancelled,
                    other => WebSeedError::Http(other.to_string()),
                })?;
                if written.saturating_add(chunk.len()) > need_len {
                    return Err(WebSeedError::Http(
                        "webseed returned more bytes than requested range".to_owned(),
                    ));
                }
                buf[dst_offset + written..dst_offset + written + chunk.len()]
                    .copy_from_slice(&chunk);
                written += chunk.len();
                self.pacer.take(chunk.len()).await;
            }
            if written != need_len {
                return Err(WebSeedError::Http(format!(
                    "short webseed read (expected {need_len}, got {written})"
                )));
            }
        }
        Ok(buf)
    }
}
