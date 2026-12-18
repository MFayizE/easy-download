#![forbid(unsafe_code)]

//! Pure, I/O-free domain core for `EASY DOWNLOAD`.
//!
//! Contains core architectural trait boundaries, `SafeDestPath` filename and
//! template sanitization, `RuleRouter`, download lifecycle state machine,
//! EWMA/AIMD adaptive segmentation & priority scheduler, and Smart Refresh
//! identity validation. Intentionally depends on zero networking, SQLite,
//! HTTP server, or OS FFI crates.

pub mod error;
pub mod refresh;
pub mod router;
pub mod sanitize;
pub mod scheduler;
pub mod state;
pub mod traits;

pub use dm_protocol;
pub use error::{CoreError, DbError, NetError, StorageError};
pub use refresh::{
    RemoteProbeIdentity, ResumeDecision, SMART_REFRESH_MIN_DURABLE_BYTES, SavedDownloadIdentity,
    SmartRefreshDecision, evaluate_smart_refresh, validate_resume_probe,
    verify_smart_refresh_sample,
};
pub use router::{RuleRouter, glob_match_ascii_ci};
pub use sanitize::{
    MAX_FINAL_FILENAME_BYTES, MAX_FS_FILENAME_BYTES, MAX_STEM_BYTES, SafeDestPath, TemplateVars,
    resolve_safe_dest, resolve_safe_template, sanitize_filename,
};
pub use scheduler::{
    AdaptiveController, BLOCK_SIZE, DEFAULT_HOST_CAP, HARD_MAX_CONNS, HedgeRequest,
    MIN_PARALLEL_FILE_BYTES, RangePriority, SchedulerAction, SegmentLease, SegmentPlan,
};
pub use state::{DownloadStateMachine, StateTrigger};
