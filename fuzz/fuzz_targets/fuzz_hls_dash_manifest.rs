#![no_main]

use dm_postproc::media::manifest::{MAX_MANIFEST_BYTES, inspect_manifest};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let res = inspect_manifest(data, Some("https://cdn.example.com/live/master.m3u8"));
    if data.len() > MAX_MANIFEST_BYTES {
        assert!(res.is_err());
    } else if let Ok(info) = res {
        assert!(info.variants.len() <= 128);
    }
});
