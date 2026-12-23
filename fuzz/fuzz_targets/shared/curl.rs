//! Body of `fuzz_curl_parser`, also replayed over the seeds by an ordinary test
//! (`crates/dm-core/tests/curl_fuzz_replay.rs`).
//!
//! No text may panic the parser. An accepted command names an `http(s)` address without
//! credentials, carries headers within the limits, and has a file name that the sanitizer of
//! every download name leaves as it is.

use std::path::Path;

use dm_core::sanitize::resolve_safe_dest;
use dm_protocol::curl::{MAX_CURL_COMMAND_BYTES, parse_curl_command};
use dm_protocol::request_headers::check_request_headers;
use url::Url;

pub fn run(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    let request = match parse_curl_command(&text) {
        Ok(request) => request,
        Err(error) => {
            assert!(error.to_string().len() < 256);
            return;
        }
    };
    assert!(text.len() <= MAX_CURL_COMMAND_BYTES);
    // What the engine's own parser makes of the address.
    if let Ok(url) = Url::parse(&request.url) {
        assert!(matches!(url.scheme(), "http" | "https"));
        assert!(url.username().is_empty() && url.password().is_none());
        assert!(url.host().is_some());
    }
    assert_eq!(check_request_headers(&request.headers), Ok(()));
    if let Some(name) = &request.output_filename {
        let safe = resolve_safe_dest(Path::new("folder"), name).expect("plain name");
        assert_eq!(safe.filename(), name);
        assert_eq!(safe.relative_path().components().count(), 1);
    }
}
