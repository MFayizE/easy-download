use dm_core::error::NetError;
use http::HeaderMap;

/// Hard maximum URL length (`8 KiB`).
pub const MAX_URL_BYTES: usize = 8 * 1024;
/// Hard maximum response header count (`100`).
pub const MAX_RESPONSE_HEADER_COUNT: usize = 100;
/// Hard maximum aggregate response header bytes (`64 KiB`).
pub const MAX_RESPONSE_HEADER_BYTES: usize = 64 * 1024;
/// Maximum filename bytes accepted from `Content-Disposition`.
const MAX_CONTENT_DISPOSITION_BYTES: usize = 2048;

/// Enforces hard DoS bounds on HTTP response headers (`<= 100` headers and
/// `<= 64 KiB` aggregate header bytes).
pub fn enforce_response_header_bounds(headers: &HeaderMap) -> Result<(), NetError> {
    if headers.len() > MAX_RESPONSE_HEADER_COUNT {
        return Err(NetError::HeadersTooLarge);
    }
    let mut total_bytes: usize = 0;
    for (name, value) in headers {
        total_bytes = total_bytes
            .saturating_add(name.as_str().len())
            .saturating_add(value.len())
            .saturating_add(4); // ": " + "\r\n"
        if total_bytes > MAX_RESPONSE_HEADER_BYTES {
            return Err(NetError::HeadersTooLarge);
        }
    }
    Ok(())
}

/// Parsed HTTP `Content-Range` response header (`bytes start-end/total`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentRange {
    pub start: u64,
    pub end_inclusive: u64,
    pub total_len: Option<u64>,
}

/// Parses an HTTP `Content-Range` header (e.g. `bytes 0-0/12345` or `bytes 0-1023/*`).
pub fn parse_content_range(raw: &str) -> Option<ContentRange> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .or_else(|| trimmed.strip_prefix("BYTES "))?;
    let (range_part, total_part) = rest.split_once('/')?;
    let range_part = range_part.trim();
    let total_part = total_part.trim();

    if range_part == "*" {
        return None;
    }

    let (start_s, end_s) = range_part.split_once('-')?;
    let start: u64 = start_s.trim().parse().ok()?;
    let end_inclusive: u64 = end_s.trim().parse().ok()?;
    if start > end_inclusive {
        return None;
    }

    let total_len = if total_part == "*" {
        None
    } else {
        let total: u64 = total_part.parse().ok()?;
        if end_inclusive >= total {
            return None;
        }
        Some(total)
    };

    Some(ContentRange {
        start,
        end_inclusive,
        total_len,
    })
}

/// Parses a `Content-Disposition` header extracting either RFC 5987
/// `filename*=` (preferred) or `filename=`.
pub fn parse_content_disposition_filename(raw: &str) -> Option<String> {
    if raw.len() > MAX_CONTENT_DISPOSITION_BYTES {
        return None;
    }

    let mut filename_star: Option<String> = None;
    let mut filename_plain: Option<String> = None;

    for param in split_semicolon_respecting_quotes(raw).skip(1) {
        let Some((k, v)) = param.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if key == "filename*" {
            if let Some(decoded) = parse_rfc5987_value(val)
                && !decoded.is_empty()
            {
                filename_star = Some(decoded);
            }
        } else if key == "filename" {
            let unquoted = unquote_http_param(val);
            if !unquoted.is_empty() {
                filename_plain = Some(unquoted);
            }
        }
    }

    filename_star.or(filename_plain)
}

fn split_semicolon_respecting_quotes(input: &str) -> impl Iterator<Item = &str> {
    let bytes = input.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;

    for (idx, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' if in_quotes => escaped = true,
            b'"' => in_quotes = !in_quotes,
            b';' if !in_quotes => {
                parts.push(&input[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start <= input.len() {
        parts.push(&input[start..]);
    }
    parts.into_iter()
}

fn unquote_http_param(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut escaped = false;
        for ch in inner.chars() {
            if escaped {
                out.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        trimmed.to_owned()
    }
}

fn parse_rfc5987_value(val: &str) -> Option<String> {
    let trimmed = val.trim().trim_matches('"');
    let (charset, rest) = trimmed.split_once('\'')?;
    let (_lang, encoded) = rest.split_once('\'')?;
    if !charset.eq_ignore_ascii_case("utf-8") && !charset.eq_ignore_ascii_case("iso-8859-1") {
        return None;
    }
    percent_decode_utf8(encoded)
}

pub fn percent_decode_utf8(encoded: &str) -> Option<String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Parses an HTTP `Retry-After` header (either integer delta-seconds or an
/// RFC 9110 IMF-fixdate such as `Wed, 21 Oct 2015 07:28:00 GMT`), returning
/// seconds clamped to `[1, 300]`.
pub fn parse_retry_after_clamped(raw: &str, now_unix_secs: u64) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    if let Ok(delta) = trimmed.parse::<u64>() {
        return Some(delta.clamp(1, 300));
    }
    let target_secs = parse_imf_fixdate(trimmed)?;
    let delta = target_secs.saturating_sub(now_unix_secs);
    Some(delta.clamp(1, 300))
}

/// Parses RFC 9110 IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`) into Unix seconds.
fn parse_imf_fixdate(s: &str) -> Option<u64> {
    // Format: "Wdy, DD Mon YYYY HH:MM:SS GMT"
    let (_wdy, rest) = s.split_once(',')?;
    let mut parts = rest.split_whitespace();
    let day: i64 = parts.next()?.parse().ok()?;
    let month: i64 = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let time_str = parts.next()?;
    let tz = parts.next()?;
    if tz != "GMT" || parts.next().is_some() {
        return None;
    }
    if !(1970..=9999).contains(&year) || !(1..=31).contains(&day) {
        return None;
    }

    let mut tparts = time_str.split(':');
    let hour: u64 = tparts.next()?.parse().ok()?;
    let min: u64 = tparts.next()?.parse().ok()?;
    let sec: u64 = tparts.next()?.parse().ok()?;
    if tparts.next().is_some() || hour > 23 || min > 59 || sec > 60 {
        return None;
    }

    // Howard Hinnant's civil-from-days inverse (`days_from_civil`), exact for Gregorian calendar.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // [0, 399]
    let m = month;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    let days = era * 146_097 + doe - 719_468;
    if days < 0 {
        return None;
    }
    let days_u64 = u64::try_from(days).ok()?;
    Some(days_u64 * 86_400 + hour * 3600 + min * 60 + sec.min(59))
}

/// Parsed same-host HTTP/3 `Alt-Svc` advertisement (`h3=":port"; ma=...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AltSvcH3 {
    pub port: u16,
    pub max_age_secs: u64,
}

/// Default `Alt-Svc` max-age per RFC 7838 (`24 hours`).
const DEFAULT_ALT_SVC_MA_SECS: u64 = 86_400;
/// Cap `Alt-Svc` max-age to 7 days.
const MAX_ALT_SVC_MA_SECS: u64 = 7 * 86_400;

/// Parses an HTTP `Alt-Svc` header looking strictly for same-host `h3=":port"`
/// advertisements (cross-host authorities are rejected to prevent Alt-Svc hijacking).
pub fn parse_alt_svc_h3(raw: &str, default_port: u16) -> Option<AltSvcH3> {
    if raw.len() > 2048 || raw.trim().eq_ignore_ascii_case("clear") {
        return None;
    }

    for entry in raw.split(',') {
        let mut params = entry.split(';').map(str::trim);
        let Some(proto_auth) = params.next() else {
            continue;
        };
        let Some((proto, authority_raw)) = proto_auth.split_once('=') else {
            continue;
        };
        if !proto.trim().eq_ignore_ascii_case("h3") {
            continue;
        }
        let authority = authority_raw.trim().trim_matches('"');
        // Security: only accept same-host `:port` (empty host before `:`).
        let Some(port_str) = authority.strip_prefix(':') else {
            continue;
        };
        let port = if port_str.is_empty() {
            default_port
        } else {
            match port_str.parse::<u16>() {
                Ok(p) if p > 0 => p,
                _ => continue,
            }
        };

        let mut max_age = DEFAULT_ALT_SVC_MA_SECS;
        for param in params {
            if let Some((k, v)) = param.split_once('=')
                && k.trim().eq_ignore_ascii_case("ma")
                && let Ok(parsed) = v.trim().parse::<u64>()
            {
                max_age = parsed.min(MAX_ALT_SVC_MA_SECS);
            }
        }
        if max_age == 0 {
            continue;
        }
        return Some(AltSvcH3 {
            port,
            max_age_secs: max_age,
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_range_valid_and_rejects_invalid() {
        assert_eq!(
            parse_content_range("bytes 0-0/1048576"),
            Some(ContentRange {
                start: 0,
                end_inclusive: 0,
                total_len: Some(1_048_576),
            })
        );
        assert_eq!(
            parse_content_range("bytes 100-199/*"),
            Some(ContentRange {
                start: 100,
                end_inclusive: 199,
                total_len: None,
            })
        );
        assert_eq!(parse_content_range("bytes 200-100/500"), None);
        assert_eq!(parse_content_range("bytes 0-500/500"), None);
        assert_eq!(parse_content_range("bytes */500"), None);
    }

    #[test]
    fn parses_content_disposition_preferring_rfc5987() {
        let h = r#"attachment; filename="fallback.zip"; filename*=UTF-8''hello%20world%20%E2%9C%93.zip"#;
        assert_eq!(
            parse_content_disposition_filename(h).as_deref(),
            Some("hello world ✓.zip")
        );
        let q = r#"attachment; filename="quoted \"name\".tar.gz""#;
        assert_eq!(
            parse_content_disposition_filename(q).as_deref(),
            Some("quoted \"name\".tar.gz")
        );
    }

    #[test]
    fn parses_retry_after_delta_and_http_date() {
        assert_eq!(parse_retry_after_clamped("12", 1_000), Some(12));
        assert_eq!(parse_retry_after_clamped("9999", 1_000), Some(300));
        assert_eq!(parse_retry_after_clamped("0", 1_000), Some(1));
        // Wed, 21 Oct 2015 07:28:00 GMT == 1445412480
        assert_eq!(
            parse_retry_after_clamped("Wed, 21 Oct 2015 07:28:00 GMT", 1_445_412_450),
            Some(30)
        );
    }

    #[test]
    fn parses_same_host_alt_svc_and_rejects_cross_host() {
        assert_eq!(
            parse_alt_svc_h3(r#"h3=":8443"; ma=3600, h2=":443""#, 443),
            Some(AltSvcH3 {
                port: 8443,
                max_age_secs: 3600,
            })
        );
        assert_eq!(
            parse_alt_svc_h3(r#"h3="evil.example.com:443"; ma=3600"#, 443),
            None
        );
        assert_eq!(parse_alt_svc_h3("clear", 443), None);
    }
}
