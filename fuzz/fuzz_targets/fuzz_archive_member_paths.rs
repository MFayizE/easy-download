#![no_main]

use std::path::Component;

use dm_postproc::archive::sanitize::{SeenPaths, sanitize_member_path};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(raw) = std::str::from_utf8(data) {
        if let Ok(rel) = sanitize_member_path(raw) {
            let s = rel.to_string_lossy();
            assert!(
                !s.contains(':'),
                "colon/ADS leaked through sanitizer: {s:?}"
            );
            assert!(!s.contains('\0'), "NUL leaked through sanitizer: {s:?}");
            for comp in rel.components() {
                assert!(
                    matches!(comp, Component::Normal(_)),
                    "non-normal component leaked through sanitizer: {comp:?}"
                );
            }
            let mut seen = SeenPaths::default();
            assert!(seen.record(&rel).is_ok());
            assert!(seen.record(&rel).is_err());
        }
    }
});
