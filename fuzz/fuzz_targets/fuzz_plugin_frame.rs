#![no_main]
//! Untrusted plugin-host stdio stream: framing never panics or yields more than `MAX_FRAME`, and
//! both message directions decode without panicking.

use std::io::Cursor;

use dm_plugins::frame::{MAX_FRAME, decode, read_frame, write_frame};
use dm_plugins::proto::{FromHost, ToHost};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut stream = Cursor::new(data);
    while let Ok(payload) = read_frame(&mut stream) {
        assert!(!payload.is_empty() && payload.len() <= MAX_FRAME);
        let _ = decode::<ToHost>(&payload);
        let _ = decode::<FromHost>(&payload);
        let mut out = Vec::new();
        write_frame(&mut out, &payload).expect("a read frame can be written back");
        assert_eq!(out.len(), payload.len() + 4);
    }
    // Also decode the raw input as an unframed payload.
    let _ = decode::<ToHost>(data);
    let _ = decode::<FromHost>(data);
});
