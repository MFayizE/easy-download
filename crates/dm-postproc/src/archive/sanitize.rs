//! Fail-closed archive member path sanitization (`T15`, `CVE-2026-58052`).

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// Maximum UTF-8 byte length allowed for a single archive member path.
pub const MAX_MEMBER_PATH_BYTES: usize = 4096;
/// Maximum UTF-8 byte length allowed for any single path component.
pub const MAX_COMPONENT_BYTES: usize = 200;

/// Errors returned when an archive member path fails security validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MemberPathError {
    #[error("empty or root-only archive member path")]
    Empty,
    #[error("archive member path exceeds maximum length")]
    TooLong,
    #[error("archive member path contains NUL or ASCII control character")]
    ControlChar,
    #[error("archive member path contains Unicode BiDi override/isolate character")]
    BidiChar,
    #[error("archive member path contains ':' (NTFS ADS / drive prefix / CVE-2026-58052)")]
    ColonOrAds,
    #[error("archive member path is absolute or UNC")]
    AbsoluteOrUnc,
    #[error("archive member path contains parent traversal (`..`)")]
    ParentTraversal,
    #[error("archive member path component is empty, `.`, or ends with dot/space")]
    UnsafeComponent,
    #[error("archive member path uses a reserved Windows device name: {0}")]
    WindowsReservedName(String),
    #[error("duplicate archive member path (case-insensitive collision): {0}")]
    DuplicatePath(String),
    #[error("resolved path escapes staging root")]
    EscapesStaging,
}

/// Returns `true` for Unicode BiDi override/isolate/mark characters that can
/// spoof file extensions (e.g., `cod\u{202E}gpj.exe`).
#[inline]
const fn is_bidi_char(c: char) -> bool {
    matches!(
        c,
        '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Returns `true` for Windows reserved device stems (case-insensitive),
/// including names with extensions such as `CON.txt` or `nul.tar.gz`.
fn is_windows_reserved_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or(component);
    let trimmed = stem.trim_end_matches([' ', '.']);
    let upper = trimmed.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Validates and normalizes a raw archive member path into a safe relative
/// `PathBuf` guaranteed to contain only normal components and zero traversal,
/// NTFS ADS (`:`), BiDi spoofing, control characters, or Windows reserved names.
///
/// Trailing `/` or `\` are ignored solely for directory detection by callers.
pub fn sanitize_member_path(raw: &str) -> Result<PathBuf, MemberPathError> {
    if raw.len() > MAX_MEMBER_PATH_BYTES {
        return Err(MemberPathError::TooLong);
    }
    if raw.is_empty() {
        return Err(MemberPathError::Empty);
    }
    for c in raw.chars() {
        if c == '\0' || c.is_control() {
            return Err(MemberPathError::ControlChar);
        }
        if is_bidi_char(c) {
            return Err(MemberPathError::BidiChar);
        }
        // Reject EVERY `:` unconditionally (blocks Windows drive letters `C:\`,
        // NTFS Alternate Data Streams `:Zone.Identifier:$DATA`, `::$DATA`, CVE-2026-58052).
        if c == ':' {
            return Err(MemberPathError::ColonOrAds);
        }
    }

    // Reject absolute POSIX paths, Windows rooted paths, and UNC paths (`\\server\share`).
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(MemberPathError::AbsoluteOrUnc);
    }

    let trimmed = raw.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return Err(MemberPathError::Empty);
    }

    let mut out = PathBuf::new();
    for segment in trimmed.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            return Err(MemberPathError::UnsafeComponent);
        }
        if segment == ".." {
            return Err(MemberPathError::ParentTraversal);
        }
        if segment.len() > MAX_COMPONENT_BYTES {
            return Err(MemberPathError::TooLong);
        }
        if segment.ends_with('.') || segment.ends_with(' ') {
            return Err(MemberPathError::UnsafeComponent);
        }
        if is_windows_reserved_name(segment) {
            return Err(MemberPathError::WindowsReservedName(segment.to_owned()));
        }
        // Defense in depth: verify Rust's path parser agrees this is a single Normal component.
        let mut parsed = Path::new(segment).components();
        match (parsed.next(), parsed.next()) {
            (Some(Component::Normal(_)), None) => {}
            _ => return Err(MemberPathError::UnsafeComponent),
        }
        out.push(segment);
    }

    if out.as_os_str().is_empty() {
        return Err(MemberPathError::Empty);
    }
    Ok(out)
}

/// Tracks seen archive member paths case-insensitively to prevent Windows/macOS
/// overwrite cloaking (e.g., `Readme.txt` followed by `readme.txt`).
#[derive(Debug, Default)]
pub struct SeenPaths {
    folded: HashSet<String>,
}

impl SeenPaths {
    pub fn record(&mut self, rel: &Path) -> Result<(), MemberPathError> {
        let key = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().to_lowercase()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if !self.folded.insert(key.clone()) {
            return Err(MemberPathError::DuplicatePath(key));
        }
        Ok(())
    }
}

/// Ensures `target_parent` (already created) canonicalizes strictly inside
/// `canonical_staging_root`.
pub fn verify_parent_inside_staging(
    canonical_staging_root: &Path,
    target_parent: &Path,
) -> Result<(), MemberPathError> {
    let canonical_parent = target_parent
        .canonicalize()
        .map_err(|_| MemberPathError::EscapesStaging)?;
    if !canonical_parent.starts_with(canonical_staging_root) {
        return Err(MemberPathError::EscapesStaging);
    }
    Ok(())
}

/// Strips Unix SUID, SGID, and sticky bits (`0o7000`) from an archive entry mode.
#[inline]
pub const fn sanitize_unix_file_mode(raw_mode: u32) -> u32 {
    let perm = raw_mode & 0o0777;
    if perm == 0 { 0o0644 } else { perm }
}

/// Returns `true` when a raw Unix `st_mode` represents a regular file (or omits type bits).
#[inline]
pub const fn is_allowed_unix_file_type(raw_mode: u32) -> bool {
    let kind = raw_mode & 0o170_000;
    kind == 0 || kind == 0o100_000
}

/// Returns `true` when a raw Unix `st_mode` represents a directory (or omits type bits).
#[inline]
pub const fn is_allowed_unix_dir_type(raw_mode: u32) -> bool {
    let kind = raw_mode & 0o170_000;
    kind == 0 || kind == 0o040_000
}
