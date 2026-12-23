//! Strict input validation for every value that crosses the WebView -> Rust boundary.
//!
//! Nothing here trusts the WebView: URLs, ids, paths, and filters are validated before any daemon
//! request is issued. The daemon remains the final authority (SSRF, `SafeDestPath`, ...).

use std::fmt;

use serde::Serialize;
use url::Url;

/// Maximum accepted URL length in bytes (`8 KiB`).
pub const MAX_URL_BYTES: usize = 8 * 1024;
/// Maximum accepted display-path length in bytes.
pub const MAX_PATH_BYTES: usize = 4096;
/// Maximum accepted category / cursor length in bytes.
pub const MAX_SMALL_STRING_BYTES: usize = 256;

/// Why an input was rejected. Messages never echo the offending value (it may be hostile or huge).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ValidationError {
    Empty {
        field: &'static str,
    },
    TooLong {
        field: &'static str,
        max_bytes: usize,
    },
    ControlCharacters {
        field: &'static str,
    },
    InvalidUrl,
    UnsupportedScheme,
    UnsupportedDownloadScheme,
    InvalidDownloadId,
    InvalidFilename,
    OutOfRange {
        field: &'static str,
        min: u32,
        max: u32,
    },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty { field } => write!(f, "{field} must not be empty"),
            Self::TooLong { field, max_bytes } => {
                write!(f, "{field} exceeds the {max_bytes}-byte limit")
            }
            Self::ControlCharacters { field } => {
                write!(f, "{field} contains control characters")
            }
            Self::InvalidUrl => f.write_str("not a valid absolute URL"),
            Self::UnsupportedScheme => f.write_str("only http and https URLs are supported"),
            Self::UnsupportedDownloadScheme => {
                f.write_str("only http, https, sftp, ftps, ftp, s3, hf and gh links are supported")
            }
            Self::InvalidDownloadId => f.write_str("not a valid download id"),
            Self::InvalidFilename => {
                f.write_str("the file name must not contain a folder or a reserved character")
            }
            Self::OutOfRange { field, min, max } => {
                write!(f, "{field} must be between {min} and {max}")
            }
        }
    }
}

impl std::error::Error for ValidationError {}

/// Validates a user-supplied download URL: `http`/`https` only, `<= 8 KiB`, no whitespace or
/// control characters (the `url` crate would silently strip tabs/newlines, so reject them first),
/// and a non-empty host. Returns the normalized URL string.
pub fn validate_url(raw: &str) -> Result<String, ValidationError> {
    parse_link(raw, &["http", "https"], ValidationError::UnsupportedScheme)
}

/// Schemes of the links that the daemon can download from.
const DOWNLOAD_SCHEMES: [&str; 8] = ["http", "https", "sftp", "ftps", "ftp", "s3", "hf", "gh"];

/// Validates a link that the user wants to download.
pub fn validate_download_link(raw: &str) -> Result<String, ValidationError> {
    parse_link(
        raw,
        &DOWNLOAD_SCHEMES,
        ValidationError::UnsupportedDownloadScheme,
    )
}

fn parse_link(
    raw: &str,
    schemes: &[&str],
    other_scheme: ValidationError,
) -> Result<String, ValidationError> {
    if raw.is_empty() {
        return Err(ValidationError::Empty { field: "url" });
    }
    if raw.len() > MAX_URL_BYTES {
        return Err(ValidationError::TooLong {
            field: "url",
            max_bytes: MAX_URL_BYTES,
        });
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(ValidationError::ControlCharacters { field: "url" });
    }
    let parsed = Url::parse(raw).map_err(|_| ValidationError::InvalidUrl)?;
    if !schemes.contains(&parsed.scheme()) {
        return Err(other_scheme);
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(ValidationError::InvalidUrl);
    }
    Ok(parsed.into())
}

/// Validates a download id. The daemon issues UUIDv7 strings (`8-4-4-4-12` hex), so anything else
/// is rejected before it can be interpolated into a request path.
pub fn validate_download_id(raw: &str) -> Result<&str, ValidationError> {
    let bytes = raw.as_bytes();
    let well_formed = bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
    if well_formed {
        Ok(raw)
    } else {
        Err(ValidationError::InvalidDownloadId)
    }
}

/// Validates a path that is only ever shown or forwarded to the daemon for validation
/// (never opened by the WebView): non-empty, `<= 4096` bytes, no control characters.
pub fn validate_display_path(raw: &str) -> Result<String, ValidationError> {
    if raw.trim().is_empty() {
        return Err(ValidationError::Empty { field: "path" });
    }
    if raw.len() > MAX_PATH_BYTES {
        return Err(ValidationError::TooLong {
            field: "path",
            max_bytes: MAX_PATH_BYTES,
        });
    }
    if raw.chars().any(char::is_control) {
        return Err(ValidationError::ControlCharacters { field: "path" });
    }
    Ok(raw.to_owned())
}

/// Validates a short free-form token (category, pagination cursor).
pub fn validate_small_string(field: &'static str, raw: &str) -> Result<String, ValidationError> {
    if raw.is_empty() {
        return Err(ValidationError::Empty { field });
    }
    if raw.len() > MAX_SMALL_STRING_BYTES {
        return Err(ValidationError::TooLong {
            field,
            max_bytes: MAX_SMALL_STRING_BYTES,
        });
    }
    if raw.chars().any(char::is_control) {
        return Err(ValidationError::ControlCharacters { field });
    }
    Ok(raw.to_owned())
}

/// Validates a file name for a new download: one path component. The daemon sanitizes the rest.
pub fn validate_filename(raw: &str) -> Result<String, ValidationError> {
    let name = validate_small_string("file name", raw)?;
    if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().all(|c| c == '.' || c.is_whitespace())
    {
        return Err(ValidationError::InvalidFilename);
    }
    Ok(name)
}

/// Validates a page-size limit (`1..=500`).
pub fn validate_limit(limit: u32) -> Result<u32, ValidationError> {
    if (1..=500).contains(&limit) {
        Ok(limit)
    } else {
        Err(ValidationError::OutOfRange {
            field: "limit",
            min: 1,
            max: 500,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_links_take_every_scheme_of_the_daemon_and_no_other() {
        for good in [
            "https://example.com/x",
            "sftp://user@example.com/x",
            "ftps://example.com/x",
            "ftp://example.com/x",
            "s3://bucket/key",
            "hf://org/repo/file",
            "gh://org/repo/tag/asset",
        ] {
            assert_eq!(validate_download_link(good).as_deref(), Ok(good));
        }
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,1",
            "magnet:?xt=urn:btih:00",
        ] {
            assert_eq!(
                validate_download_link(bad),
                Err(ValidationError::UnsupportedDownloadScheme),
                "{bad}"
            );
        }
        assert!(validate_download_link("sftp://exa mple.com/x").is_err());
    }

    #[test]
    fn accepts_http_and_https_and_normalizes() {
        assert_eq!(
            validate_url("https://example.com/a b").unwrap_err(),
            ValidationError::ControlCharacters { field: "url" }
        );
        assert_eq!(
            validate_url("HTTP://Example.COM/file.iso?x=1").as_deref(),
            Ok("http://example.com/file.iso?x=1")
        );
        assert!(validate_url("https://cdn.example.com:8443/a").is_ok());
    }

    #[test]
    fn rejects_non_http_schemes() {
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<script>1</script>",
            "ftp://example.com/x",
            "blob:https://example.com/uuid",
            "ws://example.com/",
        ] {
            assert_eq!(
                validate_url(bad),
                Err(ValidationError::UnsupportedScheme),
                "{bad}"
            );
        }
    }

    #[test]
    fn rejects_oversize_empty_and_malformed_urls() {
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES));
        assert!(matches!(
            validate_url(&long),
            Err(ValidationError::TooLong { .. })
        ));
        // Exactly at the limit is accepted.
        let prefix = "https://example.com/";
        let at_limit = format!("{prefix}{}", "a".repeat(MAX_URL_BYTES - prefix.len()));
        assert_eq!(at_limit.len(), MAX_URL_BYTES);
        assert!(validate_url(&at_limit).is_ok());

        assert!(matches!(
            validate_url(""),
            Err(ValidationError::Empty { .. })
        ));
        assert_eq!(
            validate_url("not a url"),
            Err(ValidationError::ControlCharacters { field: "url" })
        );
        assert_eq!(validate_url("notaurl"), Err(ValidationError::InvalidUrl));
        assert_eq!(validate_url("https://"), Err(ValidationError::InvalidUrl));
        assert!(validate_url("https://exa\tmple.com").is_err());
        assert!(validate_url("https://example.com/\u{0}").is_err());
        assert!(validate_url("--help").is_err());
    }

    #[test]
    fn download_ids_must_be_uuid_shaped() {
        assert!(validate_download_id("0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b").is_ok());
        for bad in [
            "",
            "mock-id",
            "../../etc/passwd",
            "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6",
            "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6bb",
            "0190a3f2_7b1c_7d2e_9a4b_1c2d3e4f5a6b",
            "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6g",
            "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b/pause",
        ] {
            assert_eq!(
                validate_download_id(bad),
                Err(ValidationError::InvalidDownloadId),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn display_paths_and_small_strings_reject_control_and_oversize() {
        assert!(validate_display_path("C:\\Users\\me\\Downloads").is_ok());
        assert!(validate_display_path("  ").is_err());
        assert!(validate_display_path("a\0b").is_err());
        assert!(validate_display_path(&"x".repeat(MAX_PATH_BYTES + 1)).is_err());
        assert!(validate_small_string("category", "Video").is_ok());
        assert!(validate_small_string("category", "Vid\neo").is_err());
        assert!(validate_small_string("cursor", &"c".repeat(MAX_SMALL_STRING_BYTES + 1)).is_err());
        assert!(validate_limit(0).is_err());
        assert!(validate_limit(500).is_ok());
        assert!(validate_limit(501).is_err());
    }
}
