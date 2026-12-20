#![no_main]

use dm_protocols::metalink::{MAX_MIRRORS_PER_FILE, parse_metalink};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(doc) = parse_metalink(data) {
        assert!(!doc.files.is_empty());
        for file in &doc.files {
            assert!(!file.name.is_empty());
            assert!(!file.name.contains(".."));
            assert!(!file.name.contains(':'));
            assert!(!file.name.contains('\0'));
            assert!(!file.mirrors.is_empty());
            assert!(file.mirrors.len() <= MAX_MIRRORS_PER_FILE);
            for mirror in &file.mirrors {
                assert!(
                    mirror.url.starts_with("http://") || mirror.url.starts_with("https://"),
                    "unexpected mirror scheme: {}",
                    mirror.url
                );
            }
            if let Some(ref pieces) = file.pieces {
                assert!(!pieces.hashes.is_empty());
                for h in &pieces.hashes {
                    assert_eq!(h.len(), pieces.algo.expected_hex_len());
                }
            }
        }
    }
});
