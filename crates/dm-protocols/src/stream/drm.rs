//! The engine's own DRM refusal rules (design §2). They do not use, and are not relaxed by, the
//! manifest classifier in `dm-postproc`: either one refusing stops a job.

use super::StreamError;

/// Accepts an `EXT-X-KEY` / `EXT-X-SESSION-KEY` only for `NONE` or full-segment `AES-128` with the
/// `identity` key format. Returns `true` when segments are encrypted.
pub fn check_hls_key(
    method: Option<&str>,
    keyformat: Option<&str>,
    uri: Option<&str>,
) -> Result<bool, StreamError> {
    let identity = keyformat.is_none_or(|f| f.eq_ignore_ascii_case("identity"));
    if !identity {
        return Err(StreamError::Drm("a key format other than `identity`"));
    }
    if uri.is_some_and(|u| u.trim_start().to_ascii_lowercase().starts_with("skd:")) {
        return Err(StreamError::Drm("FairPlay key URI"));
    }
    match method {
        Some("NONE") => Ok(false),
        Some("AES-128") => Ok(true),
        Some(m) if m.starts_with("SAMPLE-AES") => Err(StreamError::Drm("SAMPLE-AES")),
        _ => Err(StreamError::Drm("unknown encryption method")),
    }
}

/// Box types that mark common encryption: encrypted sample entries and protection boxes.
pub fn check_box_type(kind: [u8; 4]) -> Result<(), StreamError> {
    match &kind {
        b"encv" | b"enca" | b"encs" | b"enct" | b"encm" => {
            Err(StreamError::Drm("encrypted sample entry"))
        }
        b"sinf" | b"tenc" | b"pssh" | b"senc" => Err(StreamError::Drm("common encryption")),
        _ => Ok(()),
    }
}

/// MPEG-TS `stream_type` values used by `SAMPLE-AES` transport streams.
pub fn check_ts_stream_type(stream_type: u8) -> Result<(), StreamError> {
    match stream_type {
        0xC1 | 0xC2 | 0xCF | 0xDB => Err(StreamError::Drm("SAMPLE-AES transport stream")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_none_and_identity_aes128_pass() {
        assert_eq!(check_hls_key(Some("NONE"), None, None).ok(), Some(false));
        assert_eq!(check_hls_key(Some("AES-128"), None, None).ok(), Some(true));
        assert_eq!(
            check_hls_key(Some("AES-128"), Some("identity"), Some("k.bin")).ok(),
            Some(true)
        );
        for (method, format, uri) in [
            (Some("SAMPLE-AES"), None, None),
            (Some("SAMPLE-AES-CTR"), None, None),
            (Some("AES-256"), None, None),
            (None, None, None),
            (
                Some("AES-128"),
                Some("com.apple.streamingkeydelivery"),
                None,
            ),
            (
                Some("AES-128"),
                Some("urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"),
                None,
            ),
            (Some("AES-128"), Some("com.microsoft.playready"), None),
            (Some("AES-128"), None, Some("skd://asset")),
        ] {
            assert!(
                matches!(check_hls_key(method, format, uri), Err(StreamError::Drm(_))),
                "{method:?} {format:?} {uri:?}"
            );
        }
    }

    #[test]
    fn encrypted_box_and_stream_types_are_refused() {
        for kind in [b"encv", b"enca", b"pssh", b"tenc", b"senc", b"sinf"] {
            assert!(check_box_type(*kind).is_err());
        }
        assert!(check_box_type(*b"avc1").is_ok());
        assert!(check_ts_stream_type(0xDB).is_err());
        assert!(check_ts_stream_type(0xCF).is_err());
        assert!(check_ts_stream_type(0x1B).is_ok());
    }
}
