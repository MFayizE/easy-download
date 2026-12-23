#![no_main]

//! Phase 6: remote credential parsing (`Authorization` header, `ddk_<id8>_<secret43>` keys,
//! `--public-origin` normalization, secret-in-URL detection) must never panic and must only ever
//! accept the exact documented shapes.

use dm_ipc::remote::config::normalize_public_origin;
use dm_ipc::remote::keys::{MAX_CREDENTIAL_BYTES, key_digest, parse_bearer, parse_key};
use dm_ipc::remote::query_has_secret_param;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    if let Some(token) = parse_bearer(text) {
        assert!(
            text.len() <= MAX_CREDENTIAL_BYTES,
            "oversized header accepted"
        );
        assert!(text.starts_with("Bearer "));
        assert!(!token.is_empty());
        assert!(
            token
                .bytes()
                .all(|b| !b.is_ascii_whitespace() && !b.is_ascii_control()),
            "whitespace / control byte inside accepted token"
        );
    }

    // Keys are fixed-shape: `ddk_` + 8 id chars + `_` + 43 base64url chars.
    if let Some(parsed) = parse_key(text) {
        assert_eq!(parsed.id8.len(), 8);
        assert_eq!(parsed.secret.len(), 43);
        assert_eq!(text.len(), "ddk_".len() + 8 + 1 + 43);
        assert!(
            parsed
                .secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "non-base64url byte in secret"
        );
        // The cache index is a pure function of the key.
        assert_eq!(key_digest(text), key_digest(text));
    }

    // Public origin: accepted values are canonical and stable under re-normalization.
    if let Ok(origin) = normalize_public_origin(text) {
        assert!(origin.starts_with("https://"));
        assert!(
            !origin[8..].contains(['/', '?', '#', '@', '\\', ' ']),
            "non-origin text accepted: {origin:?}"
        );
        assert_eq!(
            normalize_public_origin(&origin).as_deref(),
            Ok(origin.as_str())
        );
    }

    // Query-string secret detection never panics.
    let _ = query_has_secret_param(text);
});
