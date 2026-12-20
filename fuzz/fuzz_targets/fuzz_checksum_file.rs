#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = dm_postproc::checksum::parse_checksum_document(data, "release.tar.xz");
});
