#![no_main]

use dm_net::{parse_alt_svc_h3, parse_content_range, parse_retry_after_clamped};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = parse_content_range(s);
        if let Some(secs) = parse_retry_after_clamped(s, 1_700_000_000) {
            assert!((1..=300).contains(&secs));
        }
        let _ = parse_alt_svc_h3(s, 443);
    }
});
