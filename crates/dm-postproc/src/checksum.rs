//! Same-origin sibling checksum auto-fetch & bounded parser (`ADR-021`, `T21`).
//!
//! Security guarantees:
//! - Hard `<= 64 KiB` input cap (`MAX_CHECKSUM_BYTES`).
//! - Zero cookies/auth headers sent on sibling probes.
//! - Strict same-origin check on both probe URLs and every redirect hop.
//! - Supports GNU (`<hex>  <name>` / `<hex> *<name>`), BSD (`SHA256 (<name>) = <hex>`),
//!   and bare single-digest `.sha256` / `.sha512` files.

use std::collections::BTreeMap;

use dm_net::SecureHttpTransport;
use dm_protocol::v1::{ChecksumAlgo, ProxySpec};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::minisign::MAX_SIGNATURE_BYTES;

/// Hard maximum size accepted for any sibling checksum document (`64 KiB`).
pub const MAX_CHECKSUM_BYTES: usize = 64 * 1024;

/// Errors returned by [`parse_checksum_document`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChecksumError {
    #[error("checksum document exceeds maximum allowed size ({MAX_CHECKSUM_BYTES} B)")]
    TooLarge,
}

/// A discovered sibling checksum entry returned by [`fetch_sibling_checksum`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiblingChecksum {
    pub algo: ChecksumAlgo,
    pub expected_hex: String,
    pub source_url: String,
}

/// How files beside a download are requested. They get the limits of the download itself: its
/// allowed hosts (through `transport`), its proxy and its private-network opt-in, but none of its
/// headers or cookies.
#[derive(Clone)]
pub struct SiblingAccess {
    pub transport: SecureHttpTransport,
    pub proxy: Option<ProxySpec>,
    pub allow_private_network: bool,
}

/// Parses up to `64 KiB` of checksum text linearly and returns the matching
/// `(ChecksumAlgo, lowercase_hex)` for `target_filename` if present.
pub fn parse_checksum_document(
    raw: &[u8],
    target_filename: &str,
) -> Result<Option<(ChecksumAlgo, String)>, ChecksumError> {
    if raw.len() > MAX_CHECKSUM_BYTES {
        return Err(ChecksumError::TooLarge);
    }
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    // Fast path: bare single-digest `.sha256` / `.sha512` file.
    let single_token = trimmed.split_whitespace().next().unwrap_or("");
    if trimmed.lines().count() == 1
        && single_token.len() == trimmed.len()
        && let Some(algo) = algo_for_hex_len(single_token)
    {
        return Ok(Some((algo, single_token.to_ascii_lowercase())));
    }

    let wanted = normalize_match_name(target_filename);

    for raw_line in trimmed.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        // BSD style: `SHA256 (filename) = <hex>` / `SHA512 (filename) = <hex>`
        if let Some((algo, name, digest)) = parse_bsd_line(line)
            && !wanted.is_empty()
            && normalize_match_name(name) == wanted
        {
            return Ok(Some((algo, digest.to_ascii_lowercase())));
        }

        // GNU style: `<hex>  <filename>` or `<hex> *<filename>`
        if let Some((algo, name, digest)) = parse_gnu_line(line)
            && !wanted.is_empty()
            && normalize_match_name(name) == wanted
        {
            return Ok(Some((algo, digest.to_ascii_lowercase())));
        }
    }

    Ok(None)
}

fn algo_for_hex_len(s: &str) -> Option<ChecksumAlgo> {
    if !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match s.len() {
        64 => Some(ChecksumAlgo::Sha256),
        128 => Some(ChecksumAlgo::Sha512),
        _ => None,
    }
}

fn normalize_match_name(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('*');
    let no_dot_slash = trimmed.strip_prefix("./").unwrap_or(trimmed);
    let base = no_dot_slash
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(no_dot_slash);
    base.to_owned()
}

fn parse_gnu_line(line: &str) -> Option<(ChecksumAlgo, &str, &str)> {
    let split = line.find(|c: char| c.is_ascii_whitespace())?;
    let hex = &line[..split];
    let algo = algo_for_hex_len(hex)?;
    let rest = line[split..].trim_start();
    if rest.is_empty() {
        return None;
    }
    let name = rest.strip_prefix('*').unwrap_or(rest).trim();
    if name.is_empty() {
        return None;
    }
    Some((algo, name, hex))
}

fn parse_bsd_line(line: &str) -> Option<(ChecksumAlgo, &str, &str)> {
    let (prefix, rest) = line.split_once('(')?;
    let algo = match prefix.trim().to_ascii_uppercase().as_str() {
        "SHA256" => ChecksumAlgo::Sha256,
        "SHA512" => ChecksumAlgo::Sha512,
        _ => return None,
    };
    let (name, after_paren) = rest.rsplit_once(')')?;
    let digest = after_paren.trim().strip_prefix('=')?.trim();
    if algo_for_hex_len(digest) != Some(algo) {
        return None;
    }
    Some((algo, name, digest))
}

/// Builds the 4 canonical same-origin sibling checksum URLs in probe order.
pub fn candidate_sibling_urls(final_url: &str) -> Vec<(String, bool)> {
    let Ok(parsed) = Url::parse(final_url) else {
        return Vec::new();
    };
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Vec::new();
    }
    // Strip query/fragment when probing sibling files so signed tokens are not echoed.
    let mut base = parsed;
    base.set_query(None);
    base.set_fragment(None);
    let base_str = base.as_str().to_owned();
    let mut out = vec![
        (format!("{base_str}.sha256"), true),
        (format!("{base_str}.sha512"), true),
    ];
    if let Ok(sums256) = base.join("SHA256SUMS") {
        out.push((sums256.into(), false));
    }
    if let Ok(sums512) = base.join("SHA512SUMS") {
        out.push((sums512.into(), false));
    }
    out
}

/// One file beside a download, without any header of the download. `None` when it is not there,
/// too large, or on another origin.
async fn get_sibling(
    access: &SiblingAccess,
    url: &str,
    final_url: &str,
    max_bytes: usize,
    cancel: CancellationToken,
) -> Option<(Vec<u8>, String)> {
    let resp = access
        .transport
        .get_bounded(
            url,
            BTreeMap::new(), // Zero cookies / Authorization / custom headers.
            None,
            access.proxy.as_ref(),
            access.allow_private_network,
            Some(final_url), // Strict same-origin enforcement on every hop.
            max_bytes,
            cancel,
        )
        .await
        .ok()?;
    (resp.status == 200 && resp.body.len() <= max_bytes).then_some((resp.body, resp.final_url))
}

/// The `.minisig` file beside a download, if there is one.
pub async fn fetch_sibling_signature(
    access: &SiblingAccess,
    final_url: &str,
    cancel: CancellationToken,
) -> Option<Vec<u8>> {
    let mut url = Url::parse(final_url).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.path().ends_with('/') {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    let url = format!("{url}.minisig");
    get_sibling(access, &url, final_url, MAX_SIGNATURE_BYTES, cancel)
        .await
        .map(|(body, _)| body)
}

/// Probes same-origin sibling checksum URLs with **zero** cookies/auth headers.
/// Cross-origin redirects, `> 64 KiB` bodies, and non-`200` responses are
/// silently skipped so sibling probing never breaks a completed download.
///
/// A checksum list is searched for the name in the URL first, because the saved file may have
/// been renamed, and then for `target_filename`.
pub async fn fetch_sibling_checksum(
    access: &SiblingAccess,
    final_url: &str,
    target_filename: &str,
    cancel: CancellationToken,
) -> Option<SiblingChecksum> {
    let url_name = Url::parse(final_url).ok().and_then(|url| {
        let last = url.path_segments()?.next_back()?.to_owned();
        (!last.is_empty()).then_some(last)
    });
    for (probe_url, is_per_file) in candidate_sibling_urls(final_url) {
        if cancel.is_cancelled() {
            return None;
        }
        let Some((body, source_url)) = get_sibling(
            access,
            &probe_url,
            final_url,
            MAX_CHECKSUM_BYTES,
            cancel.clone(),
        )
        .await
        else {
            continue;
        };
        let found = url_name
            .as_deref()
            .into_iter()
            .chain([target_filename])
            .find_map(|name| parse_checksum_document(&body, name).ok().flatten());
        if let Some((algo, expected_hex)) = found {
            // Guard per-file `.sha256`/`.sha512` against mismatches where a server
            // returns an unexpected algorithm extension.
            if is_per_file
                && ((probe_url.ends_with(".sha256") && algo != ChecksumAlgo::Sha256)
                    || (probe_url.ends_with(".sha512") && algo != ChecksumAlgo::Sha512))
            {
                continue;
            }
            return Some(SiblingChecksum {
                algo,
                expected_hex,
                source_url,
            });
        }
    }
    None
}
