#![no_main]

use dm_protocols::torrent::{parse_magnet_uri, parse_torrent_bytes};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(meta) = parse_torrent_bytes(data) {
        assert!(!meta.files.is_empty());
        assert!(!meta.piece_hashes_v1.is_empty());
        for f in &meta.files {
            assert!(!f.relative_path.is_empty());
            assert!(!f.relative_path.contains(".."));
            assert!(!f.relative_path.contains(':'));
            assert!(!f.relative_path.contains('\0'));
        }
    }
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = parse_magnet_uri(s);
    }
});
