//! `nw_path_monitor` of the Network framework. It reports the current path once after it starts
//! and again whenever the path changes, to an Objective-C block that `block2` builds.

use std::ffi::{c_char, c_void};
use std::fmt;
use std::ptr::NonNull;
use std::sync::OnceLock;

use block2::{Block, RcBlock};
use tokio::sync::watch;

use super::{ConnectionCost, MeteredError};

/// `nw_path_status_satisfied` of `Network/path.h`.
const PATH_SATISFIED: i32 = 1;

type Answer = Option<Result<ConnectionCost, MeteredError>>;

// SAFETY: the signatures are those of `Network/path_monitor.h` and `Network/path.h`; the objects
// are opaque pointers and `nw_path_status_t` is a C enum of `int` size.
#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    fn nw_path_monitor_create() -> *mut c_void;
    fn nw_path_monitor_set_update_handler(
        monitor: *mut c_void,
        handler: &Block<dyn Fn(*mut c_void)>,
    );
    fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
    fn nw_path_monitor_start(monitor: *mut c_void);
    fn nw_path_monitor_cancel(monitor: *mut c_void);
    fn nw_path_get_status(path: *mut c_void) -> i32;
    fn nw_path_is_expensive(path: *mut c_void) -> bool;
    fn nw_path_is_constrained(path: *mut c_void) -> bool;
    fn nw_release(object: *mut c_void);
}

// SAFETY: the signatures are those of `dispatch/queue.h` and `dispatch/object.h`, which are part of
// libSystem and always linked.
unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut c_void;
    fn dispatch_release(object: *mut c_void);
}

/// A started monitor and its queue; both are released on drop.
struct Watching {
    monitor: NonNull<c_void>,
    queue: NonNull<c_void>,
    answer: watch::Receiver<Answer>,
}

// SAFETY: `nw_path_monitor_t` and `dispatch_queue_t` are reference-counted objects whose functions
// may be called from any thread. The pointers are used only to start, cancel and release them,
// with `&mut self` or by the constructor.
unsafe impl Send for Watching {}
// SAFETY: as above; through `&self` only the `watch::Receiver` is used, which is `Sync`.
unsafe impl Sync for Watching {}

impl Watching {
    fn start() -> Result<Self, MeteredError> {
        let missing = |what: &str| MeteredError::Unavailable(format!("{what} returned nothing"));
        let (sender, answer) = watch::channel(None);
        let handler = RcBlock::new(move |path: *mut c_void| {
            sender.send_replace(Some(read(path)));
        });
        // SAFETY: the label is a NUL-terminated static string; null attributes mean a serial queue.
        let queue = unsafe {
            dispatch_queue_create(
                c"io.github.mfayize.downdeck.metered".as_ptr(),
                std::ptr::null(),
            )
        };
        let queue = NonNull::new(queue).ok_or_else(|| missing("dispatch_queue_create"))?;
        // SAFETY: takes no arguments and returns an owned object or null.
        let monitor = unsafe { nw_path_monitor_create() };
        let Some(monitor) = NonNull::new(monitor) else {
            // SAFETY: gives back the only reference to the queue just created.
            unsafe { dispatch_release(queue.as_ptr()) };
            return Err(missing("nw_path_monitor_create"));
        };
        // SAFETY: `monitor` and `queue` are live objects owned here. The block has the signature
        // of `nw_path_monitor_update_handler_t`; the monitor copies it, so it may be dropped when
        // this function returns, and what it captured (`watch::Sender`) is `Send + Sync`, so it
        // may run on the queue. The handler and the queue are set before the start, as required.
        unsafe {
            nw_path_monitor_set_update_handler(monitor.as_ptr(), &handler);
            nw_path_monitor_set_queue(monitor.as_ptr(), queue.as_ptr());
            nw_path_monitor_start(monitor.as_ptr());
        }
        Ok(Self {
            monitor,
            queue,
            answer,
        })
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        // SAFETY: both objects are live and owned by this value, and are not used afterwards. A
        // handler call that is already queued holds its own references to the monitor, the block
        // and the queue, so it stays valid until it has run.
        unsafe {
            nw_path_monitor_cancel(self.monitor.as_ptr());
            nw_release(self.monitor.as_ptr());
            dispatch_release(self.queue.as_ptr());
        }
    }
}

/// Reads the path the monitor passed to its handler.
fn read(path: *mut c_void) -> Result<ConnectionCost, MeteredError> {
    if path.is_null() {
        return Err(MeteredError::Undefined);
    }
    // SAFETY: the monitor passes a live `nw_path_t` that is valid for the duration of the handler
    // call, which this function does not outlive; the three functions only read it.
    let (status, expensive, constrained) = unsafe {
        (
            nw_path_get_status(path),
            nw_path_is_expensive(path),
            nw_path_is_constrained(path),
        )
    };
    classify(status, expensive, constrained)
}

fn classify(
    status: i32,
    expensive: bool,
    constrained: bool,
) -> Result<ConnectionCost, MeteredError> {
    if status != PATH_SATISFIED {
        return Err(MeteredError::Undefined);
    }
    Ok(if expensive || constrained {
        ConnectionCost::Metered
    } else {
        ConnectionCost::Unmetered
    })
}

/// Started by the first question; from then on questions read what the monitor reported last.
#[derive(Default)]
pub(super) struct Monitor(OnceLock<Result<Watching, MeteredError>>);

impl fmt::Debug for Monitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Monitor")
            .field(&self.0.get().is_some())
            .finish()
    }
}

impl Monitor {
    pub(super) async fn query(&self) -> Result<ConnectionCost, MeteredError> {
        let watching = self
            .0
            .get_or_init(Watching::start)
            .as_ref()
            .map_err(Clone::clone)?;
        let mut answer = watching.answer.clone();
        // The first report arrives a moment after the start; the caller limits the wait.
        let found = answer.wait_for(Option::is_some).await;
        found
            .ok()
            .and_then(|answer| answer.clone())
            .unwrap_or(Err(MeteredError::Undefined))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_classified_as_documented() {
        assert_eq!(classify(1, false, false), Ok(ConnectionCost::Unmetered));
        for (expensive, constrained) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                classify(1, expensive, constrained),
                Ok(ConnectionCost::Metered)
            );
        }
        for status in [0, 2, 3, -1] {
            assert_eq!(classify(status, true, true), Err(MeteredError::Undefined));
        }
    }

    /// Spike S7.6: the block is called, and monitors can be created and dropped repeatedly.
    #[tokio::test]
    async fn monitors_can_be_started_and_dropped_repeatedly() {
        for _ in 0..50 {
            let monitor = Monitor::default();
            let answer = tokio::time::timeout(super::super::QUERY_TIMEOUT, monitor.query()).await;
            assert!(answer.is_ok(), "the block was not called");
        }
        // Dropped before the first report.
        for _ in 0..50 {
            drop(Watching::start());
        }
    }
}
