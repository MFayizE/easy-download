#![no_main]

use dm_net::parse_content_disposition_filename;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = parse_content_disposition_filename(s);
    }
});
