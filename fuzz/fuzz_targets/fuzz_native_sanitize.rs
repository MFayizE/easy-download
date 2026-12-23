#![no_main]

use std::collections::BTreeMap;

use dm_native_host::sanitize::{
    ConsentFlags, sanitize_filename_hint, sanitize_headers, validate_download_id, validate_url,
};
use libfuzzer_sys::fuzz_target;

fn clean(s: &str) -> bool {
    !s.chars().any(|c| c == '\r' || c == '\n' || c == '\0')
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    if let Ok(url) = validate_url(text) {
        let parsed = url::Url::parse(&url).expect("validated URL re-parses");
        assert!(matches!(parsed.scheme(), "http" | "https"));
        assert!(clean(&url) && !url.chars().any(char::is_whitespace));
    }

    if let Ok(name) = sanitize_filename_hint(text) {
        assert!(!name.is_empty() && clean(&name));
        assert!(!name.contains('/') && !name.contains('\\'));
    }

    let _ = validate_download_id(text);

    // Split the input into header-ish lines: `name: value`.
    let mut headers = BTreeMap::new();
    for line in text.split('\u{1f}').take(16) {
        if let Some((name, value)) = line.split_once('\u{1e}') {
            headers.insert(name.to_owned(), value.to_owned());
        }
    }
    for consent in [
        ConsentFlags {
            cookies: false,
            authorization: false,
        },
        ConsentFlags {
            cookies: true,
            authorization: true,
        },
    ] {
        if let Ok(out) = sanitize_headers(&headers, consent) {
            for (name, value) in &out.headers {
                assert!(clean(name) && clean(value) && value.is_ascii());
                if !consent.cookies {
                    assert!(!name.eq_ignore_ascii_case("cookie"));
                }
                if !consent.authorization {
                    assert!(!name.eq_ignore_ascii_case("authorization"));
                }
            }
        }
    }
});
