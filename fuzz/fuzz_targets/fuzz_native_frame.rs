#![no_main]

use std::time::Duration;

use dm_native_host::frame::{self, FrameError, MAX_IN};
use dm_native_host::protocol::{ErrorFrame, parse_request, to_frame_bytes};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // 1. Duplicate-key scanner and typed decoder must never panic on arbitrary bytes.
    let scan = frame::reject_duplicate_keys(data);
    let parsed = parse_request(data);
    // Anything the scanner rejects can never become a typed request.
    if scan.is_err() {
        assert!(parsed.is_err());
    }
    // Every rejection serializes to a bounded, well-formed error frame.
    if let Err(err) = &parsed {
        let bytes =
            to_frame_bytes(&ErrorFrame::new(err.rid, err.code)).expect("error frame serializes");
        assert!(bytes.len() <= frame::MAX_OUT);
        serde_json::from_slice::<serde_json::Value>(&bytes).expect("error frame is JSON");
    }

    // 2. Treat the same bytes as a raw inbound stream: length-prefix handling must be total.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let mut reader = data;
        loop {
            match frame::read_frame_with(&mut reader, MAX_IN, Duration::from_millis(50)).await {
                Ok(Some(payload)) => {
                    assert!(!payload.is_empty() && payload.len() <= MAX_IN);
                    let _ = parse_request(&payload);
                }
                Ok(None) => break,
                Err(
                    FrameError::TooLarge
                    | FrameError::Empty
                    | FrameError::NotUtf8
                    | FrameError::Truncated,
                ) => break,
                Err(other) => panic!("unexpected framing error: {other:?}"),
            }
        }
    });
});
