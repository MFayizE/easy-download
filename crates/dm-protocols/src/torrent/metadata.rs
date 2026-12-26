//! Bounded `.torrent` bencode parser, `magnet:?` URI parser, and BEP-9 raw
//! `info` dict hash verification (`ADR-022`, `T24`).

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::Path;

use aws_lc_rs::digest::{SHA1_FOR_LEGACY_USE_ONLY, digest as aws_digest};
use librqbit_bencode::{ByteBuf, WithRawBytes, from_bytes};
use serde::Deserialize;
use serde::de::IgnoredAny;
use sha2::{Digest as _, Sha256};
use url::Url;

use super::numbers::numbers_fit;
use super::wire::{self, Value};
use crate::metalink::validate_metalink_filename;

/// Hard maximum `.torrent` file or BEP-9 `ut_metadata` payload size (`16 MiB`).
pub const MAX_TORRENT_BYTES: usize = 16 * 1024 * 1024;
/// Hard maximum number of files inside a single torrent.
pub const MAX_TORRENT_FILES: usize = 50_000;
/// Minimum allowed torrent piece length (`16 KiB`).
pub const MIN_TORRENT_PIECE_LENGTH_BYTES: u64 = 16 * 1024;
/// Maximum allowed torrent piece length (`32 MiB`).
pub const MAX_TORRENT_PIECE_LENGTH_BYTES: u64 = 32 * 1024 * 1024;
/// Hard maximum number of piece hashes accepted in a single torrent.
pub const MAX_TORRENT_PIECES: usize = 250_000;
/// Maximum trackers retained per `.torrent` or `magnet:?`.
pub const MAX_TRACKERS: usize = 64;
/// Maximum BEP-19 WebSeeds retained per `.torrent` or `magnet:?`.
pub const MAX_WEBSEEDS: usize = 32;
/// Maximum DHT nodes and peer addresses retained per `.torrent` or `magnet:?`.
const MAX_ADDRESSES: usize = 32;
/// Maximum tracker / WebSeed URL byte length (`8 KiB`).
const MAX_URL_BYTES: usize = 8 * 1024;

/// Torrent info-hash (BEP-3 v1 SHA-1 and/or BEP-52 v2 SHA-256).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InfoHash {
    V1([u8; 20]),
    V2([u8; 32]),
}

impl InfoHash {
    /// Returns lowercase hex encoding of the hash.
    pub fn to_hex(&self) -> String {
        match self {
            Self::V1(bytes) => dm_storage::encode_hex_lower(bytes),
            Self::V2(bytes) => dm_storage::encode_hex_lower(bytes),
        }
    }

    /// Returns the raw 20-byte v1 hash if present.
    pub const fn as_v1(&self) -> Option<[u8; 20]> {
        match self {
            Self::V1(b) => Some(*b),
            Self::V2(_) => None,
        }
    }
}

/// Errors produced during bounded torrent metadata parsing and verification.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TorrentError {
    #[error("torrent metadata exceeds maximum size of {MAX_TORRENT_BYTES} bytes ({0} bytes)")]
    TooLarge(usize),
    #[error("invalid bencode or torrent structure: {0}")]
    InvalidBencode(String),
    #[error("invalid magnet URI: {0}")]
    InvalidMagnet(String),
    #[error("torrent exceeds maximum of {MAX_TORRENT_FILES} files")]
    TooManyFiles,
    #[error("torrent contains zero files")]
    NoFiles,
    #[error(
        "torrent piece length {0} outside allowed range {MIN_TORRENT_PIECE_LENGTH_BYTES}..={MAX_TORRENT_PIECE_LENGTH_BYTES}"
    )]
    InvalidPieceLength(u64),
    #[error("torrent exceeds maximum of {MAX_TORRENT_PIECES} pieces")]
    TooManyPieces,
    #[error("piece hash table length mismatch: {0}")]
    InvalidPieces(String),
    #[error("unsafe or hostile torrent file path `{path}`: {reason}")]
    UnsafePath { path: String, reason: String },
    #[error("duplicate torrent file path (case-insensitive collision): {0}")]
    DuplicatePath(String),
    #[error("symlink entries in torrents are forbidden: {0}")]
    ForbiddenSymlink(String),
    #[error("BEP-9 info-dict hash mismatch (expected {expected}, computed {computed})")]
    InfoHashMismatch { expected: String, computed: String },
    #[error("invalid or unsupported selection index {0}")]
    InvalidSelection(usize),
    #[error("missing torrent info hash")]
    MissingInfoHash,
}

/// Validated file entry inside a parsed torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentFileEntry {
    pub index: usize,
    /// Validated relative path segments (forward-slash normalized, normal segments only).
    pub relative_path: String,
    /// Individual validated path segments for safe `PathBuf` assembly and BEP-19 encoding.
    pub segments: Vec<String>,
    pub length: u64,
    /// Global byte offset within the concatenated torrent stream.
    pub offset: u64,
}

/// Parsed, validated, and sanitized `.torrent` metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TorrentMetadata {
    pub info_hash_v1: [u8; 20],
    pub info_hash_v2: Option<[u8; 32]>,
    pub raw_info_bytes: Vec<u8>,
    pub name: String,
    /// True strictly when `info.private == Some(1)` (`BEP-27`).
    pub is_private: bool,
    pub is_multi_file: bool,
    pub piece_length: u64,
    pub total_length: u64,
    pub piece_hashes_v1: Vec<[u8; 20]>,
    pub files: Vec<TorrentFileEntry>,
    pub trackers: Vec<String>,
    pub webseeds: Vec<String>,
    /// `host:port` of DHT nodes near the swarm (BEP 5).
    pub dht_nodes: Vec<String>,
}

impl TorrentMetadata {
    /// Returns a sanitized origin string safe for OS MOTW (no tracker passkeys or query tokens).
    pub fn sanitized_origin_uri(&self) -> String {
        format!(
            "https://torrent.local/{}",
            dm_storage::encode_hex_lower(&self.info_hash_v1)
        )
    }

    /// Returns the lowercase hex v1 info hash.
    pub fn info_hash_hex(&self) -> String {
        dm_storage::encode_hex_lower(&self.info_hash_v1)
    }
}

/// Parsed `magnet:?` URI with validated tracker and WebSeed URLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MagnetLink {
    pub info_hash_v1: Option<[u8; 20]>,
    pub info_hash_v2: Option<[u8; 32]>,
    pub display_name: Option<String>,
    pub trackers: Vec<String>,
    pub webseeds: Vec<String>,
    pub exact_sources: Vec<String>,
    /// Peers that the link names (`x.pe`), as far as they are plain addresses.
    pub peers: Vec<SocketAddr>,
}

impl MagnetLink {
    /// Primary info hash used for BEP-9 verification.
    pub fn primary_info_hash(&self) -> Option<InfoHash> {
        self.info_hash_v1
            .map(InfoHash::V1)
            .or_else(|| self.info_hash_v2.map(InfoHash::V2))
    }
}

#[derive(Debug, Deserialize)]
struct RawTorrent<'a> {
    #[serde(borrow, default)]
    announce: Option<ByteBuf<'a>>,
    #[serde(borrow, rename = "announce-list", default)]
    announce_list: Option<Vec<Vec<ByteBuf<'a>>>>,
    #[serde(borrow, rename = "url-list", default)]
    url_list: Option<RawUrlList<'a>>,
    /// Read later, because a mistake here must not make the torrent unusable.
    #[serde(borrow, default)]
    nodes: Option<WithRawBytes<IgnoredAny, ByteBuf<'a>>>,
    #[serde(borrow)]
    info: WithRawBytes<RawInfo<'a>, ByteBuf<'a>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawUrlList<'a> {
    #[serde(borrow)]
    Single(ByteBuf<'a>),
    #[serde(borrow)]
    List(Vec<ByteBuf<'a>>),
}

#[derive(Debug, Deserialize)]
struct RawInfo<'a> {
    #[serde(borrow)]
    name: Option<ByteBuf<'a>>,
    #[serde(borrow)]
    pieces: ByteBuf<'a>,
    #[serde(rename = "piece length")]
    piece_length: u64,
    #[serde(default)]
    length: Option<u64>,
    #[serde(borrow, default)]
    files: Option<Vec<RawInfoFile<'a>>>,
    #[serde(default)]
    private: Option<i64>,
    #[serde(borrow, default)]
    attr: Option<ByteBuf<'a>>,
    #[serde(borrow, rename = "symlink path", default)]
    symlink_path: Option<Vec<ByteBuf<'a>>>,
}

#[derive(Debug, Deserialize)]
struct RawInfoFile<'a> {
    length: u64,
    #[serde(borrow)]
    path: Vec<ByteBuf<'a>>,
    #[serde(borrow, default)]
    attr: Option<ByteBuf<'a>>,
    #[serde(borrow, rename = "symlink path", default)]
    symlink_path: Option<Vec<ByteBuf<'a>>>,
}

fn decode<'a, T: Deserialize<'a>>(raw: &'a [u8]) -> Result<T, TorrentError> {
    if !numbers_fit(raw) {
        return Err(TorrentError::InvalidBencode(
            "a number is too large".to_owned(),
        ));
    }
    from_bytes(raw).map_err(|e| TorrentError::InvalidBencode(e.to_string()))
}

/// Parses and validates a `.torrent` file strictly bounded by `<= 16 MiB`,
/// `<= 50,000` files, `16 KiB..=32 MiB` pieces, `<= 250,000` piece hashes, and
/// full path + case-insensitive collision sanitization.
pub fn parse_torrent_bytes(raw: &[u8]) -> Result<TorrentMetadata, TorrentError> {
    if raw.len() > MAX_TORRENT_BYTES {
        return Err(TorrentError::TooLarge(raw.len()));
    }
    let parsed: RawTorrent<'_> = decode(raw)?;

    let mut trackers = Vec::new();
    let mut seen_trackers = HashSet::new();
    if let Some(ref ann) = parsed.announce
        && let Ok(s) = std::str::from_utf8(ann.as_ref())
        && let Some(clean) = validate_tracker_url(s)
        && seen_trackers.insert(clean.clone())
    {
        trackers.push(clean);
    }
    if let Some(ref tiers) = parsed.announce_list {
        for tier in tiers {
            for item in tier {
                if trackers.len() >= MAX_TRACKERS {
                    break;
                }
                if let Ok(s) = std::str::from_utf8(item.as_ref())
                    && let Some(clean) = validate_tracker_url(s)
                    && seen_trackers.insert(clean.clone())
                {
                    trackers.push(clean);
                }
            }
        }
    }

    let mut webseeds = Vec::new();
    let mut seen_ws = HashSet::new();
    if let Some(ref ul) = parsed.url_list {
        let candidates: Vec<&[u8]> = match ul {
            RawUrlList::Single(b) => vec![b.as_ref()],
            RawUrlList::List(list) => list.iter().map(AsRef::as_ref).collect(),
        };
        for item in candidates {
            if webseeds.len() >= MAX_WEBSEEDS {
                break;
            }
            if let Ok(s) = std::str::from_utf8(item)
                && let Some(clean) = validate_webseed_url(s)
                && seen_ws.insert(clean.clone())
            {
                webseeds.push(clean);
            }
        }
    }

    let mut meta = parse_info_struct(
        &parsed.info.data,
        parsed.info.raw_bytes.as_ref(),
        trackers,
        webseeds,
    )?;
    let nodes = parsed.nodes.and_then(|raw| wire::decode(raw.raw_bytes.0));
    if let Some((Value::List(nodes), _)) = nodes {
        meta.dht_nodes = nodes
            .iter()
            .filter_map(node_address)
            .take(MAX_ADDRESSES)
            .collect();
    }
    Ok(meta)
}

/// `[host, port]` as `host:port`.
fn node_address(node: &Value) -> Option<String> {
    let Value::List(node) = node else {
        return None;
    };
    let host = std::str::from_utf8(wire::bytes(node.first())).ok()?;
    let port: u16 = wire::whole_number(node.get(1)).filter(|port| *port > 0)?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
    (!host.is_empty() && host.len() <= 253 && host.bytes().all(plain))
        .then(|| format!("{host}:{port}"))
}

/// Verifies raw BEP-9 `ut_metadata` `info` dictionary bytes strictly against the
/// expected magnet `xt=` hash (`<= 16 MiB`) before parsing into [`TorrentMetadata`].
pub fn verify_bep9_info_dict(
    expected: &InfoHash,
    raw_info_bytes: &[u8],
) -> Result<TorrentMetadata, TorrentError> {
    if raw_info_bytes.len() > MAX_TORRENT_BYTES {
        return Err(TorrentError::TooLarge(raw_info_bytes.len()));
    }
    let v2_hash = match expected {
        InfoHash::V1(exp) => {
            let actual = sha1_bytes(raw_info_bytes);
            if actual != *exp {
                return Err(TorrentError::InfoHashMismatch {
                    expected: dm_storage::encode_hex_lower(exp),
                    computed: dm_storage::encode_hex_lower(&actual),
                });
            }
            None
        }
        InfoHash::V2(exp) => {
            let actual = sha256_bytes(raw_info_bytes);
            if actual != *exp {
                return Err(TorrentError::InfoHashMismatch {
                    expected: dm_storage::encode_hex_lower(exp),
                    computed: dm_storage::encode_hex_lower(&actual),
                });
            }
            Some(actual)
        }
    };

    let info: RawInfo<'_> = decode(raw_info_bytes)?;
    let mut meta = parse_info_struct(&info, raw_info_bytes, Vec::new(), Vec::new())?;
    meta.info_hash_v2 = v2_hash;
    Ok(meta)
}

/// Parses and validates a `magnet:?` URI (`xt=urn:btih:...` hex/base32,
/// `xt=urn:btmh:1220...`, `dn=`, `tr=`, `ws=`, `xs=`).
pub fn parse_magnet_uri(raw: &str) -> Result<MagnetLink, TorrentError> {
    if raw.len() > MAX_URL_BYTES * 4 {
        return Err(TorrentError::InvalidMagnet(
            "magnet URI too long".to_owned(),
        ));
    }
    if raw.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(TorrentError::InvalidMagnet(
            "magnet URI contains control characters".to_owned(),
        ));
    }
    let parsed = Url::parse(raw).map_err(|e| TorrentError::InvalidMagnet(e.to_string()))?;
    if parsed.scheme() != "magnet" {
        return Err(TorrentError::InvalidMagnet(
            "expected magnet: scheme".to_owned(),
        ));
    }

    let mut info_hash_v1: Option<[u8; 20]> = None;
    let mut info_hash_v2: Option<[u8; 32]> = None;
    let mut display_name: Option<String> = None;
    let mut trackers = Vec::new();
    let mut webseeds = Vec::new();
    let mut exact_sources = Vec::new();
    let mut seen_trackers = HashSet::new();
    let mut seen_webseeds = HashSet::new();
    let mut seen_exact_sources = HashSet::new();
    let mut peers = Vec::new();

    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "xt" => {
                if let Some(rest) = v.strip_prefix("urn:btih:") {
                    info_hash_v1 = Some(parse_btih(rest)?);
                } else if let Some(rest) = v.strip_prefix("urn:btmh:1220") {
                    info_hash_v2 = Some(parse_hex_32(rest)?);
                } else if let Some(rest) =
                    v.strip_prefix("urn:btmh:1220".to_ascii_uppercase().as_str())
                {
                    info_hash_v2 = Some(parse_hex_32(rest)?);
                } else {
                    return Err(TorrentError::InvalidMagnet(
                        "unsupported xt urn scheme".to_owned(),
                    ));
                }
            }
            "dn" => {
                if display_name.is_none() && !v.trim().is_empty() {
                    let clean = v.chars().take(242).filter(|c| !c.is_control()).collect();
                    display_name = Some(clean);
                }
            }
            "tr" => {
                if trackers.len() < MAX_TRACKERS
                    && let Some(clean) = validate_tracker_url(&v)
                    && seen_trackers.insert(clean.clone())
                {
                    trackers.push(clean);
                }
            }
            "ws" => {
                if webseeds.len() < MAX_WEBSEEDS
                    && let Some(clean) = validate_webseed_url(&v)
                    && seen_webseeds.insert(clean.clone())
                {
                    webseeds.push(clean);
                }
            }
            "xs" => {
                if exact_sources.len() < MAX_WEBSEEDS
                    && let Some(clean) = validate_webseed_url(&v)
                    && seen_exact_sources.insert(clean.clone())
                {
                    exact_sources.push(clean);
                }
            }
            "x.pe" => {
                if peers.len() < MAX_ADDRESSES
                    && let Ok(peer) = v.parse()
                {
                    peers.push(peer);
                }
            }
            _ => {}
        }
    }

    if info_hash_v1.is_none() && info_hash_v2.is_none() {
        return Err(TorrentError::MissingInfoHash);
    }

    Ok(MagnetLink {
        info_hash_v1,
        info_hash_v2,
        display_name,
        trackers,
        webseeds,
        exact_sources,
        peers,
    })
}

#[allow(clippy::too_many_lines)]
fn parse_info_struct(
    info: &RawInfo<'_>,
    raw_info_bytes: &[u8],
    trackers: Vec<String>,
    webseeds: Vec<String>,
) -> Result<TorrentMetadata, TorrentError> {
    if raw_info_bytes.len() > MAX_TORRENT_BYTES {
        return Err(TorrentError::TooLarge(raw_info_bytes.len()));
    }
    if !(MIN_TORRENT_PIECE_LENGTH_BYTES..=MAX_TORRENT_PIECE_LENGTH_BYTES)
        .contains(&info.piece_length)
    {
        return Err(TorrentError::InvalidPieceLength(info.piece_length));
    }

    let raw_pieces = info.pieces.as_ref();
    if raw_pieces.is_empty() || !raw_pieces.len().is_multiple_of(20) {
        return Err(TorrentError::InvalidPieces(format!(
            "pieces byte length {} is empty or not divisible by 20",
            raw_pieces.len()
        )));
    }
    let piece_count = raw_pieces.len() / 20;
    if piece_count > MAX_TORRENT_PIECES {
        return Err(TorrentError::TooManyPieces);
    }
    let (piece_chunks, _) = raw_pieces.as_chunks::<20>();
    let piece_hashes_v1: Vec<[u8; 20]> = piece_chunks.to_vec();

    let raw_name = info
        .name
        .as_ref()
        .ok_or_else(|| TorrentError::InvalidBencode("missing info.name".to_owned()))?;
    let name_str =
        std::str::from_utf8(raw_name.as_ref()).map_err(|_| TorrentError::UnsafePath {
            path: String::from_utf8_lossy(raw_name.as_ref()).into_owned(),
            reason: "non-UTF-8 torrent name".to_owned(),
        })?;
    let safe_name = validate_single_torrent_segment(name_str)?;

    let mut seen_folded = HashSet::new();
    let (is_multi_file, files, total_length) = if let Some(ref raw_files) = info.files {
        if raw_files.is_empty() {
            return Err(TorrentError::NoFiles);
        }
        if raw_files.len() > MAX_TORRENT_FILES {
            return Err(TorrentError::TooManyFiles);
        }
        let mut entries = Vec::with_capacity(raw_files.len());
        let mut cursor = 0u64;
        for (idx, rf) in raw_files.iter().enumerate() {
            if rf.symlink_path.is_some()
                || rf.attr.as_ref().is_some_and(|a| a.as_ref().contains(&b'l'))
            {
                return Err(TorrentError::ForbiddenSymlink(format!("file index {idx}")));
            }
            if rf.path.is_empty() {
                return Err(TorrentError::UnsafePath {
                    path: String::new(),
                    reason: "empty multi-file path list".to_owned(),
                });
            }
            let mut segments = Vec::with_capacity(rf.path.len() + 1);
            segments.push(safe_name.clone());
            for seg_bytes in &rf.path {
                let seg_str = std::str::from_utf8(seg_bytes.as_ref()).map_err(|_| {
                    TorrentError::UnsafePath {
                        path: String::from_utf8_lossy(seg_bytes.as_ref()).into_owned(),
                        reason: "non-UTF-8 path segment".to_owned(),
                    }
                })?;
                let safe_seg = validate_single_torrent_segment(seg_str)?;
                segments.push(safe_seg);
            }
            let rel = segments.join("/");
            validate_metalink_filename(&rel).map_err(|e| TorrentError::UnsafePath {
                path: rel.clone(),
                reason: e.to_string(),
            })?;
            let folded = rel.to_lowercase();
            if !seen_folded.insert(folded.clone()) {
                return Err(TorrentError::DuplicatePath(rel));
            }
            entries.push(TorrentFileEntry {
                index: idx,
                relative_path: rel,
                segments,
                length: rf.length,
                offset: cursor,
            });
            cursor = cursor
                .checked_add(rf.length)
                .ok_or_else(|| TorrentError::InvalidBencode("total length overflow".to_owned()))?;
        }
        (true, entries, cursor)
    } else {
        if info.symlink_path.is_some()
            || info
                .attr
                .as_ref()
                .is_some_and(|a| a.as_ref().contains(&b'l'))
        {
            return Err(TorrentError::ForbiddenSymlink(safe_name));
        }
        let len = info
            .length
            .ok_or_else(|| TorrentError::InvalidBencode("missing info.length".to_owned()))?;
        let entry = TorrentFileEntry {
            index: 0,
            relative_path: safe_name.clone(),
            segments: vec![safe_name.clone()],
            length: len,
            offset: 0,
        };
        (false, vec![entry], len)
    };

    if total_length > 0 {
        let expected_pieces = total_length.div_ceil(info.piece_length);
        if expected_pieces != piece_count as u64 {
            return Err(TorrentError::InvalidPieces(format!(
                "expected {expected_pieces} pieces for length {total_length} and piece_length {}, got {piece_count}",
                info.piece_length
            )));
        }
    }

    let info_hash_v1 = sha1_bytes(raw_info_bytes);
    let is_private = info.private == Some(1);

    Ok(TorrentMetadata {
        info_hash_v1,
        info_hash_v2: None,
        raw_info_bytes: raw_info_bytes.to_vec(),
        name: safe_name,
        is_private,
        is_multi_file,
        piece_length: info.piece_length,
        total_length,
        piece_hashes_v1,
        files,
        trackers,
        webseeds,
        dht_nodes: Vec::new(),
    })
}

fn validate_single_torrent_segment(raw: &str) -> Result<String, TorrentError> {
    if raw.contains('/') || raw.contains('\\') {
        return Err(TorrentError::UnsafePath {
            path: raw.chars().take(128).collect(),
            reason: "path separator inside single torrent segment".to_owned(),
        });
    }
    let clean = validate_metalink_filename(raw).map_err(|e| TorrentError::UnsafePath {
        path: raw.chars().take(128).collect(),
        reason: e.to_string(),
    })?;
    if Path::new(&clean).components().count() != 1 {
        return Err(TorrentError::UnsafePath {
            path: clean,
            reason: "expected single normal path component".to_owned(),
        });
    }
    Ok(clean)
}

fn validate_tracker_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_BYTES {
        return None;
    }
    if trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https" | "udp") {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    parsed.host_str()?;
    Some(parsed.as_str().to_owned())
}

fn validate_webseed_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_BYTES {
        return None;
    }
    if trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    parsed.host_str()?;
    Some(parsed.as_str().to_owned())
}

fn parse_btih(raw: &str) -> Result<[u8; 20], TorrentError> {
    if raw.len() == 40 {
        let mut out = [0u8; 20];
        decode_hex_exact(raw, &mut out)
            .map_err(|()| TorrentError::InvalidMagnet("invalid hex btih".to_owned()))?;
        Ok(out)
    } else if raw.len() == 32 {
        decode_base32_20(raw)
    } else {
        Err(TorrentError::InvalidMagnet(
            "btih must be 40 hex chars or 32 base32 chars".to_owned(),
        ))
    }
}

fn parse_hex_32(raw: &str) -> Result<[u8; 32], TorrentError> {
    if raw.len() != 64 {
        return Err(TorrentError::InvalidMagnet(
            "btmh SHA-256 hash must be 64 hex chars".to_owned(),
        ));
    }
    let mut out = [0u8; 32];
    decode_hex_exact(raw, &mut out)
        .map_err(|()| TorrentError::InvalidMagnet("invalid hex btmh".to_owned()))?;
    Ok(out)
}

fn decode_hex_exact(hex: &str, out: &mut [u8]) -> Result<(), ()> {
    if hex.len() != out.len() * 2 {
        return Err(());
    }
    let bytes = hex.as_bytes();
    for (i, dst) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[i * 2]).ok_or(())?;
        let lo = hex_nibble(bytes[i * 2 + 1]).ok_or(())?;
        *dst = (hi << 4) | lo;
    }
    Ok(())
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_base32_20(input: &str) -> Result<[u8; 20], TorrentError> {
    let mut out = [0u8; 20];
    let mut buffer = 0u64;
    let mut bits = 0u32;
    let mut out_idx = 0usize;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => u64::from(b - b'A'),
            b'a'..=b'z' => u64::from(b - b'a'),
            b'2'..=b'7' => u64::from(b - b'2' + 26),
            _ => {
                return Err(TorrentError::InvalidMagnet(
                    "invalid base32 character in btih".to_owned(),
                ));
            }
        };
        buffer = (buffer << 5) | val;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            let byte = u8::try_from((buffer >> bits) & 0xFF).unwrap_or(0);
            if out_idx < 20 {
                out[out_idx] = byte;
                out_idx += 1;
            }
        }
    }
    if out_idx != 20 {
        return Err(TorrentError::InvalidMagnet(
            "base32 btih did not decode to 20 bytes".to_owned(),
        ));
    }
    Ok(out)
}

/// Computes SHA-1 digest via workspace `aws-lc-rs` (zero `ring`).
pub fn sha1_bytes(data: &[u8]) -> [u8; 20] {
    let d = aws_digest(&SHA1_FOR_LEGACY_USE_ONLY, data);
    let mut out = [0u8; 20];
    out.copy_from_slice(d.as_ref());
    out
}

/// Computes SHA-256 digest via workspace `sha2`.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let d = Sha256::digest(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&d);
    out
}
