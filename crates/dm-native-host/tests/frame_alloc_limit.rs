//! Proof that an oversize length prefix is rejected **before** any payload buffer is allocated.
//!
//! A counting global allocator records the largest single allocation requested. A positive control
//! (a legitimate 1 MiB frame) proves the instrument sees payload-sized allocations; then both
//! `MAX_IN + 1` and `u32::MAX` prefixes must be rejected without any allocation near that size.
//!
//! Lives in its own integration-test binary so the global allocator affects nothing else.
//! The only `unsafe` in the crate family is the `GlobalAlloc` forwarding impl below.

#![allow(unsafe_code, clippy::unwrap_used, clippy::expect_used)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use dm_native_host::frame::{self, FrameError, MAX_IN};

struct Counting;

static MAX_SINGLE: AtomicUsize = AtomicUsize::new(0);

fn record(size: usize) {
    MAX_SINGLE.fetch_max(size, Ordering::SeqCst);
}

// SAFETY: every method forwards unchanged arguments to `System`, which upholds the `GlobalAlloc`
// contract; the only extra work is a relaxed-free atomic `fetch_max` that neither allocates nor
// panics.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        // SAFETY: caller upholds `GlobalAlloc::alloc` preconditions; forwarded verbatim.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr`/`layout` come from a prior `alloc` through this allocator → `System`.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        // SAFETY: forwarded verbatim.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record(new_size);
        // SAFETY: forwarded verbatim; `ptr` was allocated by this allocator with `layout`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const ONE_MIB: usize = 1024 * 1024;

fn prefixed(len: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = len.to_le_bytes().to_vec();
    v.extend_from_slice(payload);
    v
}

// One #[test] only: the counter is process-global and the test harness runs tests in threads.
#[test]
fn oversize_prefix_is_rejected_before_any_payload_allocation() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();

    // Positive control: a valid 1 MiB frame must register a ≥ 1 MiB allocation.
    let payload = vec![b' '; ONE_MIB];
    let input = prefixed(u32::try_from(ONE_MIB).unwrap(), &payload);
    MAX_SINGLE.store(0, Ordering::SeqCst);
    let got = runtime.block_on(async { frame::read_frame(&mut &input[..]).await });
    let control_peak = MAX_SINGLE.load(Ordering::SeqCst);
    assert_eq!(got.unwrap().unwrap().len(), ONE_MIB);
    assert!(
        control_peak >= ONE_MIB,
        "instrument blind: control peak {control_peak}"
    );

    // Oversize prefixes: only the 4-byte prefix is present — nothing to read, nothing to allocate.
    for len in [u32::try_from(MAX_IN + 1).unwrap(), u32::MAX] {
        let input = len.to_le_bytes().to_vec();
        MAX_SINGLE.store(0, Ordering::SeqCst);
        let got = runtime.block_on(async { frame::read_frame(&mut &input[..]).await });
        let peak = MAX_SINGLE.load(Ordering::SeqCst);
        assert_eq!(got, Err(FrameError::TooLarge), "len={len}");
        assert!(
            peak < ONE_MIB,
            "len={len}: allocated {peak} bytes before rejecting"
        );
        assert!(
            peak < MAX_IN,
            "len={len}: allocated {peak} bytes before rejecting"
        );
    }

    // Boundary: exactly MAX_IN is allowed to allocate; MAX_IN + 1 is not.
    let input = prefixed(u32::try_from(MAX_IN).unwrap(), &vec![b' '; MAX_IN]);
    MAX_SINGLE.store(0, Ordering::SeqCst);
    let got = runtime.block_on(async { frame::read_frame(&mut &input[..]).await });
    assert_eq!(got.unwrap().unwrap().len(), MAX_IN);
    assert!(MAX_SINGLE.load(Ordering::SeqCst) >= MAX_IN);
}
