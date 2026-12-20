//! Pure linear HLS (`.m3u8`) and DASH (`.mpd`) manifest parser & DRM classifier
//! (`ADR-020`, `T20`, fuzz-tested by `fuzz_hls_dash_manifest`).
//!
//! Security guarantees:
//! - Hard `<= 2 MiB` input cap (`MAX_MANIFEST_BYTES`).
//! - Pure single-pass linear scanning (zero backtracking regex, zero DOM allocation).
//! - Marks FairPlay, Widevine, and PlayReady streams strictly as
//!   [`DrmVerdict::DrmUnsupported`] (Non-Goal #1: zero DRM circumvention).

use url::Url;

/// Hard upper bound for manifest inspection (`2 MiB`).
pub const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;

/// Widevine system UUID (RFC/DASH CENC).
const WIDEVINE_UUID: &str = "edef8ba9-79d6-4ace-a3c8-27dcd51d21ed";
/// PlayReady system UUID (RFC/DASH CENC).
const PLAYREADY_UUID: &str = "9a04f079-9840-4286-ab92-e65be0885f95";
/// FairPlay key format identifier.
const FAIRPLAY_ID: &str = "com.apple.streamingkeydelivery";

/// Detected manifest container kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestKind {
    Hls,
    Dash,
    Unknown,
}

/// DRM protection classification (Non-Goal #1: zero circumvention).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrmVerdict {
    Clear,
    ClearKeyAes128,
    DrmUnsupported { systems: Vec<String> },
}

/// Parsed variant / representation metadata for UI display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamVariant {
    pub url: Option<String>,
    pub bandwidth: Option<u64>,
    pub resolution: Option<String>,
    pub codecs: Option<String>,
    pub mime_type: Option<String>,
}

/// Result returned by [`inspect_manifest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestInspection {
    pub kind: ManifestKind,
    pub is_live: bool,
    pub drm: DrmVerdict,
    pub variants: Vec<StreamVariant>,
}

/// Errors produced by [`inspect_manifest`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("manifest exceeds maximum allowed size ({MAX_MANIFEST_BYTES} B)")]
    TooLarge,
}

/// Parses up to `2 MiB` of manifest bytes linearly and classifies DRM protection.
pub fn inspect_manifest(
    raw: &[u8],
    base_url: Option<&str>,
) -> Result<ManifestInspection, ManifestError> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge);
    }
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    let parsed_base = base_url.and_then(|u| Url::parse(u).ok());

    if trimmed.starts_with("#EXTM3U") {
        Ok(parse_hls(trimmed, parsed_base.as_ref()))
    } else if looks_like_mpd(trimmed) {
        Ok(parse_dash(trimmed, parsed_base.as_ref()))
    } else {
        Ok(ManifestInspection {
            kind: ManifestKind::Unknown,
            is_live: false,
            drm: DrmVerdict::Clear,
            variants: Vec::new(),
        })
    }
}

fn looks_like_mpd(trimmed: &str) -> bool {
    let head_len = trimmed.floor_char_boundary(1024);
    let head = trimmed[..head_len].to_ascii_lowercase();
    head.contains("<mpd")
}

fn push_unique(list: &mut Vec<String>, label: &str) {
    if !list.iter().any(|existing| existing == label) {
        list.push(label.to_owned());
    }
}

fn resolve_url(base: Option<&Url>, raw: &str) -> Option<String> {
    let clean = raw.trim();
    if clean.is_empty() || clean.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return None;
    }
    let resolved = match Url::parse(clean) {
        Ok(u) => u,
        Err(_) => base?.join(clean).ok()?,
    };
    if resolved.scheme() == "http" || resolved.scheme() == "https" {
        Some(resolved.into())
    } else {
        None
    }
}

fn parse_hls(text: &str, base: Option<&Url>) -> ManifestInspection {
    let mut drm_systems: Vec<String> = Vec::new();
    let mut has_aes128 = false;
    let mut has_endlist = false;
    let mut is_master = false;
    let mut pending_variant: Option<StreamVariant> = None;
    let mut variants = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(val) = line
            .strip_prefix("#EXT-X-KEY:")
            .or_else(|| line.strip_prefix("#EXT-X-SESSION-KEY:"))
        {
            let lower = val.to_ascii_lowercase();
            let method = extract_hls_attr(val, "METHOD").unwrap_or_default();
            let method_upper = method.to_ascii_uppercase();
            let keyformat = extract_hls_attr(val, "KEYFORMAT")
                .unwrap_or_default()
                .to_ascii_lowercase();

            if keyformat.contains(FAIRPLAY_ID) || lower.contains(FAIRPLAY_ID) {
                push_unique(&mut drm_systems, "FairPlay");
            }
            if keyformat.contains(WIDEVINE_UUID)
                || lower.contains(WIDEVINE_UUID)
                || lower.contains("com.widevine.alpha")
            {
                push_unique(&mut drm_systems, "Widevine");
            }
            if keyformat.contains(PLAYREADY_UUID)
                || lower.contains(PLAYREADY_UUID)
                || lower.contains("mspr")
            {
                push_unique(&mut drm_systems, "PlayReady");
            }
            if method_upper.starts_with("SAMPLE-AES") && drm_systems.is_empty() {
                push_unique(&mut drm_systems, "FairPlay/SAMPLE-AES");
            } else if method_upper == "AES-128" {
                has_aes128 = true;
            }
        } else if line == "#EXT-X-ENDLIST" {
            has_endlist = true;
        } else if let Some(val) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            is_master = true;
            let bandwidth = extract_hls_attr(val, "BANDWIDTH").and_then(|s| s.parse::<u64>().ok());
            let resolution = extract_hls_attr(val, "RESOLUTION").map(str::to_owned);
            let codecs = extract_hls_attr(val, "CODECS").map(str::to_owned);
            pending_variant = Some(StreamVariant {
                url: None,
                bandwidth,
                resolution,
                codecs,
                mime_type: Some("application/vnd.apple.mpegurl".to_owned()),
            });
        } else if !line.starts_with('#')
            && let Some(mut v) = pending_variant.take()
        {
            v.url = resolve_url(base, line);
            if variants.len() < 128 {
                variants.push(v);
            }
        }
    }

    let drm = if !drm_systems.is_empty() {
        DrmVerdict::DrmUnsupported {
            systems: drm_systems,
        }
    } else if has_aes128 {
        DrmVerdict::ClearKeyAes128
    } else {
        DrmVerdict::Clear
    };

    ManifestInspection {
        kind: ManifestKind::Hls,
        is_live: !is_master && !has_endlist,
        drm,
        variants,
    }
}

/// Extracts `KEY=value` or `KEY="quoted value"` linearly without backtracking regex.
fn extract_hls_attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = attrs;
    while !rest.is_empty() {
        rest = rest.trim_start_matches([',', ' ', '\t']);
        let eq = rest.find('=')?;
        let name = rest[..eq].trim();
        let after_eq = &rest[eq + 1..];
        let (val, next) = if let Some(quoted) = after_eq.strip_prefix('"') {
            let end_q = quoted.find('"')?;
            (&quoted[..end_q], &quoted[end_q + 1..])
        } else if let Some(comma) = after_eq.find(',') {
            (after_eq[..comma].trim(), &after_eq[comma + 1..])
        } else {
            (after_eq.trim(), "")
        };
        if name.eq_ignore_ascii_case(key) {
            return Some(val);
        }
        rest = next;
    }
    None
}

fn parse_dash(text: &str, base: Option<&Url>) -> ManifestInspection {
    let lower = text.to_ascii_lowercase();
    let is_live = lower.contains("type=\"dynamic\"") || lower.contains("type='dynamic'");

    let mut drm_systems: Vec<String> = Vec::new();
    let mut scan = lower.as_str();
    while let Some(pos) = scan.find("<contentprotection") {
        let rest = &scan[pos..];
        let end = rest
            .find('>')
            .map_or_else(|| rest.floor_char_boundary(512), |i| i + 1);
        let tag = &rest[..end];
        if tag.contains(WIDEVINE_UUID) || tag.contains("com.widevine.alpha") {
            push_unique(&mut drm_systems, "Widevine");
        }
        if tag.contains(PLAYREADY_UUID) || tag.contains("mspr") || tag.contains("playready") {
            push_unique(&mut drm_systems, "PlayReady");
        }
        if tag.contains(FAIRPLAY_ID) || tag.contains("fairplay") {
            push_unique(&mut drm_systems, "FairPlay");
        }
        if end == 0 {
            break;
        }
        scan = &rest[end..];
    }

    let mut variants = Vec::new();
    let mut rscan = text;
    let mut rl_buf = lower.as_str();
    while let Some(pos) = rl_buf.find("<representation") {
        let tag_rest = &rscan[pos..];
        let lower_rest = &rl_buf[pos..];
        let end = tag_rest
            .find('>')
            .map_or_else(|| tag_rest.floor_char_boundary(512), |i| i + 1);
        let tag = &tag_rest[..end];
        let bandwidth = extract_xml_attr(tag, "bandwidth").and_then(|s| s.parse::<u64>().ok());
        let width = extract_xml_attr(tag, "width");
        let height = extract_xml_attr(tag, "height");
        let resolution = match (width, height) {
            (Some(w), Some(h)) => Some(format!("{w}x{h}")),
            _ => None,
        };
        let codecs = extract_xml_attr(tag, "codecs").map(str::to_owned);
        let mime_type = extract_xml_attr(tag, "mimeType").map(str::to_owned);

        // Best-effort BaseURL inside this Representation block.
        let block_end = lower_rest
            .find("</representation>")
            .unwrap_or_else(|| lower_rest.floor_char_boundary(1024));
        let inner = &tag_rest[end.min(block_end)..block_end];
        let url = extract_base_url_tag(inner).and_then(|u| resolve_url(base, u));

        if variants.len() < 128 {
            variants.push(StreamVariant {
                url,
                bandwidth,
                resolution,
                codecs,
                mime_type,
            });
        }
        if end == 0 || end > tag_rest.len() || end > lower_rest.len() {
            break;
        }
        rscan = &tag_rest[end..];
        rl_buf = &lower_rest[end..];
    }

    let drm = if drm_systems.is_empty() {
        DrmVerdict::Clear
    } else {
        DrmVerdict::DrmUnsupported {
            systems: drm_systems,
        }
    };

    ManifestInspection {
        kind: ManifestKind::Dash,
        is_live,
        drm,
        variants,
    }
}

fn extract_xml_attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let lower_tag = tag.to_ascii_lowercase();
    let needle = format!("{}=", attr.to_ascii_lowercase());
    let mut offset = 0usize;
    while let Some(found) = lower_tag[offset..].find(&needle) {
        let abs = offset + found;
        let boundary_ok = abs == 0 || lower_tag.as_bytes()[abs - 1].is_ascii_whitespace();
        let after = &tag[abs + needle.len()..];
        if boundary_ok {
            if let Some(q) = after.strip_prefix('"') {
                return q.find('"').map(|i| &q[..i]);
            }
            if let Some(q) = after.strip_prefix('\'') {
                return q.find('\'').map(|i| &q[..i]);
            }
        }
        offset = abs + needle.len();
    }
    None
}

fn extract_base_url_tag(block: &str) -> Option<&str> {
    let lower = block.to_ascii_lowercase();
    let start_tag = lower.find("<baseurl")?;
    let after_open = block[start_tag..].find('>')? + start_tag + 1;
    let end_tag = lower[after_open..].find("</baseurl>")? + after_open;
    Some(block[after_open..end_tag].trim())
}
