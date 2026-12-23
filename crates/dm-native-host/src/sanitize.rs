//! Pure sanitization of everything the browser extension may supply: URLs, filename hints, and
//! request headers. The host rebuilds the header map from scratch; nothing is passed through.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use url::Url;

/// Maximum URL length in bytes.
pub const MAX_URL_BYTES: usize = 8 * 1024;
/// Maximum filename-hint length in bytes.
pub const MAX_FILENAME_BYTES: usize = 255;
/// Maximum folder-path length in bytes.
pub const MAX_FOLDER_BYTES: usize = 1024;
/// Maximum number of headers accepted per item (before dropping).
pub const MAX_HEADERS: usize = 5;
/// Maximum `Cookie` header value size.
pub const MAX_COOKIE_BYTES: usize = 8 * 1024;
/// Maximum total header bytes (names + values) per item.
pub const MAX_HEADERS_TOTAL_BYTES: usize = 16 * 1024;

/// Why an input was refused. Display strings never echo the offending input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SanitizeError {
    #[error("empty value")]
    Empty,
    #[error("value too long")]
    TooLong,
    #[error("control characters or whitespace not allowed")]
    ControlCharacters,
    #[error("invalid URL")]
    InvalidUrl,
    #[error("only http and https URLs are supported")]
    UnsupportedScheme,
    #[error("invalid filename hint")]
    InvalidFilename,
    #[error("invalid folder")]
    InvalidFolder,
    #[error("invalid download id")]
    InvalidId,
    #[error("header rejected")]
    HeaderRejected,
}

/// Consent flags the extension asserts for one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsentFlags {
    pub cookies: bool,
    pub authorization: bool,
}

/// Result of header sanitization.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SanitizedHeaders {
    /// Allowed headers with canonical names.
    pub headers: BTreeMap<String, String>,
    /// Number of headers that were valid but not forwarded (not allowlisted or not consented).
    pub dropped: u32,
}

/// Validates a download/referrer URL: `http`/`https`, at most 8 KiB, no whitespace or control
/// characters (the `url` crate silently strips tabs/newlines, so they are rejected *before*
/// parsing), and a non-empty host. Returns the normalized URL.
pub fn validate_url(raw: &str) -> Result<String, SanitizeError> {
    if raw.is_empty() {
        return Err(SanitizeError::Empty);
    }
    if raw.len() > MAX_URL_BYTES {
        return Err(SanitizeError::TooLong);
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(SanitizeError::ControlCharacters);
    }
    let parsed = Url::parse(raw).map_err(|_| SanitizeError::InvalidUrl)?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => return Err(SanitizeError::UnsupportedScheme),
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(SanitizeError::InvalidUrl);
    }
    Ok(parsed.into())
}

/// Validates a filename *hint*: non-empty, at most 255 bytes, no path separators and no control
/// characters. The daemon's `SafeDestPath` remains authoritative.
pub fn sanitize_filename_hint(raw: &str) -> Result<String, SanitizeError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(SanitizeError::InvalidFilename);
    }
    if trimmed.len() > MAX_FILENAME_BYTES {
        return Err(SanitizeError::InvalidFilename);
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err(SanitizeError::InvalidFilename);
    }
    Ok(trimmed.to_owned())
}

/// Validates a folder: absolute, at most 1 KiB, no control characters and no `.` or `..` part.
/// Whether it lies inside the download folder is checked by [`resolve_inside_folder`].
pub fn validate_folder(raw: &str) -> Result<PathBuf, SanitizeError> {
    if raw.is_empty() || raw.len() > MAX_FOLDER_BYTES || raw.chars().any(char::is_control) {
        return Err(SanitizeError::InvalidFolder);
    }
    // `Path::components` silently drops `.` parts, so the text is checked as well.
    if raw
        .split(['/', '\\'])
        .any(|part| part == "." || part == "..")
    {
        return Err(SanitizeError::InvalidFolder);
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(SanitizeError::InvalidFolder);
    }
    Ok(path)
}

/// Proves that `folder` is `root` or below it once links are followed, and returns where it is.
///
/// The rules are those of `dm_ipc::caller::confine_to_root`, which jails remote callers:
/// * the root must exist; it and the deepest existing ancestor of `folder` are canonicalized, so
///   a symlink or junction that leads out of the root is refused even below a folder that does
///   not exist yet, and so is a dangling link;
/// * on Windows no part may contain `:` (an alternate data stream); parts that do not exist yet
///   may contain neither `:` nor control characters on any system.
///
/// The result is spelled from `root` as given, so it carries no `\\?\` prefix on Windows.
pub fn resolve_inside_folder(folder: &Path, root: &Path) -> Result<PathBuf, SanitizeError> {
    let refused = SanitizeError::InvalidFolder;
    let has_parent = |p: &Path| p.components().any(|c| c == Component::ParentDir);
    if !root.is_absolute() || !folder.is_absolute() || has_parent(root) || has_parent(folder) {
        return Err(refused);
    }
    #[cfg(windows)]
    if folder
        .components()
        .any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().contains(':')))
    {
        return Err(refused);
    }
    let canon_root = std::fs::canonicalize(root).map_err(|_| refused)?;
    let mut existing = folder.to_path_buf();
    let mut tail = Vec::new();
    while std::fs::symlink_metadata(&existing).is_err() {
        let name = existing.file_name().ok_or(refused)?.to_os_string();
        if name
            .to_string_lossy()
            .chars()
            .any(|c| c == ':' || c.is_control())
        {
            return Err(refused);
        }
        tail.push(name);
        if !existing.pop() {
            return Err(refused);
        }
    }
    let mut resolved = std::fs::canonicalize(&existing).map_err(|_| refused)?;
    resolved.extend(tail.iter().rev());
    let inside = resolved.strip_prefix(&canon_root).map_err(|_| refused)?;
    Ok(if inside.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(inside)
    })
}

/// Validates a daemon download id (UUID `8-4-4-4-12` hex shape).
pub fn validate_download_id(raw: &str) -> Result<&str, SanitizeError> {
    let bytes = raw.as_bytes();
    let ok = bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
    if ok {
        Ok(raw)
    } else {
        Err(SanitizeError::InvalidId)
    }
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(is_token_char)
}

/// Header values may contain visible ASCII, space and horizontal tab only.
fn is_valid_header_value(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b == b'\t' || (0x20..=0x7e).contains(&b))
}

fn canonical_name(lower: &str) -> Option<&'static str> {
    match lower {
        "cookie" => Some("Cookie"),
        "authorization" => Some("Authorization"),
        "user-agent" => Some("User-Agent"),
        "accept" => Some("Accept"),
        "accept-language" => Some("Accept-Language"),
        _ => None,
    }
}

/// Rebuilds the header map from scratch.
///
/// * Rejects the whole item (`HeaderRejected`) on: more than [`MAX_HEADERS`] headers, a name that
///   is not an RFC 7230 token, a value with control/non-ASCII bytes (CR, LF, NUL, `0x7f`, ...),
///   case-insensitive duplicate names, `Cookie` over [`MAX_COOKIE_BYTES`], or a total over
///   [`MAX_HEADERS_TOTAL_BYTES`].
/// * Forwards only `Cookie` (when `consent.cookies`), `Authorization` (when
///   `consent.authorization`), `User-Agent`, `Accept`, `Accept-Language`.
/// * Every other valid header (e.g. `Range`, `Accept-Encoding`, `Host`) is dropped and counted.
pub fn sanitize_headers(
    input: &BTreeMap<String, String>,
    consent: ConsentFlags,
) -> Result<SanitizedHeaders, SanitizeError> {
    if input.len() > MAX_HEADERS {
        return Err(SanitizeError::HeaderRejected);
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut total = 0usize;
    let mut out = SanitizedHeaders::default();
    for (name, value) in input {
        if !is_valid_header_name(name) || !is_valid_header_value(value) {
            return Err(SanitizeError::HeaderRejected);
        }
        let lower = name.to_ascii_lowercase();
        if !seen.insert(lower.clone()) {
            return Err(SanitizeError::HeaderRejected);
        }
        total += name.len() + value.len();
        if total > MAX_HEADERS_TOTAL_BYTES {
            return Err(SanitizeError::HeaderRejected);
        }
        if lower == "cookie" && value.len() > MAX_COOKIE_BYTES {
            return Err(SanitizeError::HeaderRejected);
        }
        let allowed = match canonical_name(&lower) {
            Some("Cookie") => consent.cookies,
            Some("Authorization") => consent.authorization,
            Some(_) => true,
            None => false,
        };
        match (allowed, canonical_name(&lower)) {
            (true, Some(canon)) => {
                out.headers.insert(canon.to_owned(), value.clone());
            }
            _ => out.dropped += 1,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    const NONE: ConsentFlags = ConsentFlags {
        cookies: false,
        authorization: false,
    };
    const COOKIES: ConsentFlags = ConsentFlags {
        cookies: true,
        authorization: false,
    };
    const BOTH: ConsentFlags = ConsentFlags {
        cookies: true,
        authorization: true,
    };

    #[test]
    fn url_accepts_http_https_and_normalizes() {
        assert_eq!(
            validate_url("HTTP://Example.COM/a.iso?x=1").as_deref(),
            Ok("http://example.com/a.iso?x=1")
        );
        assert!(validate_url("https://cdn.example.com:8443/a").is_ok());
    }

    #[test]
    fn url_rejects_bad_schemes_whitespace_control_empty_and_oversize() {
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,x",
            "ftp://x.test/a",
            "blob:https://x.test/u",
            "ws://x.test/",
        ] {
            assert_eq!(
                validate_url(bad),
                Err(SanitizeError::UnsupportedScheme),
                "{bad}"
            );
        }
        assert_eq!(validate_url(""), Err(SanitizeError::Empty));
        assert_eq!(
            validate_url("https://exa\tmple.com/"),
            Err(SanitizeError::ControlCharacters)
        );
        assert_eq!(
            validate_url("https://example.com/a b"),
            Err(SanitizeError::ControlCharacters)
        );
        assert_eq!(
            validate_url("https://example.com/\r\nX: y"),
            Err(SanitizeError::ControlCharacters)
        );
        assert_eq!(
            validate_url("https://example.com/\0"),
            Err(SanitizeError::ControlCharacters)
        );
        assert_eq!(validate_url("https://"), Err(SanitizeError::InvalidUrl));
        assert_eq!(validate_url("notaurl"), Err(SanitizeError::InvalidUrl));
        let prefix = "https://example.com/";
        let at_limit = format!("{prefix}{}", "a".repeat(MAX_URL_BYTES - prefix.len()));
        assert!(validate_url(&at_limit).is_ok());
        assert_eq!(
            validate_url(&format!("{at_limit}a")),
            Err(SanitizeError::TooLong)
        );
    }

    #[test]
    fn filename_hint_rules() {
        assert_eq!(
            sanitize_filename_hint("  big.iso ").as_deref(),
            Ok("big.iso")
        );
        for bad in [
            "", "   ", ".", "..", "a/b.iso", "a\\b.iso", "a\u{0}b", "a\nb", "../x",
        ] {
            assert_eq!(
                sanitize_filename_hint(bad),
                Err(SanitizeError::InvalidFilename),
                "{bad:?}"
            );
        }
        assert_eq!(
            sanitize_filename_hint(&"x".repeat(256)),
            Err(SanitizeError::InvalidFilename)
        );
        assert!(sanitize_filename_hint(&"x".repeat(255)).is_ok());
    }

    #[test]
    fn a_folder_inside_the_root_is_accepted_even_before_it_exists() {
        let root = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(root.path().join("have")).unwrap();
        for inside in ["", "have", "have/new", "new/newer"] {
            let folder = if inside.is_empty() {
                root.path().to_path_buf()
            } else {
                root.path().join(inside)
            };
            let found = resolve_inside_folder(&folder, root.path()).unwrap();
            assert_eq!(found, folder, "{inside:?}");
        }
    }

    #[test]
    fn a_folder_outside_the_root_is_refused() {
        let base = tempfile::TempDir::new().unwrap();
        let root = base.path().join("dl");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(base.path().join("dl-other")).unwrap();
        for folder in [
            base.path().to_path_buf(),
            base.path().join("dl-other"),
            root.join("..").join("dl-other"),
            PathBuf::from("dl"),
        ] {
            assert_eq!(
                resolve_inside_folder(&folder, &root),
                Err(SanitizeError::InvalidFolder),
                "{folder:?}"
            );
        }
        // A root that does not exist proves nothing.
        let gone = base.path().join("gone");
        assert!(resolve_inside_folder(&gone.join("a"), &gone).is_err());
    }

    #[test]
    fn a_colon_in_a_new_folder_name_is_refused() {
        let root = tempfile::TempDir::new().unwrap();
        assert_eq!(
            resolve_inside_folder(&root.path().join("a:b"), root.path()),
            Err(SanitizeError::InvalidFolder)
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_alternate_data_stream_is_refused_even_on_an_existing_folder() {
        let root = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(root.path().join("have")).unwrap();
        for name in ["have:stream", "have::$INDEX_ALLOCATION", "have:s/below"] {
            assert_eq!(
                resolve_inside_folder(&root.path().join(name), root.path()),
                Err(SanitizeError::InvalidFolder),
                "{name}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_that_leaves_the_root_is_refused() {
        use std::os::unix::fs::symlink;
        let base = tempfile::TempDir::new().unwrap();
        let root = base.path().join("dl");
        let outside = base.path().join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::create_dir(root.join("real")).unwrap();
        symlink(&outside, root.join("escape")).unwrap();
        symlink(base.path().join("nowhere"), root.join("dangling")).unwrap();
        symlink(root.join("real"), root.join("alias")).unwrap();
        for bad in ["escape", "escape/new", "dangling", "dangling/new"] {
            assert_eq!(
                resolve_inside_folder(&root.join(bad), &root),
                Err(SanitizeError::InvalidFolder),
                "{bad}"
            );
        }
        // A link that stays inside is followed, and a root that is itself a link still works.
        assert_eq!(
            resolve_inside_folder(&root.join("alias/new"), &root),
            Ok(root.join("real/new"))
        );
        symlink(&root, base.path().join("root-link")).unwrap();
        let linked = base.path().join("root-link");
        assert_eq!(
            resolve_inside_folder(&linked.join("new"), &linked),
            Ok(linked.join("new"))
        );
    }

    #[test]
    fn download_id_shape() {
        assert!(validate_download_id("0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b").is_ok());
        for bad in [
            "",
            "mock",
            "../x",
            "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b/x",
            "0190a3f2_7b1c_7d2e_9a4b_1c2d3e4f5a6b",
        ] {
            assert_eq!(
                validate_download_id(bad),
                Err(SanitizeError::InvalidId),
                "{bad}"
            );
        }
    }

    #[test]
    fn allowlist_and_consent_gate() {
        let input = h(&[
            ("cookie", "a=b"),
            ("Authorization", "Bearer x"),
            ("user-agent", "UA"),
            ("ACCEPT", "*/*"),
            ("accept-language", "en"),
        ]);
        let none = sanitize_headers(&input, NONE).unwrap();
        assert_eq!(
            none.headers.keys().map(String::as_str).collect::<Vec<_>>(),
            vec!["Accept", "Accept-Language", "User-Agent"]
        );
        assert_eq!(none.dropped, 2);
        let cookies = sanitize_headers(&input, COOKIES).unwrap();
        assert!(
            cookies.headers.contains_key("Cookie")
                && !cookies.headers.contains_key("Authorization")
        );
        assert_eq!(cookies.dropped, 1);
        let both = sanitize_headers(&input, BOTH).unwrap();
        assert_eq!(both.headers.len(), 5);
        assert_eq!(both.dropped, 0);
    }

    #[test]
    fn framing_headers_are_dropped_and_counted() {
        let input = h(&[
            ("Range", "bytes=0-1"),
            ("Accept-Encoding", "gzip"),
            ("Host", "evil"),
            ("Content-Length", "1"),
            ("Origin", "x"),
        ]);
        let out = sanitize_headers(&input, BOTH).unwrap();
        assert!(out.headers.is_empty());
        assert_eq!(out.dropped, 5);
    }

    #[test]
    fn injection_and_limit_violations_reject_the_whole_item() {
        for (name, value) in [
            ("Cookie", "a=b\r\nX-Evil: 1"),
            ("Cookie", "a=b\nX"),
            ("Cookie", "a\0b"),
            ("User-Agent", "caf\u{e9}"),
            ("User-Agent", "a\u{7f}"),
            ("Bad Name", "v"),
            ("", "v"),
            ("Na:me", "v"),
        ] {
            let input = h(&[(name, value)]);
            assert_eq!(
                sanitize_headers(&input, BOTH),
                Err(SanitizeError::HeaderRejected),
                "{name:?}={value:?}"
            );
        }
        // Even a header that would be dropped poisons the item when malformed.
        assert!(sanitize_headers(&h(&[("Range", "x\r\ny")]), NONE).is_err());
        // Count, cookie size, total size.
        let six = h(&[
            ("a", "1"),
            ("b", "1"),
            ("c", "1"),
            ("d", "1"),
            ("e", "1"),
            ("f", "1"),
        ]);
        assert!(sanitize_headers(&six, NONE).is_err());
        assert!(
            sanitize_headers(
                &h(&[("Cookie", &"c".repeat(MAX_COOKIE_BYTES + 1))]),
                COOKIES
            )
            .is_err()
        );
        assert!(
            sanitize_headers(&h(&[("Cookie", &"c".repeat(MAX_COOKIE_BYTES))]), COOKIES).is_ok()
        );
        let big = h(&[
            ("Cookie", &"c".repeat(8000)),
            ("Authorization", &"a".repeat(8000)),
            ("Accept", &"x".repeat(1000)),
        ]);
        assert!(sanitize_headers(&big, BOTH).is_err());
    }

    #[test]
    fn case_variant_duplicates_are_rejected() {
        let input = h(&[("Cookie", "a=1"), ("cookie", "b=2")]);
        assert_eq!(
            sanitize_headers(&input, COOKIES),
            Err(SanitizeError::HeaderRejected)
        );
    }

    #[test]
    fn tab_in_value_is_allowed_and_names_are_canonicalized() {
        let out = sanitize_headers(&h(&[("user-agent", "a\tb")]), NONE).unwrap();
        assert_eq!(
            out.headers.get("User-Agent").map(String::as_str),
            Some("a\tb")
        );
    }
}
