#![no_main]

use std::collections::BTreeMap;

use dm_net::{
    RedirectPolicy, RedirectState, same_origin, validate_request_url, validate_target_host,
};
use dm_protocol::Redacted;
use http::Method;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };

    let (first, second) = s
        .split_once('\n')
        .unwrap_or((s, "https://example.org/next"));

    let _ = validate_request_url(first, false);
    let _ = validate_request_url(first, true);
    let _ = validate_target_host(first, false);

    if let Ok(initial) = validate_request_url("https://example.com/start", false) {
        let mut headers = BTreeMap::new();
        headers.insert(
            "authorization".to_owned(),
            Redacted::new("Bearer secret-token".to_owned()),
        );
        headers.insert("cookie".to_owned(), Redacted::new("sid=abc".to_owned()));
        let mut state = RedirectState::new(
            Method::GET,
            initial.clone(),
            headers,
            RedirectPolicy::default(),
        );
        for status in [301u16, 302, 303, 307, 308] {
            let _ = state.advance(status, second);
            if !same_origin(&initial, state.current_url()) {
                assert!(!state.headers().contains_key("authorization"));
                assert!(!state.headers().contains_key("cookie"));
            }
        }
    }
});
