//! Bounded, XXE-safe RFC 5854 Metalink v4 (`.meta4`) and v3 (`.metalink`) parser
//! built strictly on `roxmltree 0.21.3` with zero DTD/external entity resolution.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Component, Path};

use aws_lc_rs::digest::{Context as AwsCtx, SHA1_FOR_LEGACY_USE_ONLY, digest as aws_digest};
use dm_storage::encode_hex_lower;
use md5::Md5;
use roxmltree::{Document, Node, ParsingOptions};
use sha2::{Digest as _, Sha256, Sha512};
use url::Url;

/// Hard maximum Metalink XML document size (`1 MiB`).
pub const MAX_METALINK_BYTES: usize = 1024 * 1024;
/// Maximum distinct `<file>` entries accepted in one Metalink document.
pub const MAX_FILES_PER_METALINK: usize = 1024;
/// Maximum validated `http`/`https` mirror URLs retained per file.
pub const MAX_MIRRORS_PER_FILE: usize = 64;
/// Maximum piece hashes accepted per file.
pub const MAX_PIECES_PER_FILE: usize = 100_000;
/// Minimum allowed piece length (`16 KiB`) when `<pieces>` is declared.
pub const MIN_PIECE_LENGTH_BYTES: u64 = 16 * 1024;
/// Maximum allowed piece length (`32 MiB`) to keep per-piece verification RAM bounded.
pub const MAX_PIECE_LENGTH_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum allowed mirror URL byte length (`8 KiB`).
pub const MAX_MIRROR_URL_BYTES: usize = 8 * 1024;
/// Maximum allowed single-component filename length (`<= 242` bytes for `.ddpart` + ` (999)` headroom).
pub const MAX_FILENAME_BYTES: usize = 242;
/// Maximum allowed single segment byte length in a relative Metalink path.
pub const MAX_COMPONENT_BYTES: usize = 200;
/// Maximum allowed total byte length for a multi-segment relative Metalink path.
pub const MAX_RELATIVE_PATH_BYTES: usize = 4096;
/// Hard XML node limit defense-in-depth alongside `allow_dtd: false`.
const MAX_XML_NODES: u32 = 250_000;

const METALINK_V4_NS: &str = "urn:ietf:params:xml:ns:metalink";
const METALINK_V3_NS: &str = "http://www.metalinker.org/";
const STREAM_BUF_BYTES: usize = 256 * 1024;

const WINDOWS_RESERVED_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Metalink specification version detected from the document root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetalinkVersion {
    /// RFC 5854 Metalink v4 (`.meta4`).
    V4,
    /// Legacy Metalink v3 (`.metalink`).
    V3,
}

/// Supported Metalink digest algorithms ordered by cryptographic strength.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetalinkHashAlgo {
    Sha512,
    Sha256,
    Sha1,
    Md5,
}

impl MetalinkHashAlgo {
    /// Parses a Metalink `type` attribute case-insensitively.
    pub fn parse_label(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sha-512" | "sha512" => Some(Self::Sha512),
            "sha-256" | "sha256" => Some(Self::Sha256),
            "sha-1" | "sha1" => Some(Self::Sha1),
            "md5" => Some(Self::Md5),
            _ => None,
        }
    }

    /// Lower rank means stronger cryptographic preference (`Sha512` = 0 .. `Md5` = 3).
    pub const fn preference_rank(self) -> u8 {
        match self {
            Self::Sha512 => 0,
            Self::Sha256 => 1,
            Self::Sha1 => 2,
            Self::Md5 => 3,
        }
    }

    /// Exact expected lowercase hex character length for this digest.
    pub const fn expected_hex_len(self) -> usize {
        match self {
            Self::Sha512 => 128,
            Self::Sha256 => 64,
            Self::Sha1 => 40,
            Self::Md5 => 32,
        }
    }

    /// Computes the lowercase hex digest of an in-memory buffer.
    pub fn compute_hex(self, data: &[u8]) -> String {
        match self {
            Self::Sha512 => {
                let d = Sha512::digest(data);
                encode_hex_lower(&d)
            }
            Self::Sha256 => {
                let d = Sha256::digest(data);
                encode_hex_lower(&d)
            }
            Self::Sha1 => {
                let d = aws_digest(&SHA1_FOR_LEGACY_USE_ONLY, data);
                encode_hex_lower(d.as_ref())
            }
            Self::Md5 => {
                let d = Md5::digest(data);
                encode_hex_lower(&d)
            }
        }
    }

    /// Streams a file in `256 KiB` chunks and returns its lowercase hex digest.
    pub fn compute_file_hex(self, path: &Path) -> Result<String, std::io::Error> {
        let mut file = std::fs::File::open(path)?;
        let mut buf = vec![0u8; STREAM_BUF_BYTES];
        match self {
            Self::Sha512 => {
                let mut h = Sha512::new();
                loop {
                    let n = file.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                }
                Ok(encode_hex_lower(&h.finalize()))
            }
            Self::Sha256 => {
                let mut h = Sha256::new();
                loop {
                    let n = file.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                }
                Ok(encode_hex_lower(&h.finalize()))
            }
            Self::Sha1 => {
                let mut h = AwsCtx::new(&SHA1_FOR_LEGACY_USE_ONLY);
                loop {
                    let n = file.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                }
                Ok(encode_hex_lower(h.finish().as_ref()))
            }
            Self::Md5 => {
                let mut h = Md5::new();
                loop {
                    let n = file.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                }
                Ok(encode_hex_lower(&h.finalize()))
            }
        }
    }
}

/// Validated lowercase hex digest declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetalinkHash {
    pub algo: MetalinkHashAlgo,
    pub hex: String,
}

/// Validated piece-hash table enabling per-piece verification & poisoned-mirror recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetalinkPieces {
    pub algo: MetalinkHashAlgo,
    pub piece_length: u64,
    pub hashes: Vec<String>,
}

/// Validated, normalized `http`/`https` mirror entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetalinkMirror {
    pub url: String,
    /// Normalized priority key (smaller = higher priority).
    pub rank: u32,
    pub location: Option<String>,
}

/// Parsed and sanitized Metalink `<file>` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetalinkFile {
    /// Safe normalized relative filename/path (forward slashes, normal segments only).
    pub name: String,
    pub size: Option<u64>,
    pub hashes: Vec<MetalinkHash>,
    /// Strongest digest present in `hashes` (`sha-512` > `sha-256` > `sha-1` > `md5`).
    pub preferred_hash: Option<MetalinkHash>,
    pub pieces: Option<MetalinkPieces>,
    /// Deduplicated, priority-ordered `http`/`https` mirrors (`1..=64`).
    pub mirrors: Vec<MetalinkMirror>,
}

/// Parsed Metalink document (v4 or v3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetalinkDocument {
    pub version: MetalinkVersion,
    pub files: Vec<MetalinkFile>,
}

/// Errors produced during bounded Metalink XML parsing and validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MetalinkError {
    #[error("metalink document exceeds maximum size of {MAX_METALINK_BYTES} bytes ({0} bytes)")]
    TooLarge(usize),
    #[error("metalink document is not valid UTF-8")]
    InvalidUtf8,
    #[error("invalid or disallowed metalink XML (DTD/XXE/malformed): {0}")]
    InvalidXml(String),
    #[error("unsupported metalink format or namespace")]
    UnsupportedFormat,
    #[error("invalid or unsafe metalink filename `{name}`: {reason}")]
    InvalidFilename { name: String, reason: &'static str },
    #[error("metalink document contains no <file> entries")]
    NoFiles,
    #[error("metalink document exceeds maximum of {MAX_FILES_PER_METALINK} files")]
    TooManyFiles,
    #[error("invalid <size> value: {0}")]
    InvalidSize(String),
    #[error("invalid <hash> digest for algorithm {algo}: {reason}")]
    InvalidHash { algo: String, reason: &'static str },
    #[error("invalid <pieces> metadata: {0}")]
    InvalidPieces(String),
    #[error("metalink <pieces> exceeds maximum of {MAX_PIECES_PER_FILE} pieces")]
    TooManyPieces,
    #[error(
        "piece count mismatch: expected {expected} for size {size} and piece length {piece_length}, got {actual}"
    )]
    PieceCountMismatch {
        expected: u64,
        actual: u64,
        size: u64,
        piece_length: u64,
    },
    #[error("metalink file `{0}` has no valid http/https mirrors")]
    NoValidMirrors(String),
}

/// Parses raw Metalink bytes (`<= 1 MiB`) strictly with `roxmltree` (`allow_dtd: false`).
pub fn parse_metalink(bytes: &[u8]) -> Result<MetalinkDocument, MetalinkError> {
    if bytes.len() > MAX_METALINK_BYTES {
        return Err(MetalinkError::TooLarge(bytes.len()));
    }
    let xml = std::str::from_utf8(bytes).map_err(|_| MetalinkError::InvalidUtf8)?;
    parse_metalink_str(xml)
}

/// Parses a Metalink XML string (`<= 1 MiB`) strictly with `roxmltree` (`allow_dtd: false`).
pub fn parse_metalink_str(xml: &str) -> Result<MetalinkDocument, MetalinkError> {
    if xml.len() > MAX_METALINK_BYTES {
        return Err(MetalinkError::TooLarge(xml.len()));
    }
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_XML_NODES,
        entity_resolver: None,
    };
    let doc = Document::parse_with_options(xml, options)
        .map_err(|e| MetalinkError::InvalidXml(e.to_string()))?;

    let root = doc.root_element();
    if root.tag_name().name() != "metalink" {
        return Err(MetalinkError::UnsupportedFormat);
    }

    let root_ns = root.tag_name().namespace();
    let version = match root_ns {
        Some(METALINK_V4_NS) => MetalinkVersion::V4,
        Some(METALINK_V3_NS) => MetalinkVersion::V3,
        None if root.attribute("version") == Some("3.0") => MetalinkVersion::V3,
        _ => return Err(MetalinkError::UnsupportedFormat),
    };

    let files = match version {
        MetalinkVersion::V4 => parse_v4_files(root, root_ns)?,
        MetalinkVersion::V3 => parse_v3_files(root, root_ns)?,
    };

    if files.is_empty() {
        return Err(MetalinkError::NoFiles);
    }
    Ok(MetalinkDocument { version, files })
}

/// Strictly validates a Metalink `<file name="...">` attribute, failing closed
/// on traversal (`..`), absolute/UNC paths, NTFS ADS/drive colons (`:`), NUL or
/// control characters, Unicode BiDi overrides, trailing dot/space, and Windows
/// reserved device stems (`CON..LPT9`).
pub fn validate_metalink_filename(raw: &str) -> Result<String, MetalinkError> {
    let invalid = |reason: &'static str| MetalinkError::InvalidFilename {
        name: raw.chars().take(128).collect(),
        reason,
    };

    if raw.is_empty() {
        return Err(invalid("empty filename"));
    }
    if raw.len() > MAX_RELATIVE_PATH_BYTES {
        return Err(invalid("filename exceeds maximum path length"));
    }
    for c in raw.chars() {
        if c == '\0' || c.is_control() {
            return Err(invalid("contains NUL or ASCII control character"));
        }
        if is_bidi_char(c) {
            return Err(invalid("contains Unicode BiDi override/isolate character"));
        }
        if matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            return Err(invalid(
                "contains forbidden character (':' ADS/drive or wildcard)",
            ));
        }
    }
    if raw.starts_with('/') || raw.starts_with('\\') || raw.ends_with('/') || raw.ends_with('\\') {
        return Err(invalid("absolute, UNC, or trailing-separator path"));
    }

    let mut clean_segments = Vec::new();
    for seg in raw.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            return Err(invalid("empty or '.' path segment"));
        }
        if seg == ".." {
            return Err(invalid("parent traversal '..' is forbidden"));
        }
        if seg.len() > MAX_COMPONENT_BYTES {
            return Err(invalid("path component exceeds 200 bytes"));
        }
        if seg.ends_with('.') || seg.ends_with(' ') || seg.starts_with(' ') {
            return Err(invalid("leading/trailing dot or space in path component"));
        }
        if is_windows_reserved_stem(seg) {
            return Err(invalid("reserved Windows device name"));
        }
        let mut comps = Path::new(seg).components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => return Err(invalid("non-normal path component")),
        }
        clean_segments.push(seg);
    }

    if clean_segments.is_empty() {
        return Err(invalid("no valid path segments"));
    }
    if clean_segments.len() == 1 && clean_segments[0].len() > MAX_FILENAME_BYTES {
        return Err(invalid("single filename exceeds 242 bytes"));
    }

    Ok(clean_segments.join("/"))
}

fn parse_v4_files(
    root: Node<'_, '_>,
    ns: Option<&str>,
) -> Result<Vec<MetalinkFile>, MetalinkError> {
    let mut files = Vec::new();
    for child in root.children().filter(|n| is_elem(*n, "file", ns)) {
        if files.len() >= MAX_FILES_PER_METALINK {
            return Err(MetalinkError::TooManyFiles);
        }
        files.push(parse_v4_file(child, ns)?);
    }
    Ok(files)
}

fn parse_v4_file(node: Node<'_, '_>, ns: Option<&str>) -> Result<MetalinkFile, MetalinkError> {
    let raw_name = node
        .attribute("name")
        .ok_or(MetalinkError::InvalidFilename {
            name: String::new(),
            reason: "missing name attribute",
        })?;
    let name = validate_metalink_filename(raw_name)?;

    let mut size: Option<u64> = None;
    let mut hashes: Vec<MetalinkHash> = Vec::new();
    let mut best_pieces: Option<MetalinkPieces> = None;
    let mut raw_mirrors: Vec<(MetalinkMirror, usize)> = Vec::new();

    for child in node.children().filter(Node::is_element) {
        if child.tag_name().namespace() != ns {
            continue;
        }
        match child.tag_name().name() {
            "size" => {
                if size.is_none() {
                    size = Some(parse_size_text(child.text().unwrap_or(""))?);
                }
            }
            "hash" => {
                if let Some(h) = parse_hash_element(child)? {
                    hashes.push(h);
                }
            }
            "pieces" => {
                if let Some(p) = parse_pieces_element(child, ns, false)? {
                    replace_if_stronger_pieces(&mut best_pieces, p);
                }
            }
            "url" => {
                let rank = child
                    .attribute("priority")
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .filter(|&p| p >= 1)
                    .unwrap_or(u32::MAX);
                let location = clean_location(child.attribute("location"));
                if let Some(url) = validate_mirror_url(child.text().unwrap_or("")) {
                    let order = raw_mirrors.len();
                    raw_mirrors.push((
                        MetalinkMirror {
                            url,
                            rank,
                            location,
                        },
                        order,
                    ));
                }
            }
            _ => {}
        }
    }

    finalize_metalink_file(name, size, hashes, best_pieces, raw_mirrors)
}

fn parse_v3_files(
    root: Node<'_, '_>,
    ns: Option<&str>,
) -> Result<Vec<MetalinkFile>, MetalinkError> {
    let mut files = Vec::new();
    for files_container in root.children().filter(|n| is_elem(*n, "files", ns)) {
        for file_node in files_container
            .children()
            .filter(|n| is_elem(*n, "file", ns))
        {
            if files.len() >= MAX_FILES_PER_METALINK {
                return Err(MetalinkError::TooManyFiles);
            }
            files.push(parse_v3_file(file_node, ns)?);
        }
    }
    Ok(files)
}

fn parse_v3_file(node: Node<'_, '_>, ns: Option<&str>) -> Result<MetalinkFile, MetalinkError> {
    let raw_name = node
        .attribute("name")
        .ok_or(MetalinkError::InvalidFilename {
            name: String::new(),
            reason: "missing name attribute",
        })?;
    let name = validate_metalink_filename(raw_name)?;

    let mut size: Option<u64> = None;
    let mut hashes: Vec<MetalinkHash> = Vec::new();
    let mut best_pieces: Option<MetalinkPieces> = None;
    let mut raw_mirrors: Vec<(MetalinkMirror, usize)> = Vec::new();

    for child in node.children().filter(Node::is_element) {
        if child.tag_name().namespace() != ns {
            continue;
        }
        match child.tag_name().name() {
            "size" => {
                if size.is_none() {
                    size = Some(parse_size_text(child.text().unwrap_or(""))?);
                }
            }
            "verification" => {
                for vchild in child.children().filter(Node::is_element) {
                    if vchild.tag_name().namespace() != ns {
                        continue;
                    }
                    match vchild.tag_name().name() {
                        "hash" => {
                            if let Some(h) = parse_hash_element(vchild)? {
                                hashes.push(h);
                            }
                        }
                        "pieces" => {
                            if let Some(p) = parse_pieces_element(vchild, ns, true)? {
                                replace_if_stronger_pieces(&mut best_pieces, p);
                            }
                        }
                        _ => {}
                    }
                }
            }
            "resources" => {
                for rchild in child.children().filter(|n| is_elem(*n, "url", ns)) {
                    let url_type = rchild
                        .attribute("type")
                        .map(|t| t.trim().to_ascii_lowercase());
                    if let Some(ref t) = url_type
                        && t != "http"
                        && t != "https"
                    {
                        continue;
                    }
                    // v3 higher preference (0..=100) => lower normalized rank.
                    let rank = rchild
                        .attribute("preference")
                        .and_then(|v| v.trim().parse::<u32>().ok())
                        .map_or(u32::MAX, |pref| 100u32.saturating_sub(pref.min(100)));
                    let location = clean_location(rchild.attribute("location"));
                    if let Some(url) = validate_mirror_url(rchild.text().unwrap_or("")) {
                        let order = raw_mirrors.len();
                        raw_mirrors.push((
                            MetalinkMirror {
                                url,
                                rank,
                                location,
                            },
                            order,
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    finalize_metalink_file(name, size, hashes, best_pieces, raw_mirrors)
}

fn finalize_metalink_file(
    name: String,
    size: Option<u64>,
    hashes: Vec<MetalinkHash>,
    pieces: Option<MetalinkPieces>,
    raw_mirrors: Vec<(MetalinkMirror, usize)>,
) -> Result<MetalinkFile, MetalinkError> {
    if let (Some(total_size), Some(p)) = (size, &pieces)
        && total_size > 0
    {
        let expected = total_size.div_ceil(p.piece_length);
        let actual = p.hashes.len() as u64;
        if expected != actual {
            return Err(MetalinkError::PieceCountMismatch {
                expected,
                actual,
                size: total_size,
                piece_length: p.piece_length,
            });
        }
    }

    let mirrors = normalize_and_cap_mirrors(raw_mirrors);
    if mirrors.is_empty() {
        return Err(MetalinkError::NoValidMirrors(name));
    }

    let preferred_hash = hashes
        .iter()
        .min_by_key(|h| h.algo.preference_rank())
        .cloned();

    Ok(MetalinkFile {
        name,
        size,
        hashes,
        preferred_hash,
        pieces,
        mirrors,
    })
}

fn normalize_and_cap_mirrors(raw_mirrors: Vec<(MetalinkMirror, usize)>) -> Vec<MetalinkMirror> {
    let mut best_by_url: HashMap<String, (MetalinkMirror, usize)> = HashMap::new();
    for (mirror, order) in raw_mirrors {
        match best_by_url.get_mut(&mirror.url) {
            Some((existing, existing_order)) => {
                if mirror.rank < existing.rank {
                    existing.rank = mirror.rank;
                    if existing.location.is_none() {
                        existing.location = mirror.location;
                    }
                    *existing_order = (*existing_order).min(order);
                }
            }
            None => {
                best_by_url.insert(mirror.url.clone(), (mirror, order));
            }
        }
    }

    let mut ranked: Vec<(MetalinkMirror, usize)> = best_by_url.into_values().collect();
    ranked.sort_by_key(|(m, order)| (m.rank, *order));
    ranked.truncate(MAX_MIRRORS_PER_FILE);
    ranked.into_iter().map(|(m, _)| m).collect()
}

fn parse_size_text(raw: &str) -> Result<u64, MetalinkError> {
    let trimmed = raw.trim();
    trimmed
        .parse::<u64>()
        .map_err(|_| MetalinkError::InvalidSize(trimmed.chars().take(64).collect()))
}

fn parse_hash_element(node: Node<'_, '_>) -> Result<Option<MetalinkHash>, MetalinkError> {
    let Some(algo_label) = node.attribute("type") else {
        return Ok(None);
    };
    let Some(algo) = MetalinkHashAlgo::parse_label(algo_label) else {
        // Ignore unknown future hash types cleanly (forward-compatible per RFC 5854).
        return Ok(None);
    };
    let hex = validate_hex_digest(algo, node.text().unwrap_or(""), algo_label)?;
    Ok(Some(MetalinkHash { algo, hex }))
}

fn parse_pieces_element(
    node: Node<'_, '_>,
    ns: Option<&str>,
    allow_piece_attr: bool,
) -> Result<Option<MetalinkPieces>, MetalinkError> {
    let Some(algo_label) = node.attribute("type") else {
        return Err(MetalinkError::InvalidPieces(
            "missing type attribute on <pieces>".to_owned(),
        ));
    };
    let Some(algo) = MetalinkHashAlgo::parse_label(algo_label) else {
        return Ok(None);
    };

    let raw_len = node
        .attribute("length")
        .ok_or_else(|| MetalinkError::InvalidPieces("missing length attribute".to_owned()))?;
    let piece_length = raw_len
        .trim()
        .parse::<u64>()
        .map_err(|_| MetalinkError::InvalidPieces("invalid piece length integer".to_owned()))?;
    if !(MIN_PIECE_LENGTH_BYTES..=MAX_PIECE_LENGTH_BYTES).contains(&piece_length) {
        return Err(MetalinkError::InvalidPieces(format!(
            "piece length {piece_length} outside allowed range {MIN_PIECE_LENGTH_BYTES}..={MAX_PIECE_LENGTH_BYTES}"
        )));
    }

    let mut indexed_hashes: Vec<(Option<usize>, String)> = Vec::new();
    for hnode in node.children().filter(|n| is_elem(*n, "hash", ns)) {
        if indexed_hashes.len() >= MAX_PIECES_PER_FILE {
            return Err(MetalinkError::TooManyPieces);
        }
        let hex = validate_hex_digest(algo, hnode.text().unwrap_or(""), algo_label)?;
        let piece_idx = if allow_piece_attr {
            match hnode.attribute("piece") {
                Some(raw_idx) => {
                    let parsed = raw_idx.trim().parse::<usize>().map_err(|_| {
                        MetalinkError::InvalidPieces("invalid piece index attribute".to_owned())
                    })?;
                    if parsed >= MAX_PIECES_PER_FILE {
                        return Err(MetalinkError::TooManyPieces);
                    }
                    Some(parsed)
                }
                None => None,
            }
        } else {
            None
        };
        indexed_hashes.push((piece_idx, hex));
    }

    if indexed_hashes.is_empty() {
        return Err(MetalinkError::InvalidPieces(
            "<pieces> contains no <hash> elements".to_owned(),
        ));
    }

    let hashes = if allow_piece_attr && indexed_hashes.iter().any(|(idx, _)| idx.is_some()) {
        let count = indexed_hashes.len();
        let mut ordered: Vec<Option<String>> = vec![None; count];
        for (idx_opt, hex) in indexed_hashes {
            let idx = idx_opt.ok_or_else(|| {
                MetalinkError::InvalidPieces("mixed indexed and unindexed piece hashes".to_owned())
            })?;
            if idx >= count {
                return Err(MetalinkError::InvalidPieces(
                    "piece index out of range".to_owned(),
                ));
            }
            if ordered[idx].is_some() {
                return Err(MetalinkError::InvalidPieces(
                    "duplicate piece index in <pieces>".to_owned(),
                ));
            }
            ordered[idx] = Some(hex);
        }
        ordered
            .into_iter()
            .collect::<Option<Vec<String>>>()
            .ok_or_else(|| {
                MetalinkError::InvalidPieces("non-contiguous piece indices".to_owned())
            })?
    } else {
        indexed_hashes.into_iter().map(|(_, hex)| hex).collect()
    };

    Ok(Some(MetalinkPieces {
        algo,
        piece_length,
        hashes,
    }))
}

fn replace_if_stronger_pieces(slot: &mut Option<MetalinkPieces>, candidate: MetalinkPieces) {
    match slot {
        Some(existing) if existing.algo.preference_rank() <= candidate.algo.preference_rank() => {}
        _ => *slot = Some(candidate),
    }
}

fn validate_hex_digest(
    algo: MetalinkHashAlgo,
    raw: &str,
    algo_label: &str,
) -> Result<String, MetalinkError> {
    let trimmed = raw.trim();
    if trimmed.len() != algo.expected_hex_len() {
        return Err(MetalinkError::InvalidHash {
            algo: algo_label.chars().take(32).collect(),
            reason: "unexpected hex digest length",
        });
    }
    if !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(MetalinkError::InvalidHash {
            algo: algo_label.chars().take(32).collect(),
            reason: "non-hexadecimal character in digest",
        });
    }
    Ok(trimmed.to_ascii_lowercase())
}

fn validate_mirror_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_MIRROR_URL_BYTES {
        return None;
    }
    // Reject embedded CR/LF/NUL/control chars before WHATWG URL parsing silently strips them.
    if trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    parsed.host_str()?;
    Some(parsed.as_str().to_owned())
}

fn clean_location(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() || s.len() > 16 || s.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return None;
    }
    Some(s.to_ascii_lowercase())
}

#[inline]
fn is_elem(node: Node<'_, '_>, name: &str, ns: Option<&str>) -> bool {
    node.is_element() && node.tag_name().name() == name && node.tag_name().namespace() == ns
}

#[inline]
const fn is_bidi_char(c: char) -> bool {
    matches!(
        c,
        '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{061C}'
    )
}

fn is_windows_reserved_stem(segment: &str) -> bool {
    let primary = segment
        .split('.')
        .next()
        .unwrap_or(segment)
        .trim_end_matches([' ', '.']);
    WINDOWS_RESERVED_STEMS
        .iter()
        .any(|reserved| primary.eq_ignore_ascii_case(reserved))
}
