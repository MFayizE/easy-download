#![forbid(unsafe_code)]

//! Crash-safe SQLite WAL persistence (`rusqlite >= 0.44.0`, bundled SQLite
//! `3.55.0`), single-writer actor + read pool, sanitized FTS5 permanent
//! history, and `W1–W6` crash-consistency reconciliation for `Downdeck`.

pub mod fts;
pub mod migrations;
pub mod recovery;
pub mod schema;
pub mod store;

pub use dm_core;
pub use dm_platform;
pub use fts::{MAX_FTS5_QUERY_CHARS, MAX_FTS5_TERMS, sanitize_fts5_query};
pub use recovery::{
    PartialAuditResult, RecoveryHooks, RecoveryReport, audit_partial_file, reconcile_on_startup,
};
pub use schema::{
    MIN_SAFE_SQLITE_VERSION_NUMBER, assert_safe_sqlite_version, sqlite_version_number,
    sqlite_version_string,
};
pub use store::{
    DbConfig, EnqueueKeyClaim, NewDownloadRecord, PartialInUse, PartialPlace, ProbeMetadataUpdate,
    RemoteKeyRow, SavedRemoteRow, SigningKeyRow, SqliteStore, StoreOpenReport,
};
