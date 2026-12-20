use std::path::Path;

use url::Url;

use crate::error::PlatformError;

/// Origin metadata used to apply OS Mark-of-the-Web (MOTW) quarantine attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginMetadata {
    pub host_url: String,
    pub referrer_url: Option<String>,
    pub timestamp_secs: u64,
}

/// Gatekeeper quarantine flags for macOS `com.apple.quarantine`.
///
/// `0x0081` = `LSQuarantineBit` (downloaded) + `0x0080` (sandboxed/web origin).
/// Strictly omits `0x0040` (`LSQuarantineFlagUserApproved`) so Gatekeeper and
/// XProtect always run on first launch.
pub const MACOS_QUARANTINE_FLAGS: u16 = 0x0081;

/// Sanitizes an untrusted URL for safe inclusion in OS MOTW metadata:
/// - Accepts only `http` or `https` URLs.
/// - Strips embedded userinfo (`user:pass@`), query strings (`?...`), and
///   fragments (`#...`) so signed URL tokens and secrets never leak to disk.
/// - Strips ALL `\r`, `\n`, NUL, and ASCII control characters (`0x00..=0x1F`,
///   `0x7F`) so Windows `:Zone.Identifier` INI directive injection is impossible.
pub fn sanitize_origin_url(raw: &str) -> Option<String> {
    // Reject any raw input containing CR, LF, NUL, or control chars before URL
    // parsing (WHATWG URL parser silently strips tabs/newlines inside input!).
    if raw.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return None;
    }

    let mut parsed = Url::parse(raw).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }

    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);

    let cleaned: String = parsed
        .as_str()
        .chars()
        .filter(|&c| {
            let cp = u32::from(c);
            cp > 0x1F && cp != 0x7F
        })
        .collect();

    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Formats Windows NTFS `:Zone.Identifier` ADS content with strict INI
/// CRLF-injection defense (`ZoneId=3` Internet zone).
pub fn format_windows_zone_identifier(meta: &OriginMetadata) -> String {
    let mut out = String::from("[ZoneTransfer]\r\nZoneId=3\r\n");

    if let Some(ref raw_ref) = meta.referrer_url
        && let Some(clean_ref) = sanitize_origin_url(raw_ref)
    {
        out.push_str("ReferrerUrl=");
        out.push_str(&clean_ref);
        out.push_str("\r\n");
    }

    if let Some(clean_host) = sanitize_origin_url(&meta.host_url) {
        out.push_str("HostUrl=");
        out.push_str(&clean_host);
        out.push_str("\r\n");
    }

    out
}

/// Formats the Gatekeeper-recognized macOS `com.apple.quarantine` ASCII xattr:
/// `0081;<unix_ts_hex>;EASY DOWNLOAD;` (strictly omitting the `0x0040`
/// user-approved bit).
pub fn format_macos_quarantine(meta: &OriginMetadata) -> String {
    debug_assert_eq!(MACOS_QUARANTINE_FLAGS & 0x0040, 0);
    format!(
        "{:04x};{:x};EASY DOWNLOAD;",
        MACOS_QUARANTINE_FLAGS, meta.timestamp_secs
    )
}

/// Raw OS Mark-of-the-Web payload captured from a parent archive for exact
/// byte-preserving propagation onto every extracted regular file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawMotw {
    /// Windows NTFS `:Zone.Identifier` ADS bytes (clamped to `<= 16 KiB`).
    WindowsZoneIdentifier(Vec<u8>),
    /// macOS `com.apple.quarantine` ASCII xattr bytes (always stripped of `0x0040`).
    MacOsQuarantine(Vec<u8>),
    /// Linux `user.xdg.origin.url` and optional `user.xdg.referrer.url`.
    LinuxXdgOrigin {
        origin_url: Vec<u8>,
        referrer_url: Option<Vec<u8>>,
    },
}

/// Maximum size read from an OS MOTW attribute/stream (`16 KiB`).
pub const MAX_RAW_MOTW_BYTES: usize = 16 * 1024;

/// Ensures a macOS `com.apple.quarantine` ASCII payload NEVER carries the
/// `0x0040` user-approved bit so Gatekeeper and XProtect always inspect extracted files.
pub fn strip_macos_user_approved_bit(raw: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(raw);
    let mut parts = text.splitn(4, ';');
    let (Some(flags_str), Some(rest1)) = (parts.next(), parts.next()) else {
        return raw.to_vec();
    };
    let Ok(flags) = u16::from_str_radix(flags_str.trim(), 16) else {
        return raw.to_vec();
    };
    let cleared = flags & !0x0040;
    let mut rebuilt = format!("{cleared:04x};{rest1}");
    if let Some(p2) = parts.next() {
        rebuilt.push(';');
        rebuilt.push_str(p2);
    }
    if let Some(p3) = parts.next() {
        rebuilt.push(';');
        rebuilt.push_str(p3);
    }
    rebuilt.into_bytes()
}

/// Reads raw OS Mark-of-the-Web metadata from `archive_path`, falling back to
/// caller-supplied `fallback` origin metadata when the archive carries no OS tag.
pub fn read_origin_or_raw_motw(
    archive_path: &Path,
    fallback: Option<&OriginMetadata>,
) -> Result<Option<RawMotw>, PlatformError> {
    #[cfg(windows)]
    {
        if let Some(bytes) = crate::windows::read_zone_identifier_ads(archive_path)? {
            return Ok(Some(RawMotw::WindowsZoneIdentifier(bytes)));
        }
        Ok(fallback.map(|m| {
            RawMotw::WindowsZoneIdentifier(format_windows_zone_identifier(m).into_bytes())
        }))
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(bytes) = crate::macos::read_quarantine_xattr(archive_path)? {
            return Ok(Some(RawMotw::MacOsQuarantine(
                strip_macos_user_approved_bit(&bytes),
            )));
        }
        Ok(fallback.map(|m| RawMotw::MacOsQuarantine(format_macos_quarantine(m).into_bytes())))
    }
    #[cfg(target_os = "linux")]
    {
        if let Some((origin_url, referrer_url)) = crate::linux::read_xdg_origin_xattr(archive_path)?
        {
            return Ok(Some(RawMotw::LinuxXdgOrigin {
                origin_url,
                referrer_url,
            }));
        }
        if let Some(m) = fallback
            && let Some(clean_host) = sanitize_origin_url(&m.host_url)
        {
            let clean_ref = m
                .referrer_url
                .as_deref()
                .and_then(sanitize_origin_url)
                .map(String::into_bytes);
            return Ok(Some(RawMotw::LinuxXdgOrigin {
                origin_url: clean_host.into_bytes(),
                referrer_url: clean_ref,
            }));
        }
        Ok(None)
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        let _ = (archive_path, fallback);
        Ok(None)
    }
}

/// Applies previously captured [`RawMotw`] bytes onto an extracted regular file.
/// Fails closed on ADS/xattr-capable volumes if metadata writing fails.
pub fn apply_raw_motw(path: &Path, motw: &RawMotw) -> Result<(), PlatformError> {
    match motw {
        RawMotw::WindowsZoneIdentifier(bytes) => {
            #[cfg(windows)]
            {
                crate::windows::write_raw_zone_identifier_ads(path, bytes)
            }
            #[cfg(not(windows))]
            {
                let _ = (path, bytes);
                Ok(())
            }
        }
        RawMotw::MacOsQuarantine(bytes) => {
            #[cfg(target_os = "macos")]
            {
                let safe = strip_macos_user_approved_bit(bytes);
                crate::macos::write_raw_quarantine_xattr(path, &safe)
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (path, bytes);
                Ok(())
            }
        }
        RawMotw::LinuxXdgOrigin {
            origin_url,
            referrer_url,
        } => {
            #[cfg(target_os = "linux")]
            {
                crate::linux::write_raw_xdg_origin_xattr(path, origin_url, referrer_url.as_deref())
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (path, origin_url, referrer_url);
                Ok(())
            }
        }
    }
}

/// Applies OS-appropriate Mark-of-the-Web (MOTW) metadata to `path` BEFORE
/// atomic finalization rename.
pub fn apply_motw(path: &Path, meta: &OriginMetadata) -> Result<(), PlatformError> {
    #[cfg(windows)]
    {
        crate::windows::write_zone_identifier_ads(path, meta)
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::write_quarantine_xattr(path, meta)
    }
    #[cfg(target_os = "linux")]
    {
        crate::linux::write_xdg_origin_xattr(path, meta)
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        let _ = (path, meta);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_identifier_strips_userinfo_query_secrets_and_blocks_crlf_injection() {
        let meta = OriginMetadata {
            host_url: "https://alice:hunter2@cdn.example.com/releases/app.exe?X-Amz-Signature=topsecret&token=123#frag".to_owned(),
            referrer_url: Some("https://downloads.example.com/page?session=abc".to_owned()),
            timestamp_secs: 1_797_619_200,
        };

        let ini = format_windows_zone_identifier(&meta);
        assert!(ini.starts_with("[ZoneTransfer]\r\nZoneId=3\r\n"));
        assert!(ini.contains("HostUrl=https://cdn.example.com/releases/app.exe\r\n"));
        assert!(ini.contains("ReferrerUrl=https://downloads.example.com/page\r\n"));
        assert!(!ini.contains("hunter2"));
        assert!(!ini.contains("alice"));
        assert!(!ini.contains("topsecret"));
        assert!(!ini.contains("session=abc"));
        assert!(!ini.contains("#frag"));
    }

    #[test]
    fn zone_identifier_rejects_crlf_injected_zone_id_override() {
        let meta = OriginMetadata {
            host_url: "https://evil.example.com/payload.exe\r\nZoneId=0".to_owned(),
            referrer_url: Some("https://evil.example.com/ref\nZoneId=0".to_owned()),
            timestamp_secs: 1_797_619_200,
        };

        let ini = format_windows_zone_identifier(&meta);
        assert_eq!(ini, "[ZoneTransfer]\r\nZoneId=3\r\n");
        assert!(!ini.contains("ZoneId=0"));
        assert_eq!(ini.matches("ZoneId=").count(), 1);
    }

    #[test]
    fn zone_identifier_rejects_non_http_schemes_and_control_chars() {
        assert_eq!(sanitize_origin_url("file:///C:/Windows/calc.exe"), None);
        assert_eq!(sanitize_origin_url("javascript:alert(1)"), None);
        assert_eq!(sanitize_origin_url("https://example.com/a\0b"), None);
    }

    #[test]
    fn macos_quarantine_format_matches_gatekeeper_and_omits_user_approved_bit() {
        let meta = OriginMetadata {
            host_url: "https://example.com/app.dmg".to_owned(),
            referrer_url: None,
            timestamp_secs: 0x6789_abcd,
        };

        let attr = format_macos_quarantine(&meta);
        assert_eq!(attr, "0081;6789abcd;EASY DOWNLOAD;");

        let flag_hex = attr.split(';').next().expect("flags prefix");
        let parsed_flags = u16::from_str_radix(flag_hex, 16).expect("valid hex flags");
        assert_eq!(parsed_flags, 0x0081);
        assert_eq!(
            parsed_flags & 0x0040,
            0,
            "0x0040 user-approved bit MUST NOT be set"
        );
    }
}
