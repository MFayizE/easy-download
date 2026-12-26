use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use dm_core::error::DbError;
use dm_core::traits::{BoxFuture, MetadataStore, SegmentCheckpoint, VerifiedBlockCv};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    ChecksumAlgo, ChecksumSpec, DedupWarning, DownloadDetail, DownloadState, DownloadSummary,
    FilePresence, ListFilter, PriorityMode, RoutingRuleSpec, SearchResponse, SegmentState,
    SegmentView,
};
use rusqlite::types::Value;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, TransactionBehavior, params, params_from_iter,
};
use tokio::sync::{mpsc, oneshot};
use tracing::warn;
use uuid::Uuid;

use crate::fts::sanitize_fts5_query;
use crate::migrations::{now_epoch_ms, run_migrations, sha256_hex};
use crate::recovery::{
    PartialAuditResult, RecoveryHooks, RecoveryReport, audit_partial_file, reconcile_on_startup,
};
use crate::schema::{
    assert_safe_sqlite_version, configure_reader_pragmas, configure_writer_pragmas,
};

/// How many of the newest rows [`SqliteStore::recent_folders`] looks at.
const RECENT_FOLDER_ROWS: i64 = 500;

/// Configuration for opening [`SqliteStore`].
#[derive(Debug, Clone)]
pub struct DbConfig {
    pub db_path: PathBuf,
    pub synchronous_full: bool,
    pub read_pool_size: usize,
}

impl DbConfig {
    pub fn new(db_path: PathBuf) -> Self {
        Self {
            db_path,
            synchronous_full: false,
            read_pool_size: 2,
        }
    }
}

/// Information emitted when a new download row is created in SQLite.
#[derive(Debug, Clone)]
pub struct NewDownloadRecord {
    pub id: Option<String>,
    pub state: DownloadState,
    pub scheme: String,
    pub original_url: String,
    pub referrer_url: Option<String>,
    pub source_title: Option<String>,
    pub filename: String,
    pub dest_dir: String,
    pub final_path: Option<String>,
    pub temp_path: Option<String>,
    pub total_bytes: Option<u64>,
    pub priority_mode: PriorityMode,
    pub expected_checksum: Option<ChecksumSpec>,
    pub category: String,
    pub tags: Vec<String>,
    pub notes: String,
}

/// The partial file of an unfinished download.
#[derive(Debug, Clone)]
pub struct PartialInUse {
    pub path: std::path::PathBuf,
    /// The download runs right now, so the file may be created at any moment.
    pub active: bool,
}

/// Probe & routing metadata persisted after HTTP `HEAD`/`Range: bytes=0-0` probe.
#[derive(Debug, Clone)]
pub struct ProbeMetadataUpdate {
    pub final_url: String,
    pub filename: String,
    pub dest_dir: String,
    pub final_path: String,
    pub temp_path: String,
    pub total_bytes: Option<u64>,
    pub accept_ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
    pub category: String,
    pub priority_mode: PriorityMode,
}

/// Where an unfinished download goes on after its partial file was moved.
#[derive(Debug, Clone)]
pub struct PartialPlace {
    pub dest_dir: String,
    pub filename: String,
    pub final_path: String,
    pub temp_path: String,
}

/// Report returned by [`SqliteStore::open`] capturing any corruption quarantine.
#[derive(Debug, Clone, Default)]
pub struct StoreOpenReport {
    pub quarantined_db_path: Option<PathBuf>,
    pub sqlite_version: String,
}

enum WriteCmd {
    InsertDownload {
        record: Box<NewDownloadRecord>,
        reply: oneshot::Sender<Result<String, DbError>>,
    },
    UpdateState {
        id: String,
        state: DownloadState,
        dirty: bool,
        error_code: Option<ErrorCode>,
        error_message: Option<String>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    CommitCheckpoint {
        download_id: String,
        downloaded_bytes: u64,
        segments: Vec<SegmentCheckpoint>,
        block_cvs: Vec<VerifiedBlockCv>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    RecordStreamSegment {
        download_id: String,
        track: u32,
        seq: u32,
        bytes: u64,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    ClearStreamSegments {
        download_id: String,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    MarkFinalizing {
        download_id: String,
        computed_blake3: String,
        computed_sha256: Option<String>,
        final_path: Option<String>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    MarkCompleted {
        download_id: String,
        final_path: String,
        total_bytes: u64,
        computed_blake3: String,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    UpdatePresence {
        id: String,
        presence: FilePresence,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    MovePartial {
        id: String,
        place: Box<PartialPlace>,
        folder_key: String,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    RelinkFile {
        id: String,
        new_path: String,
        /// The daemon moved the file itself, so folder and name of the row change as well.
        moved: bool,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    DeleteDownload {
        id: String,
        reply: oneshot::Sender<Result<bool, DbError>>,
    },
    InsertRule {
        rule: Box<RoutingRuleSpec>,
        reply: oneshot::Sender<Result<String, DbError>>,
    },
    UpdateRule {
        id: String,
        rule: Box<RoutingRuleSpec>,
        reply: oneshot::Sender<Result<bool, DbError>>,
    },
    DeleteRule {
        id: String,
        reply: oneshot::Sender<Result<bool, DbError>>,
    },
    UpdateProbeMetadata {
        id: String,
        update: Box<ProbeMetadataUpdate>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    UpdateDownloadUrl {
        id: String,
        new_url: String,
        referrer_url: Option<String>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    ResetProgressForRestart {
        id: String,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    RecordProgress {
        id: String,
        done: u64,
        total: Option<u64>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    RecordName {
        id: String,
        filename: String,
        title: String,
        total: u64,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    SetSetting {
        key: String,
        value_json: String,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    DeleteSetting {
        key: String,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    InsertRemoteKey {
        row: Box<RemoteKeyRow>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    RevokeRemoteKey {
        id8: String,
        now_ms: i64,
        reply: oneshot::Sender<Result<bool, DbError>>,
    },
    TouchRemoteKey {
        id8: String,
        now_ms: i64,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    InsertSavedRemote {
        row: Box<SavedRemoteRow>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    DeleteSavedRemote {
        id: String,
        reply: oneshot::Sender<Result<bool, DbError>>,
    },
    InsertSigningKey {
        row: Box<SigningKeyRow>,
        reply: oneshot::Sender<Result<bool, DbError>>,
    },
    DeleteSigningKey {
        id: String,
        reply: oneshot::Sender<Result<bool, DbError>>,
    },
    InterruptPostproc {
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    ClaimEnqueueKey {
        key: String,
        url: String,
        download_id: String,
        reply: oneshot::Sender<Result<EnqueueKeyClaim, DbError>>,
    },
    UpdatePostprocResult {
        id: String,
        postproc_status: Option<String>,
        av_verdict: Option<String>,
        vt_summary_json: Option<String>,
        extracted_to: Option<String>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    UpsertHostMaxConns {
        host_port: String,
        learned_max_conns: u8,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    ReconcileStartup {
        hooks: Arc<dyn RecoveryHooks>,
        reply: oneshot::Sender<Result<RecoveryReport, DbError>>,
    },
    AuditPartial {
        download_id: String,
        hooks: Arc<dyn RecoveryHooks>,
        reply: oneshot::Sender<Result<PartialAuditResult, DbError>>,
    },
    BulkInsertSynthetic {
        records: Vec<NewDownloadRecord>,
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    RunFtsIntegrityCheck {
        reply: oneshot::Sender<Result<(), DbError>>,
    },
    Shutdown {
        reply: oneshot::Sender<Result<(), DbError>>,
    },
}

/// Crash-safe SQLite WAL store fronted by a single-writer OS actor thread and
/// a small read-only connection pool (`2–4` connections).
pub struct SqliteStore {
    writer_tx: mpsc::Sender<WriteCmd>,
    writer_join: Mutex<Option<JoinHandle<()>>>,
    readers: Vec<Arc<Mutex<Connection>>>,
    next_reader: AtomicUsize,
    db_path: PathBuf,
    open_report: StoreOpenReport,
}

impl std::fmt::Debug for SqliteStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteStore")
            .field("db_path", &self.db_path)
            .field("readers", &self.readers.len())
            .field("sqlite_version", &self.open_report.sqlite_version)
            .finish_non_exhaustive()
    }
}

impl SqliteStore {
    /// Opens (or creates) the SQLite WAL database, asserts SQLite `>= 3.54.0`
    /// (`RUSTSEC-2026-0459`), runs `PRAGMA quick_check(1)` with quarantine on
    /// corruption, applies forward-only migrations, and spawns the single-writer
    /// actor plus read-only pool.
    pub fn open(config: DbConfig) -> Result<(Self, StoreOpenReport), DbError> {
        assert_safe_sqlite_version()?;

        if let Some(parent) = config.db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| DbError::Backend(e.to_string()))?;
        }

        let quarantined_db_path = open_and_check_integrity(&config.db_path)?;

        let mut writer_conn = Connection::open(&config.db_path)
            .map_err(|e| DbError::Backend(format!("failed to open writer connection: {e}")))?;
        configure_writer_pragmas(&writer_conn, config.synchronous_full)?;
        run_migrations(&mut writer_conn)?;

        let pool_size = config.read_pool_size.clamp(2, 4);
        let mut readers = Vec::with_capacity(pool_size);
        let read_flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        for _ in 0..pool_size {
            let r_conn = Connection::open_with_flags(&config.db_path, read_flags)
                .map_err(|e| DbError::Backend(format!("failed to open reader connection: {e}")))?;
            configure_reader_pragmas(&r_conn)?;
            readers.push(Arc::new(Mutex::new(r_conn)));
        }

        let (writer_tx, writer_rx) = mpsc::channel::<WriteCmd>(256);
        let writer_join = thread::Builder::new()
            .name("downdeck-db-writer".to_owned())
            .spawn(move || writer_actor_loop(writer_conn, writer_rx))
            .map_err(|e| DbError::Backend(format!("failed to spawn db writer thread: {e}")))?;

        let open_report = StoreOpenReport {
            quarantined_db_path,
            sqlite_version: crate::schema::sqlite_version_string().to_owned(),
        };

        let store = Self {
            writer_tx,
            writer_join: Mutex::new(Some(writer_join)),
            readers,
            next_reader: AtomicUsize::new(0),
            db_path: config.db_path,
            open_report: open_report.clone(),
        };
        Ok((store, open_report))
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn open_report(&self) -> &StoreOpenReport {
        &self.open_report
    }

    /// Inserts a new download row (generating a time-sortable UUIDv7 if `id` is `None`).
    pub async fn insert_download(&self, record: NewDownloadRecord) -> Result<String, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::InsertDownload {
                record: Box::new(record),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Updates download lifecycle state and `dirty` flag atomically.
    pub async fn update_state(
        &self,
        id: &str,
        state: DownloadState,
        dirty: bool,
        error_code: Option<ErrorCode>,
        error_message: Option<String>,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::UpdateState {
                id: id.to_owned(),
                state,
                dirty,
                error_code,
                error_message,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Mandatory pre-rename `Verifying -> Finalizing` transition persisting
    /// `computed_blake3` (and optional `computed_sha256`/`final_path`) inside
    /// `BEGIN IMMEDIATE` BEFORE atomic rename runs (`W5` deterministic recovery).
    pub async fn mark_finalizing_full(
        &self,
        download_id: &str,
        computed_blake3: &str,
        computed_sha256: Option<&str>,
        final_path: Option<&str>,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::MarkFinalizing {
                download_id: download_id.to_owned(),
                computed_blake3: computed_blake3.to_owned(),
                computed_sha256: computed_sha256.map(ToOwned::to_owned),
                final_path: final_path.map(ToOwned::to_owned),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Checks whether an existing permanent-history record matches `url` or `blake3_hex`.
    pub async fn find_dedup_match(
        &self,
        url: Option<&str>,
        blake3_hex: Option<&str>,
    ) -> Result<Option<DedupWarning>, DbError> {
        let reader = self.acquire_reader();
        let url_owned = url.map(ToOwned::to_owned);
        let b3_owned = blake3_hex.map(ToOwned::to_owned);

        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;

            if let Some(ref b3) = b3_owned {
                let hit: Option<(String, Option<String>)> = conn
                    .query_row(
                        "SELECT id, final_path FROM downloads
                         WHERE computed_blake3 = ?1 AND state = 'Completed'
                         ORDER BY completed_at DESC LIMIT 1",
                        params![b3],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| DbError::Backend(e.to_string()))?;
                if let Some((existing_id, final_path)) = hit {
                    return Ok(Some(DedupWarning {
                        existing_id,
                        final_path,
                        match_kind: "blake3".to_owned(),
                    }));
                }
            }

            if let Some(ref u) = url_owned {
                let hit: Option<(String, Option<String>)> = conn
                    .query_row(
                        "SELECT id, final_path FROM downloads
                         WHERE original_url = ?1 AND state != 'Cancelled'
                         ORDER BY created_at DESC LIMIT 1",
                        params![u],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| DbError::Backend(e.to_string()))?;
                if let Some((existing_id, final_path)) = hit {
                    return Ok(Some(DedupWarning {
                        existing_id,
                        final_path,
                        match_kind: "url".to_owned(),
                    }));
                }
            }

            Ok(None)
        })
        .await
        .map_err(|e| DbError::Backend(format!("dedup task panicked: {e}")))?
    }

    /// Checks whether a finalized record's file still exists on disk and marks
    /// it `Present` or `Missing` without ever deleting the history row.
    pub async fn refresh_file_presence(&self, id: &str) -> Result<FilePresence, DbError> {
        let detail = self.get_download(id).await?;
        let presence = match detail.summary.final_path.as_deref() {
            Some(p) if Path::new(p).exists() => FilePresence::Present,
            Some(_) => FilePresence::Missing,
            None => FilePresence::NotFinalized,
        };

        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::UpdatePresence {
                id: id.to_owned(),
                presence,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))??;
        Ok(presence)
    }

    /// Re-links a moved file in permanent history (`file_presence = 'Relocated'`),
    /// keeping `history_fts` synchronized via SQLite triggers.
    pub async fn relink_file(&self, id: &str, new_path: &str) -> Result<(), DbError> {
        self.set_file_path(id, new_path, false).await
    }

    /// Records where the daemon has moved the file of a complete download.
    pub async fn record_place(&self, id: &str, new_path: &str) -> Result<(), DbError> {
        self.set_file_path(id, new_path, true).await
    }

    /// Records that the partial file of an unfinished download was moved, together with its folder
    /// under the setting `folder_key`: a row and a setting that name two folders would make the
    /// download begin again.
    pub async fn record_partial_place(
        &self,
        id: &str,
        place: PartialPlace,
        folder_key: &str,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::MovePartial {
                id: id.to_owned(),
                place: Box::new(place),
                folder_key: folder_key.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    async fn set_file_path(&self, id: &str, new_path: &str, moved: bool) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::RelinkFile {
                id: id.to_owned(),
                new_path: new_path.to_owned(),
                moved,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Explicitly deletes a download row from permanent history.
    pub async fn delete_download(&self, id: &str) -> Result<bool, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::DeleteDownload {
                id: id.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Inserts a smart routing rule.
    pub async fn insert_rule(&self, rule: RoutingRuleSpec) -> Result<String, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::InsertRule {
                rule: Box::new(rule),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Updates an existing smart routing rule by ID (fields + priority).
    pub async fn update_rule(&self, id: &str, rule: RoutingRuleSpec) -> Result<bool, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::UpdateRule {
                id: id.to_owned(),
                rule: Box::new(rule),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Deletes a smart routing rule by ID.
    pub async fn delete_rule(&self, id: &str) -> Result<bool, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::DeleteRule {
                id: id.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Persists probe metadata & resolved safe destination paths cleanly.
    pub async fn update_probe_metadata(
        &self,
        id: &str,
        update: ProbeMetadataUpdate,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::UpdateProbeMetadata {
                id: id.to_owned(),
                update: Box::new(update),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Updates `original_url` (and optional `referrer_url`) after Smart Refresh verification.
    /// `referrer_url`: `None` keeps the stored one, `Some("")` removes it.
    pub async fn update_download_url(
        &self,
        id: &str,
        new_url: &str,
        referrer_url: Option<&str>,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::UpdateDownloadUrl {
                id: id.to_owned(),
                new_url: new_url.to_owned(),
                referrer_url: referrer_url.map(ToOwned::to_owned),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Resets segment cursors, block hashes, and validators for `restart_from_zero: true`.
    pub async fn reset_progress_for_restart(&self, id: &str) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::ResetProgressForRestart {
                id: id.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Records how far a download without segments is. A `total` of `None` keeps the known one.
    pub async fn record_progress(
        &self,
        id: &str,
        done: u64,
        total: Option<u64>,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::RecordProgress {
                id: id.to_owned(),
                done,
                total,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Stores the name and the size of a download that started without them.
    pub async fn record_name(
        &self,
        id: &str,
        filename: &str,
        title: &str,
        total: u64,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::RecordName {
                id: id.to_owned(),
                filename: filename.to_owned(),
                title: title.to_owned(),
                total,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Reads `temp_path` and all stored `1 MiB` block chaining values for resume / Smart Refresh.
    pub async fn get_temp_path_and_block_cvs(
        &self,
        id: &str,
    ) -> Result<(Option<String>, Vec<(u64, [u8; 32])>), DbError> {
        let reader = self.acquire_reader();
        let id_owned = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let temp_path: Option<String> = conn
                .query_row(
                    "SELECT temp_path FROM downloads WHERE id = ?1",
                    params![id_owned],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| DbError::Backend(e.to_string()))?
                .ok_or_else(|| DbError::NotFound(id_owned.clone()))?;
            let cvs = crate::recovery::load_block_cvs(&conn, &id_owned)?;
            Ok((temp_path, cvs))
        })
        .await
        .map_err(|e| DbError::Backend(format!("get_temp_path_and_block_cvs panicked: {e}")))?
    }

    /// Returns fast SQLite `GROUP BY` aggregate counts by state and category (`GET /v1/stats`).
    pub async fn get_stats(
        &self,
    ) -> Result<
        (
            std::collections::BTreeMap<String, u64>,
            std::collections::BTreeMap<String, u64>,
        ),
        DbError,
    > {
        let reader = self.acquire_reader();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let mut by_state = std::collections::BTreeMap::new();
            {
                let mut stmt = conn
                    .prepare("SELECT state, COUNT(*) FROM downloads GROUP BY state")
                    .map_err(|e| DbError::Backend(e.to_string()))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                    })
                    .map_err(|e| DbError::Backend(e.to_string()))?;
                for r in rows {
                    let (k, v) = r.map_err(|e| DbError::Backend(e.to_string()))?;
                    by_state.insert(k, u64::try_from(v).unwrap_or(0));
                }
            }
            let mut by_category = std::collections::BTreeMap::new();
            {
                let mut stmt = conn
                    .prepare("SELECT category, COUNT(*) FROM downloads GROUP BY category")
                    .map_err(|e| DbError::Backend(e.to_string()))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                    })
                    .map_err(|e| DbError::Backend(e.to_string()))?;
                for r in rows {
                    let (k, v) = r.map_err(|e| DbError::Backend(e.to_string()))?;
                    by_category.insert(k, u64::try_from(v).unwrap_or(0));
                }
            }
            Ok((by_state, by_category))
        })
        .await
        .map_err(|e| DbError::Backend(format!("get_stats panicked: {e}")))?
    }

    /// Returns IDs of all `Paused` downloads in original enqueue order
    /// (`created_at ASC, rowid_pk ASC`) so `resume_all()` preserves queue order across restarts.
    pub async fn list_paused_ids_in_order(&self, limit: u32) -> Result<Vec<String>, DbError> {
        let reader = self.acquire_reader();
        let lim = i64::from(limit.clamp(1, 500));
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let mut stmt = conn
                .prepare(
                    "SELECT id FROM downloads
                     WHERE state = 'Paused'
                     ORDER BY created_at ASC, rowid_pk ASC
                     LIMIT ?1",
                )
                .map_err(|e| DbError::Backend(e.to_string()))?;
            let rows = stmt
                .query_map(params![lim], |row| row.get::<_, String>(0))
                .map_err(|e| DbError::Backend(e.to_string()))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| DbError::Backend(e.to_string()))?);
            }
            Ok(out)
        })
        .await
        .map_err(|e| DbError::Backend(format!("list_paused_ids_in_order panicked: {e}")))?
    }

    /// IDs of all `Queued` downloads in the order in which they were added.
    pub async fn list_queued_ids_in_order(&self) -> Result<Vec<String>, DbError> {
        let reader = self.acquire_reader();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let mut stmt = conn
                .prepare(
                    "SELECT id FROM downloads WHERE state = 'Queued'
                     ORDER BY created_at ASC, rowid_pk ASC",
                )
                .map_err(|e| DbError::Backend(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| row.get(0))
                .map_err(|e| DbError::Backend(e.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("list_queued_ids_in_order panicked: {e}")))?
    }

    /// The partial files that unfinished downloads other than `except_id` have chosen.
    pub async fn partial_files_in_use(
        &self,
        except_id: &str,
    ) -> Result<Vec<PartialInUse>, DbError> {
        let reader = self.acquire_reader();
        let except_id = except_id.to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            // An HTTP download has chosen its file once its final address is known. The others
            // have no stored partial path: it follows from the folder and the name.
            let mut stmt = conn
                .prepare(
                    "SELECT temp_path, dest_dir, filename,
                            state IN ('Probing','Running','Verifying','Finalizing')
                     FROM downloads
                     WHERE id <> ?1 AND state NOT IN ('Completed','Cancelled')
                       AND (final_url IS NOT NULL OR scheme NOT IN ('http','https'))",
                )
                .map_err(|e| DbError::Backend(e.to_string()))?;
            let rows = stmt
                .query_map(params![except_id], |row| {
                    let stored: Option<String> = row.get(0)?;
                    let folder: String = row.get(1)?;
                    let name: String = row.get(2)?;
                    Ok(PartialInUse {
                        path: stored.map_or_else(
                            || {
                                std::path::Path::new(&folder)
                                    .join(format!("{name}.{}", dm_protocol::PARTIAL_FILE_EXTENSION))
                            },
                            std::path::PathBuf::from,
                        ),
                        active: row.get(3)?,
                    })
                })
                .map_err(|e| DbError::Backend(e.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("partial_files_in_use panicked: {e}")))?
    }

    /// Distinct destination folders of the newest downloads, newest first. Looks at the last
    /// [`RECENT_FOLDER_ROWS`] rows, so the cost does not grow with the history.
    pub async fn recent_folders(&self, limit: usize) -> Result<Vec<String>, DbError> {
        let reader = self.acquire_reader();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let mut stmt = conn
                .prepare("SELECT dest_dir FROM downloads ORDER BY rowid_pk DESC LIMIT ?1")
                .map_err(|e| DbError::Backend(e.to_string()))?;
            let mut rows = stmt
                .query(params![RECENT_FOLDER_ROWS])
                .map_err(|e| DbError::Backend(e.to_string()))?;
            let mut folders: Vec<String> = Vec::new();
            while let Some(row) = rows.next().map_err(|e| DbError::Backend(e.to_string()))? {
                let folder: String = row.get(0).map_err(|e| DbError::Backend(e.to_string()))?;
                if !folder.is_empty() && !folders.contains(&folder) {
                    folders.push(folder);
                    if folders.len() == limit {
                        break;
                    }
                }
            }
            Ok(folders)
        })
        .await
        .map_err(|e| DbError::Backend(format!("recent_folders panicked: {e}")))?
    }

    /// Returns the `downloads.scheme` of row `id` (`None` when the row does not exist).
    pub async fn get_download_scheme(&self, id: &str) -> Result<Option<String>, DbError> {
        let reader = self.acquire_reader();
        let id_owned = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            conn.query_row(
                "SELECT scheme FROM downloads WHERE id = ?1",
                params![id_owned],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("get_download_scheme panicked: {e}")))?
    }

    /// Records one durable segment of a native stream job and refreshes `downloaded_bytes`.
    pub async fn record_stream_segment(
        &self,
        download_id: &str,
        track: u32,
        seq: u32,
        bytes: u64,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::RecordStreamSegment {
                download_id: download_id.to_owned(),
                track,
                seq,
                bytes,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// `(track, segment)` pairs recorded for a native stream job.
    pub async fn stream_segments(&self, download_id: &str) -> Result<Vec<(u32, u32)>, DbError> {
        let reader = self.acquire_reader();
        let id = download_id.to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let mut stmt = conn
                .prepare("SELECT track, seq FROM stream_segments WHERE download_id = ?1")
                .map_err(|e| DbError::Backend(e.to_string()))?;
            let rows = stmt
                .query_map(params![id], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|e| DbError::Backend(e.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("stream_segments panicked: {e}")))?
    }

    /// Forgets the segments of a job, once its staging folder is gone.
    pub async fn clear_stream_segments(&self, download_id: &str) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::ClearStreamSegments {
                download_id: download_id.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Completed and cancelled stream jobs whose staging folder has not been removed yet (a crash
    /// can fall between the two), as `(id, dest_dir)`.
    pub async fn ended_streams_with_staging(&self) -> Result<Vec<(String, String)>, DbError> {
        let reader = self.acquire_reader();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let mut stmt = conn
                .prepare(
                    "SELECT id, dest_dir FROM downloads d WHERE state IN ('Completed', 'Cancelled')
                     AND EXISTS (SELECT 1 FROM stream_segments s WHERE s.download_id = d.id)",
                )
                .map_err(|e| DbError::Backend(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(|e| DbError::Backend(e.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("ended_streams_with_staging panicked: {e}")))?
    }

    /// Reads a JSON-encoded setting value from the `settings` table.
    pub async fn get_setting(&self, key: &str) -> Result<Option<String>, DbError> {
        let reader = self.acquire_reader();
        let key_owned = key.to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            conn.query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![key_owned],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("get_setting panicked: {e}")))?
    }

    /// Upserts a JSON-encoded setting value in the `settings` table.
    pub async fn set_setting(&self, key: &str, value_json: String) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::SetSetting {
                key: key.to_owned(),
                value_json,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Deletes a setting key (no-op when absent).
    pub async fn delete_setting(&self, key: &str) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::DeleteSetting {
                key: key.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Inserts a remote API key row (Argon2id PHC verifier only; `id8` must be unique).
    pub async fn insert_remote_key(&self, row: RemoteKeyRow) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::InsertRemoteKey {
                row: Box::new(row),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Saves a remote daemon. Its API key belongs in the OS credential store, never here.
    pub async fn insert_saved_remote(&self, row: SavedRemoteRow) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::InsertSavedRemote {
                row: Box::new(row),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Removes a saved remote. Returns `false` when the id is unknown.
    pub async fn delete_saved_remote(&self, id: &str) -> Result<bool, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::DeleteSavedRemote {
                id: id.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Lists the saved remotes, oldest first.
    pub async fn list_saved_remotes(&self) -> Result<Vec<SavedRemoteRow>, DbError> {
        let reader = self.acquire_reader();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let mut stmt = conn
                .prepare(
                    "SELECT id, label, url, pin_sha256, created_at
                     FROM saved_remotes ORDER BY created_at, id",
                )
                .map_err(|e| DbError::Backend(e.to_string()))?;
            stmt.query_map([], |row| {
                Ok(SavedRemoteRow {
                    id: row.get(0)?,
                    label: row.get(1)?,
                    url: row.get(2)?,
                    pin_sha256: row.get(3)?,
                    created_at: row.get(4)?,
                })
            })
            .map_err(|e| DbError::Backend(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("list_saved_remotes panicked: {e}")))?
    }

    /// Saves an approved minisign key. Returns `false` when a key with this ID exists already.
    pub async fn insert_signing_key(&self, row: SigningKeyRow) -> Result<bool, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::InsertSigningKey {
                row: Box::new(row),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Removes an approved minisign key. Returns `false` when the ID is unknown.
    pub async fn delete_signing_key(&self, id: &str) -> Result<bool, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::DeleteSigningKey {
                id: id.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Marks the post-download actions that a stopped daemon left unfinished.
    pub async fn interrupt_unfinished_postproc(&self) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::InterruptPostproc { reply: tx })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Lists the approved minisign keys, oldest first.
    pub async fn list_signing_keys(&self) -> Result<Vec<SigningKeyRow>, DbError> {
        let reader = self.acquire_reader();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let mut stmt = conn
                .prepare(
                    "SELECT id, name, public_key, created_at
                     FROM signing_keys ORDER BY created_at, id",
                )
                .map_err(|e| DbError::Backend(e.to_string()))?;
            stmt.query_map([], |row| {
                Ok(SigningKeyRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    public_key: row.get(2)?,
                    created_at: row.get(3)?,
                })
            })
            .map_err(|e| DbError::Backend(e.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("list_signing_keys panicked: {e}")))?
    }

    /// Reserves `key` for a download that is about to be inserted as `download_id`.
    ///
    /// The caller must hold one lock over this call and that insert: a key whose download does not
    /// exist (yet) counts as free.
    pub async fn claim_enqueue_key(
        &self,
        key: &str,
        url: &str,
        download_id: &str,
    ) -> Result<EnqueueKeyClaim, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::ClaimEnqueueKey {
                key: key.to_owned(),
                url: url.to_owned(),
                download_id: download_id.to_owned(),
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Marks a key revoked. Returns `false` when the id is unknown or already revoked.
    pub async fn revoke_remote_key(&self, id8: &str, now_ms: i64) -> Result<bool, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::RevokeRemoteKey {
                id8: id8.to_owned(),
                now_ms,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Records `last_used_at` for a key (callers throttle this to once per minute per key).
    pub async fn touch_remote_key(&self, id8: &str, now_ms: i64) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::TouchRemoteKey {
                id8: id8.to_owned(),
                now_ms,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Fetches one remote key row by `id8` (revoked rows included).
    pub async fn get_remote_key(&self, id8: &str) -> Result<Option<RemoteKeyRow>, DbError> {
        let reader = self.acquire_reader();
        let id = id8.to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            conn.query_row(
                "SELECT id8, label, scope, phc, created_at, last_used_at, revoked_at
                 FROM remote_keys WHERE id8 = ?1",
                params![id],
                map_remote_key_row,
            )
            .optional()
            .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("get_remote_key panicked: {e}")))?
    }

    /// Lists all remote keys (newest first), revoked rows included.
    pub async fn list_remote_keys(&self) -> Result<Vec<RemoteKeyRow>, DbError> {
        let reader = self.acquire_reader();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let mut stmt = conn
                .prepare(
                    "SELECT id8, label, scope, phc, created_at, last_used_at, revoked_at
                     FROM remote_keys ORDER BY created_at DESC, id8",
                )
                .map_err(|e| DbError::Backend(e.to_string()))?;
            let rows = stmt
                .query_map([], map_remote_key_row)
                .map_err(|e| DbError::Backend(e.to_string()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| DbError::Backend(e.to_string()))?;
            Ok(rows)
        })
        .await
        .map_err(|e| DbError::Backend(format!("list_remote_keys panicked: {e}")))?
    }

    /// Number of non-revoked remote keys (the remote listener refuses to start at zero).
    pub async fn count_active_remote_keys(&self) -> Result<u64, DbError> {
        let reader = self.acquire_reader();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            conn.query_row(
                "SELECT COUNT(*) FROM remote_keys WHERE revoked_at IS NULL",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map(|n| u64::try_from(n).unwrap_or(0))
            .map_err(|e| DbError::Backend(e.to_string()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("count_active_remote_keys panicked: {e}")))?
    }

    /// Persists non-secret Phase 4 post-processing results on a download row.
    pub async fn update_postproc_result(
        &self,
        id: &str,
        postproc_status: Option<String>,
        av_verdict: Option<String>,
        vt_summary_json: Option<String>,
        extracted_to: Option<String>,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::UpdatePostprocResult {
                id: id.to_owned(),
                postproc_status,
                av_verdict,
                vt_summary_json,
                extracted_to,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Reads a learned per-host concurrency cap (`host_policies`), if recorded.
    pub async fn get_host_max_conns(&self, host_port: &str) -> Result<Option<u8>, DbError> {
        let reader = self.acquire_reader();
        let host_owned = host_port.to_owned();
        tokio::task::spawn_blocking(move || {
            let conn = reader
                .lock()
                .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
            let val: Option<i64> = conn
                .query_row(
                    "SELECT learned_max_conns FROM host_policies WHERE host_port = ?1",
                    params![host_owned],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| DbError::Backend(e.to_string()))?;
            Ok(val.and_then(|v| u8::try_from(v.clamp(1, 16)).ok()))
        })
        .await
        .map_err(|e| DbError::Backend(format!("get_host_max_conns panicked: {e}")))?
    }

    /// Persists learned per-host concurrency cap (`host_policies`).
    pub async fn upsert_host_max_conns(
        &self,
        host_port: &str,
        learned_max_conns: u8,
    ) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::UpsertHostMaxConns {
                host_port: host_port.to_owned(),
                learned_max_conns,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Runs `W1–W5` startup crash-consistency reconciliation on the writer thread.
    pub async fn reconcile_startup(
        &self,
        hooks: Arc<dyn RecoveryHooks>,
    ) -> Result<RecoveryReport, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::ReconcileStartup { hooks, reply: tx })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Audits a paused download's `.ddpart` for external truncation/corruption (`W6`).
    pub async fn audit_partial(
        &self,
        download_id: &str,
        hooks: Arc<dyn RecoveryHooks>,
    ) -> Result<PartialAuditResult, DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::AuditPartial {
                download_id: download_id.to_owned(),
                hooks,
                reply: tx,
            })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Bulk-inserts rows in a single `BEGIN IMMEDIATE` transaction (used for `50,000`-row
    /// FTS5 scale benchmarks and tests).
    pub async fn bulk_insert(&self, records: Vec<NewDownloadRecord>) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::BulkInsertSynthetic { records, reply: tx })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Runs FTS5's internal `'integrity-check'` command.
    pub async fn fts_integrity_check(&self) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        self.writer_tx
            .send(WriteCmd::RunFtsIntegrityCheck { reply: tx })
            .await
            .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
        rx.await
            .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
    }

    /// Flushes `PRAGMA wal_checkpoint(TRUNCATE)` and terminates the writer actor cleanly.
    pub async fn shutdown(&self) -> Result<(), DbError> {
        let (tx, rx) = oneshot::channel();
        let _ = self.writer_tx.send(WriteCmd::Shutdown { reply: tx }).await;
        let res = rx
            .await
            .map_err(|_| DbError::Backend("db writer dropped shutdown reply".to_owned()))?;
        let join = self.writer_join.lock().ok().and_then(|mut g| g.take());
        if let Some(j) = join {
            let _ = tokio::task::spawn_blocking(move || j.join()).await;
        }
        res
    }

    fn acquire_reader(&self) -> Arc<Mutex<Connection>> {
        let idx = self.next_reader.fetch_add(1, Ordering::Relaxed) % self.readers.len();
        Arc::clone(&self.readers[idx])
    }
}

impl MetadataStore for SqliteStore {
    fn get_download<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<DownloadDetail, DbError>> {
        let reader = self.acquire_reader();
        let id_owned = id.to_owned();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let conn = reader
                    .lock()
                    .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
                query_download_detail(&conn, &id_owned)
            })
            .await
            .map_err(|e| DbError::Backend(format!("get_download panicked: {e}")))?
        })
    }

    fn list_downloads<'a>(
        &'a self,
        filter: &'a ListFilter,
        limit: u32,
        cursor: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<DownloadSummary>, DbError>> {
        let reader = self.acquire_reader();
        let filter = filter.clone();
        let cursor = cursor.map(ToOwned::to_owned);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let conn = reader
                    .lock()
                    .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
                query_list_downloads(&conn, &filter, limit, cursor.as_deref())
            })
            .await
            .map_err(|e| DbError::Backend(format!("list_downloads panicked: {e}")))?
        })
    }

    fn search_history<'a>(
        &'a self,
        query: &'a str,
        presence: Option<FilePresence>,
        limit: u32,
        offset: u32,
    ) -> BoxFuture<'a, Result<SearchResponse, DbError>> {
        let reader = self.acquire_reader();
        let q_owned = query.to_owned();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let conn = reader
                    .lock()
                    .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
                query_search_history(&conn, &q_owned, presence, limit, offset)
            })
            .await
            .map_err(|e| DbError::Backend(format!("search_history panicked: {e}")))?
        })
    }

    fn commit_checkpoint<'a>(
        &'a self,
        download_id: &'a str,
        downloaded_bytes: u64,
        segments: &'a [SegmentCheckpoint],
        block_cvs: &'a [VerifiedBlockCv],
    ) -> BoxFuture<'a, Result<(), DbError>> {
        let dl_id = download_id.to_owned();
        let segs = segments.to_vec();
        let cvs = block_cvs.to_vec();
        Box::pin(async move {
            let (tx, rx) = oneshot::channel();
            self.writer_tx
                .send(WriteCmd::CommitCheckpoint {
                    download_id: dl_id,
                    downloaded_bytes,
                    segments: segs,
                    block_cvs: cvs,
                    reply: tx,
                })
                .await
                .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
            rx.await
                .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
        })
    }

    fn mark_finalizing<'a>(
        &'a self,
        download_id: &'a str,
        computed_blake3: &'a str,
    ) -> BoxFuture<'a, Result<(), DbError>> {
        let dl_id = download_id.to_owned();
        let b3 = computed_blake3.to_owned();
        Box::pin(async move { self.mark_finalizing_full(&dl_id, &b3, None, None).await })
    }

    fn mark_completed<'a>(
        &'a self,
        download_id: &'a str,
        final_path: &'a str,
        total_bytes: u64,
        computed_blake3: &'a str,
    ) -> BoxFuture<'a, Result<(), DbError>> {
        let dl_id = download_id.to_owned();
        let fpath = final_path.to_owned();
        let b3 = computed_blake3.to_owned();
        Box::pin(async move {
            let (tx, rx) = oneshot::channel();
            self.writer_tx
                .send(WriteCmd::MarkCompleted {
                    download_id: dl_id,
                    final_path: fpath,
                    total_bytes,
                    computed_blake3: b3,
                    reply: tx,
                })
                .await
                .map_err(|_| DbError::Backend("db writer channel closed".to_owned()))?;
            rx.await
                .map_err(|_| DbError::Backend("db writer dropped reply".to_owned()))?
        })
    }

    fn list_rules(&self) -> BoxFuture<'_, Result<Vec<RoutingRuleSpec>, DbError>> {
        let reader = self.acquire_reader();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let conn = reader
                    .lock()
                    .map_err(|_| DbError::Backend("reader mutex poisoned".to_owned()))?;
                query_list_rules(&conn)
            })
            .await
            .map_err(|e| DbError::Backend(format!("list_rules panicked: {e}")))?
        })
    }
}

fn open_and_check_integrity(db_path: &Path) -> Result<Option<PathBuf>, DbError> {
    if !db_path.exists() {
        return Ok(None);
    }

    let check_res = Connection::open(db_path).and_then(|conn| {
        let msg: String = conn.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        Ok(msg)
    });

    match check_res {
        Ok(msg) if msg.eq_ignore_ascii_case("ok") => Ok(None),
        Ok(msg) => {
            warn!(db = %db_path.display(), quick_check = %msg, "SQLite DB failed quick_check; quarantining");
            Ok(Some(quarantine_corrupt_db(db_path)?))
        }
        Err(err) => {
            warn!(db = %db_path.display(), error = %err, "SQLite DB unreadable; quarantining");
            Ok(Some(quarantine_corrupt_db(db_path)?))
        }
    }
}

fn quarantine_corrupt_db(db_path: &Path) -> Result<PathBuf, DbError> {
    let ts = now_epoch_ms();
    let quarantined = PathBuf::from(format!("{}.corrupt.{ts}", db_path.display()));
    std::fs::rename(db_path, &quarantined).map_err(|e| DbError::Backend(e.to_string()))?;

    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", db_path.display()));
        if sidecar.exists() {
            let sidecar_dst = PathBuf::from(format!("{}{suffix}", quarantined.display()));
            let _ = std::fs::rename(&sidecar, &sidecar_dst);
        }
    }
    Ok(quarantined)
}

fn writer_actor_loop(mut conn: Connection, mut rx: mpsc::Receiver<WriteCmd>) {
    while let Some(cmd) = rx.blocking_recv() {
        if matches!(cmd, WriteCmd::Shutdown { .. }) {
            if let WriteCmd::Shutdown { reply } = cmd {
                let res = conn
                    .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                    .map_err(|e| DbError::Backend(format!("wal_checkpoint(TRUNCATE) failed: {e}")));
                let _ = reply.send(res);
            }
            break;
        }
        dispatch_write_cmd(&mut conn, cmd);
    }
}

#[allow(clippy::too_many_lines)]
fn dispatch_write_cmd(conn: &mut Connection, cmd: WriteCmd) {
    match cmd {
        WriteCmd::InsertDownload { record, reply } => {
            let _ = reply.send(exec_insert_download(conn, &record));
        }
        WriteCmd::UpdateState {
            id,
            state,
            dirty,
            error_code,
            error_message,
            reply,
        } => {
            let _ = reply.send(exec_update_state(
                conn,
                &id,
                state,
                dirty,
                error_code,
                error_message.as_deref(),
            ));
        }
        WriteCmd::CommitCheckpoint {
            download_id,
            downloaded_bytes,
            segments,
            block_cvs,
            reply,
        } => {
            let _ = reply.send(exec_commit_checkpoint(
                conn,
                &download_id,
                downloaded_bytes,
                &segments,
                &block_cvs,
            ));
        }
        WriteCmd::RecordStreamSegment {
            download_id,
            track,
            seq,
            bytes,
            reply,
        } => {
            let _ = reply.send(exec_record_stream_segment(
                conn,
                &download_id,
                track,
                seq,
                bytes,
            ));
        }
        WriteCmd::ClearStreamSegments { download_id, reply } => {
            let _ = reply.send(
                conn.execute(
                    "DELETE FROM stream_segments WHERE download_id = ?1",
                    params![download_id],
                )
                .map(|_| ())
                .map_err(|e| DbError::Backend(e.to_string())),
            );
        }
        WriteCmd::MarkFinalizing {
            download_id,
            computed_blake3,
            computed_sha256,
            final_path,
            reply,
        } => {
            let _ = reply.send(exec_mark_finalizing(
                conn,
                &download_id,
                &computed_blake3,
                computed_sha256.as_deref(),
                final_path.as_deref(),
            ));
        }
        WriteCmd::MarkCompleted {
            download_id,
            final_path,
            total_bytes,
            computed_blake3,
            reply,
        } => {
            let _ = reply.send(exec_mark_completed(
                conn,
                &download_id,
                &final_path,
                total_bytes,
                &computed_blake3,
            ));
        }
        WriteCmd::UpdatePresence {
            id,
            presence,
            reply,
        } => {
            let _ = reply.send(exec_update_presence(conn, &id, presence));
        }
        WriteCmd::MovePartial {
            id,
            place,
            folder_key,
            reply,
        } => {
            let _ = reply.send(exec_move_partial(conn, &id, &place, &folder_key));
        }
        WriteCmd::RelinkFile {
            id,
            new_path,
            moved,
            reply,
        } => {
            let _ = reply.send(exec_relink_file(conn, &id, &new_path, moved));
        }
        WriteCmd::DeleteDownload { id, reply } => {
            let _ = reply.send(exec_delete_download(conn, &id));
        }
        WriteCmd::InsertRule { rule, reply } => {
            let _ = reply.send(exec_insert_rule(conn, &rule));
        }
        WriteCmd::UpdateRule { id, rule, reply } => {
            let _ = reply.send(exec_update_rule(conn, &id, &rule));
        }
        WriteCmd::DeleteRule { id, reply } => {
            let _ = reply.send(exec_delete_rule(conn, &id));
        }
        WriteCmd::UpdateProbeMetadata { id, update, reply } => {
            let _ = reply.send(exec_update_probe_metadata(conn, &id, &update));
        }
        WriteCmd::UpdateDownloadUrl {
            id,
            new_url,
            referrer_url,
            reply,
        } => {
            let _ = reply.send(exec_update_download_url(
                conn,
                &id,
                &new_url,
                referrer_url.as_deref(),
            ));
        }
        WriteCmd::ResetProgressForRestart { id, reply } => {
            let _ = reply.send(exec_reset_progress_for_restart(conn, &id));
        }
        WriteCmd::RecordProgress {
            id,
            done,
            total,
            reply,
        } => {
            let _ = reply.send(exec_record_progress(conn, &id, done, total));
        }
        WriteCmd::RecordName {
            id,
            filename,
            title,
            total,
            reply,
        } => {
            let _ = reply.send(exec_record_name(conn, &id, &filename, &title, total));
        }
        WriteCmd::SetSetting {
            key,
            value_json,
            reply,
        } => {
            let _ = reply.send(exec_set_setting(conn, &key, &value_json));
        }
        WriteCmd::DeleteSetting { key, reply } => {
            let _ = reply.send(exec_delete_setting(conn, &key));
        }
        WriteCmd::InsertRemoteKey { row, reply } => {
            let _ = reply.send(exec_insert_remote_key(conn, &row));
        }
        WriteCmd::RevokeRemoteKey { id8, now_ms, reply } => {
            let _ = reply.send(exec_revoke_remote_key(conn, &id8, now_ms));
        }
        WriteCmd::TouchRemoteKey { id8, now_ms, reply } => {
            let _ = reply.send(exec_touch_remote_key(conn, &id8, now_ms));
        }
        WriteCmd::InsertSavedRemote { row, reply } => {
            let _ = reply.send(exec_insert_saved_remote(conn, &row));
        }
        WriteCmd::DeleteSavedRemote { id, reply } => {
            let _ = reply.send(exec_delete_saved_remote(conn, &id));
        }
        WriteCmd::InsertSigningKey { row, reply } => {
            let _ = reply.send(exec_insert_signing_key(conn, &row));
        }
        WriteCmd::DeleteSigningKey { id, reply } => {
            let _ = reply.send(exec_delete_signing_key(conn, &id));
        }
        WriteCmd::InterruptPostproc { reply } => {
            let _ = reply.send(exec_interrupt_postproc(conn));
        }
        WriteCmd::ClaimEnqueueKey {
            key,
            url,
            download_id,
            reply,
        } => {
            let _ = reply.send(exec_claim_enqueue_key(conn, &key, &url, &download_id));
        }
        WriteCmd::UpdatePostprocResult {
            id,
            postproc_status,
            av_verdict,
            vt_summary_json,
            extracted_to,
            reply,
        } => {
            let _ = reply.send(exec_update_postproc_result(
                conn,
                &id,
                postproc_status.as_deref(),
                av_verdict.as_deref(),
                vt_summary_json.as_deref(),
                extracted_to.as_deref(),
            ));
        }
        WriteCmd::UpsertHostMaxConns {
            host_port,
            learned_max_conns,
            reply,
        } => {
            let _ = reply.send(exec_upsert_host_max_conns(
                conn,
                &host_port,
                learned_max_conns,
            ));
        }
        WriteCmd::ReconcileStartup { hooks, reply } => {
            let _ = reply.send(reconcile_on_startup(conn, hooks.as_ref()));
        }
        WriteCmd::AuditPartial {
            download_id,
            hooks,
            reply,
        } => {
            let _ = reply.send(audit_partial_file(conn, &download_id, hooks.as_ref()));
        }
        WriteCmd::BulkInsertSynthetic { records, reply } => {
            let _ = reply.send(exec_bulk_insert(conn, &records));
        }
        WriteCmd::RunFtsIntegrityCheck { reply } => {
            let res = conn
                .execute(
                    "INSERT INTO history_fts(history_fts) VALUES('integrity-check')",
                    [],
                )
                .map(|_| ())
                .map_err(|e| DbError::Corrupted(format!("FTS5 integrity check failed: {e}")));
            let _ = reply.send(res);
        }
        WriteCmd::Shutdown { .. } => {}
    }
}

fn insert_download_in_tx(
    conn: &Connection,
    record: &NewDownloadRecord,
    now: i64,
) -> Result<String, DbError> {
    let id = record
        .id
        .clone()
        .unwrap_or_else(|| Uuid::now_v7().to_string());
    let tags_json = serde_json::to_string(&record.tags).unwrap_or_else(|_| "[]".to_owned());
    let (algo, expected_hex) = match &record.expected_checksum {
        Some(spec) => (
            Some(checksum_algo_to_str(spec.algo)),
            Some(spec.hex.as_str()),
        ),
        None => (None, None),
    };
    let total_i64 = record.total_bytes.and_then(|v| i64::try_from(v).ok());

    conn.execute(
        "INSERT INTO downloads (
            id, state, scheme, original_url, referrer_url, source_title,
            filename, dest_dir, final_path, temp_path, total_bytes,
            priority_mode, checksum_algo, expected_checksum, category,
            tags_json, notes, created_at, updated_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?18)",
        params![
            id,
            download_state_to_str(record.state),
            record.scheme,
            record.original_url,
            record.referrer_url,
            record.source_title,
            record.filename,
            record.dest_dir,
            record.final_path,
            record.temp_path,
            total_i64,
            priority_mode_to_str(record.priority_mode),
            algo,
            expected_hex,
            record.category,
            tags_json,
            record.notes,
            now
        ],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;

    Ok(id)
}

fn exec_insert_download(
    conn: &mut Connection,
    record: &NewDownloadRecord,
) -> Result<String, DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let id = insert_download_in_tx(&tx, record, now_epoch_ms())?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))?;
    Ok(id)
}

fn exec_bulk_insert(conn: &mut Connection, records: &[NewDownloadRecord]) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let now = now_epoch_ms();
    for rec in records {
        let _ = insert_download_in_tx(&tx, rec, now)?;
    }
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_update_state(
    conn: &mut Connection,
    id: &str,
    state: DownloadState,
    dirty: bool,
    error_code: Option<ErrorCode>,
    error_message: Option<&str>,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let code_str = error_code.map(error_code_to_str);
    let changed = tx
        .execute(
            "UPDATE downloads
             SET state = ?2, dirty = ?3, error_code = ?4, error_message = ?5, updated_at = ?6
             WHERE id = ?1",
            params![
                id,
                download_state_to_str(state),
                i64::from(dirty),
                code_str,
                error_message,
                now_epoch_ms()
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(id.to_owned()));
    }
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_commit_checkpoint(
    conn: &mut Connection,
    download_id: &str,
    downloaded_bytes: u64,
    segments: &[SegmentCheckpoint],
    block_cvs: &[VerifiedBlockCv],
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let now = now_epoch_ms();

    for seg in segments {
        let seg_state = if seg.done { "Done" } else { "Active" };
        tx.execute(
            "INSERT INTO segments (download_id, segment_id, start_offset, end_offset, verified_cursor, state, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(download_id, segment_id) DO UPDATE SET
                 start_offset = excluded.start_offset,
                 end_offset = excluded.end_offset,
                 verified_cursor = excluded.verified_cursor,
                 state = excluded.state,
                 updated_at = excluded.updated_at",
            params![
                download_id,
                i64::from(seg.segment_id),
                i64::try_from(seg.start_offset).unwrap_or(i64::MAX),
                i64::try_from(seg.end_offset).unwrap_or(i64::MAX),
                i64::try_from(seg.verified_cursor).unwrap_or(i64::MAX),
                seg_state,
                now
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    }

    for cv in block_cvs {
        tx.execute(
            "INSERT INTO download_block_hashes (download_id, block_index, blake3_cv)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(download_id, block_index) DO UPDATE SET
                 blake3_cv = excluded.blake3_cv",
            params![
                download_id,
                i64::try_from(cv.block_index).unwrap_or(i64::MAX),
                cv.chaining_value.as_slice()
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    }

    let changed = tx
        .execute(
            "UPDATE downloads SET downloaded_bytes = ?2, dirty = 1, updated_at = ?3 WHERE id = ?1",
            params![
                download_id,
                i64::try_from(downloaded_bytes).unwrap_or(i64::MAX),
                now
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(download_id.to_owned()));
    }

    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_record_stream_segment(
    conn: &mut Connection,
    download_id: &str,
    track: u32,
    seq: u32,
    bytes: u64,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    // The total is kept by difference: a job may have 20,000 segments per track.
    let known: i64 = tx
        .query_row(
            "SELECT bytes FROM stream_segments WHERE download_id = ?1 AND track = ?2 AND seq = ?3",
            params![download_id, track, seq],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| DbError::Backend(e.to_string()))?
        .unwrap_or(0);
    let bytes = i64::try_from(bytes).unwrap_or(i64::MAX);
    tx.execute(
        "INSERT OR REPLACE INTO stream_segments (download_id, track, seq, bytes)
         VALUES (?1, ?2, ?3, ?4)",
        params![download_id, track, seq, bytes],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.execute(
        "UPDATE downloads
         SET downloaded_bytes = downloaded_bytes + ?2, updated_at = ?3
         WHERE id = ?1",
        params![download_id, bytes.saturating_sub(known), now_epoch_ms()],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_mark_finalizing(
    conn: &mut Connection,
    download_id: &str,
    computed_blake3: &str,
    computed_sha256: Option<&str>,
    final_path: Option<&str>,
) -> Result<(), DbError> {
    if computed_blake3.is_empty() {
        return Err(DbError::Corrupted(
            "mark_finalizing requires non-empty computed_blake3 (W5 invariant)".to_owned(),
        ));
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let changed = tx
        .execute(
            "UPDATE downloads
             SET state = 'Finalizing',
                 computed_blake3 = ?2,
                 computed_sha256 = COALESCE(?3, computed_sha256),
                 final_path = COALESCE(?4, final_path),
                 dirty = 1,
                 updated_at = ?5
             WHERE id = ?1",
            params![
                download_id,
                computed_blake3,
                computed_sha256,
                final_path,
                now_epoch_ms()
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(download_id.to_owned()));
    }
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_mark_completed(
    conn: &mut Connection,
    download_id: &str,
    final_path: &str,
    total_bytes: u64,
    computed_blake3: &str,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let now = now_epoch_ms();
    let total_i64 = i64::try_from(total_bytes).unwrap_or(i64::MAX);

    let changed = tx
        .execute(
            "UPDATE downloads
             SET state = 'Completed',
                 final_path = ?2,
                 total_bytes = ?3,
                 downloaded_bytes = ?3,
                 computed_blake3 = ?4,
                 file_presence = 'Present',
                 dirty = 0,
                 error_code = NULL,
                 error_message = NULL,
                 completed_at = ?5,
                 updated_at = ?5
             WHERE id = ?1",
            params![download_id, final_path, total_i64, computed_blake3, now],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(download_id.to_owned()));
    }

    tx.execute(
        "DELETE FROM segments WHERE download_id = ?1",
        params![download_id],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.execute(
        "DELETE FROM download_block_hashes WHERE download_id = ?1 AND block_index > 0",
        params![download_id],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))?;

    let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
    Ok(())
}

fn exec_update_presence(
    conn: &mut Connection,
    id: &str,
    presence: FilePresence,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let changed = tx
        .execute(
            "UPDATE downloads SET file_presence = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, file_presence_to_str(presence), now_epoch_ms()],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(id.to_owned()));
    }
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_move_partial(
    conn: &mut Connection,
    id: &str,
    place: &PartialPlace,
    folder_key: &str,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let changed = tx
        .execute(
            "UPDATE downloads
             SET dest_dir = ?2, filename = ?3, final_path = ?4, temp_path = ?5, updated_at = ?6
             WHERE id = ?1",
            params![
                id,
                place.dest_dir,
                place.filename,
                place.final_path,
                place.temp_path,
                now_epoch_ms()
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(id.to_owned()));
    }
    put_setting(&tx, folder_key, &place.dest_dir)?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_relink_file(
    conn: &mut Connection,
    id: &str,
    new_path: &str,
    moved: bool,
) -> Result<(), DbError> {
    let path = Path::new(new_path);
    let place = moved
        .then(|| path.parent().zip(path.file_name()))
        .flatten()
        .map(|(dir, name)| (dir.to_string_lossy(), name.to_string_lossy()));
    let (dir, name) = place.unzip();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let changed = tx
        .execute(
            "UPDATE downloads
             SET final_path = ?2, updated_at = ?3,
                 file_presence = CASE WHEN ?4 IS NULL THEN 'Relocated' ELSE 'Present' END,
                 dest_dir = COALESCE(?4, dest_dir), filename = COALESCE(?5, filename)
             WHERE id = ?1",
            params![id, new_path, now_epoch_ms(), dir, name],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(id.to_owned()));
    }
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_delete_download(conn: &mut Connection, id: &str) -> Result<bool, DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let deleted = tx
        .execute("DELETE FROM downloads WHERE id = ?1", params![id])
        .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.execute(
        "DELETE FROM enqueue_keys WHERE download_id = ?1",
        params![id],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))?;
    Ok(deleted > 0)
}

fn exec_insert_rule(conn: &mut Connection, rule: &RoutingRuleSpec) -> Result<String, DbError> {
    let id = rule
        .id
        .clone()
        .unwrap_or_else(|| Uuid::now_v7().to_string());
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.execute(
        "INSERT INTO routing_rules (
            id, priority, enabled, name, match_domain_glob, match_mime_glob,
            match_ext_glob, match_url_regex, min_size_bytes, max_size_bytes,
            target_dir, filename_template, category, priority_mode, created_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            id,
            rule.priority,
            i64::from(rule.enabled),
            rule.name,
            rule.match_domain_glob,
            rule.match_mime_glob,
            rule.match_ext_glob,
            rule.match_url_regex,
            rule.min_size_bytes.and_then(|v| i64::try_from(v).ok()),
            rule.max_size_bytes.and_then(|v| i64::try_from(v).ok()),
            rule.target_dir,
            rule.filename_template,
            rule.category,
            priority_mode_to_str(rule.priority_mode),
            now_epoch_ms()
        ],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))?;
    Ok(id)
}

fn exec_update_rule(
    conn: &mut Connection,
    id: &str,
    rule: &RoutingRuleSpec,
) -> Result<bool, DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let changed = tx
        .execute(
            "UPDATE routing_rules
             SET priority = ?2, enabled = ?3, name = ?4, match_domain_glob = ?5,
                 match_mime_glob = ?6, match_ext_glob = ?7, match_url_regex = ?8,
                 min_size_bytes = ?9, max_size_bytes = ?10, target_dir = ?11,
                 filename_template = ?12, category = ?13, priority_mode = ?14
             WHERE id = ?1",
            params![
                id,
                rule.priority,
                i64::from(rule.enabled),
                rule.name,
                rule.match_domain_glob,
                rule.match_mime_glob,
                rule.match_ext_glob,
                rule.match_url_regex,
                rule.min_size_bytes.and_then(|v| i64::try_from(v).ok()),
                rule.max_size_bytes.and_then(|v| i64::try_from(v).ok()),
                rule.target_dir,
                rule.filename_template,
                rule.category,
                priority_mode_to_str(rule.priority_mode),
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))?;
    Ok(changed > 0)
}

fn exec_delete_rule(conn: &mut Connection, id: &str) -> Result<bool, DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let deleted = tx
        .execute("DELETE FROM routing_rules WHERE id = ?1", params![id])
        .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))?;
    Ok(deleted > 0)
}

fn exec_update_probe_metadata(
    conn: &mut Connection,
    id: &str,
    u: &ProbeMetadataUpdate,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let total_i64 = u.total_bytes.and_then(|v| i64::try_from(v).ok());
    let changed = tx
        .execute(
            "UPDATE downloads
             SET final_url = ?2, filename = ?3, dest_dir = ?4, final_path = ?5,
                 temp_path = ?6, total_bytes = ?7, accept_ranges = ?8, etag = ?9,
                 last_modified = ?10, content_type = ?11, category = ?12,
                 priority_mode = ?13, updated_at = ?14
             WHERE id = ?1",
            params![
                id,
                u.final_url,
                u.filename,
                u.dest_dir,
                u.final_path,
                u.temp_path,
                total_i64,
                i64::from(u.accept_ranges),
                u.etag,
                u.last_modified,
                u.content_type,
                u.category,
                priority_mode_to_str(u.priority_mode),
                now_epoch_ms()
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(id.to_owned()));
    }
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_update_download_url(
    conn: &mut Connection,
    id: &str,
    new_url: &str,
    referrer_url: Option<&str>,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let changed = tx
        .execute(
            "UPDATE downloads
             SET original_url = ?2, final_url = ?2,
                 referrer_url = NULLIF(COALESCE(?3, referrer_url), ''),
                 error_code = NULL, error_message = NULL, updated_at = ?4
             WHERE id = ?1",
            params![id, new_url, referrer_url, now_epoch_ms()],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(id.to_owned()));
    }
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_reset_progress_for_restart(conn: &mut Connection, id: &str) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let changed = tx
        .execute(
            "UPDATE downloads
             SET downloaded_bytes = 0, etag = NULL, last_modified = NULL,
                 error_code = NULL, error_message = NULL, dirty = 0, updated_at = ?2
             WHERE id = ?1",
            params![id, now_epoch_ms()],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(id.to_owned()));
    }
    tx.execute("DELETE FROM segments WHERE download_id = ?1", params![id])
        .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.execute(
        "DELETE FROM stream_segments WHERE download_id = ?1",
        params![id],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.execute(
        "DELETE FROM download_block_hashes WHERE download_id = ?1",
        params![id],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_record_progress(
    conn: &Connection,
    id: &str,
    done: u64,
    total: Option<u64>,
) -> Result<(), DbError> {
    conn.execute(
        "UPDATE downloads
         SET downloaded_bytes = ?2, total_bytes = COALESCE(?3, total_bytes), updated_at = ?4
         WHERE id = ?1",
        params![
            id,
            i64::try_from(done).unwrap_or(i64::MAX),
            total.and_then(|v| i64::try_from(v).ok()),
            now_epoch_ms()
        ],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    Ok(())
}

fn exec_record_name(
    conn: &Connection,
    id: &str,
    filename: &str,
    title: &str,
    total: u64,
) -> Result<(), DbError> {
    let changed = conn
        .execute(
            "UPDATE downloads
             SET filename = ?2, source_title = ?3, total_bytes = ?4, updated_at = ?5
             WHERE id = ?1",
            params![
                id,
                filename,
                title,
                i64::try_from(total).unwrap_or(i64::MAX),
                now_epoch_ms()
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    if changed == 0 {
        return Err(DbError::NotFound(id.to_owned()));
    }
    Ok(())
}

/// One stored remote API key (Argon2id PHC verifier only; timestamps are epoch milliseconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteKeyRow {
    pub id8: String,
    pub label: String,
    pub scope: String,
    pub phc: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

/// One saved remote daemon. It holds no credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRemoteRow {
    pub id: String,
    pub label: String,
    pub url: String,
    pub pin_sha256: Option<String>,
    pub created_at: i64,
}

/// One minisign public key that the user has approved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningKeyRow {
    pub id: String,
    pub name: String,
    pub public_key: String,
    pub created_at: i64,
}

/// Result of [`SqliteStore::claim_enqueue_key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnqueueKeyClaim {
    /// The key now belongs to the new download.
    Claimed,
    /// This download was already created with the same key and URL.
    Existing(String),
    /// The key belongs to a download with another URL.
    Conflict,
}

fn exec_insert_saved_remote(conn: &mut Connection, row: &SavedRemoteRow) -> Result<(), DbError> {
    conn.execute(
        "INSERT INTO saved_remotes (id, label, url, pin_sha256, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![row.id, row.label, row.url, row.pin_sha256, row.created_at],
    )
    .map(|_| ())
    .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_delete_saved_remote(conn: &mut Connection, id: &str) -> Result<bool, DbError> {
    conn.execute("DELETE FROM saved_remotes WHERE id = ?1", params![id])
        .map(|n| n > 0)
        .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_insert_signing_key(conn: &mut Connection, row: &SigningKeyRow) -> Result<bool, DbError> {
    conn.execute(
        "INSERT INTO signing_keys (id, name, public_key, created_at)
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT(id) DO NOTHING",
        params![row.id, row.name, row.public_key, row.created_at],
    )
    .map(|n| n > 0)
    .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_delete_signing_key(conn: &mut Connection, id: &str) -> Result<bool, DbError> {
    conn.execute("DELETE FROM signing_keys WHERE id = ?1", params![id])
        .map(|n| n > 0)
        .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_interrupt_postproc(conn: &mut Connection) -> Result<(), DbError> {
    conn.execute(
        "UPDATE downloads SET postproc_status = 'interrupted' WHERE postproc_status = 'running'",
        [],
    )
    .map(|_| ())
    .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_claim_enqueue_key(
    conn: &mut Connection,
    key: &str,
    url: &str,
    download_id: &str,
) -> Result<EnqueueKeyClaim, DbError> {
    let backend = |e: rusqlite::Error| DbError::Backend(e.to_string());
    let url_sha256 = sha256_hex(url.as_bytes());
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(backend)?;
    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT k.download_id, k.url_sha256 FROM enqueue_keys k
             JOIN downloads d ON d.id = k.download_id
             WHERE k.idempotency_key = ?1",
            params![key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(backend)?;
    if let Some((id, stored)) = existing {
        return Ok(if stored == url_sha256 {
            EnqueueKeyClaim::Existing(id)
        } else {
            EnqueueKeyClaim::Conflict
        });
    }
    tx.execute(
        "INSERT INTO enqueue_keys (idempotency_key, download_id, url_sha256, created_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(idempotency_key) DO UPDATE SET
             download_id = excluded.download_id,
             url_sha256  = excluded.url_sha256,
             created_at  = excluded.created_at",
        params![key, download_id, url_sha256, now_epoch_ms()],
    )
    .map_err(backend)?;
    tx.commit().map_err(backend)?;
    Ok(EnqueueKeyClaim::Claimed)
}

fn map_remote_key_row(row: &Row<'_>) -> rusqlite::Result<RemoteKeyRow> {
    Ok(RemoteKeyRow {
        id8: row.get(0)?,
        label: row.get(1)?,
        scope: row.get(2)?,
        phc: row.get(3)?,
        created_at: row.get(4)?,
        last_used_at: row.get(5)?,
        revoked_at: row.get(6)?,
    })
}

fn exec_delete_setting(conn: &mut Connection, key: &str) -> Result<(), DbError> {
    conn.execute("DELETE FROM settings WHERE key = ?1", params![key])
        .map(|_| ())
        .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_insert_remote_key(conn: &mut Connection, row: &RemoteKeyRow) -> Result<(), DbError> {
    conn.execute(
        "INSERT INTO remote_keys (id8, label, scope, phc, created_at, last_used_at, revoked_at)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL)",
        params![row.id8, row.label, row.scope, row.phc, row.created_at],
    )
    .map(|_| ())
    .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_revoke_remote_key(conn: &mut Connection, id8: &str, now_ms: i64) -> Result<bool, DbError> {
    conn.execute(
        "UPDATE remote_keys SET revoked_at = ?2 WHERE id8 = ?1 AND revoked_at IS NULL",
        params![id8, now_ms],
    )
    .map(|n| n > 0)
    .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_touch_remote_key(conn: &mut Connection, id8: &str, now_ms: i64) -> Result<(), DbError> {
    conn.execute(
        "UPDATE remote_keys SET last_used_at = ?2 WHERE id8 = ?1",
        params![id8, now_ms],
    )
    .map(|_| ())
    .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_set_setting(conn: &mut Connection, key: &str, value_json: &str) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    put_setting(&tx, key, value_json)?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn put_setting(conn: &Connection, key: &str, value_json: &str) -> Result<(), DbError> {
    conn.execute(
        "INSERT INTO settings (key, value_json, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET
             value_json = excluded.value_json,
             updated_at = excluded.updated_at",
        params![key, value_json, now_epoch_ms()],
    )
    .map(|_| ())
    .map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_update_postproc_result(
    conn: &mut Connection,
    id: &str,
    postproc_status: Option<&str>,
    av_verdict: Option<&str>,
    vt_summary_json: Option<&str>,
    extracted_to: Option<&str>,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.execute(
        "UPDATE downloads
         SET postproc_status = COALESCE(?2, postproc_status),
             av_verdict      = COALESCE(?3, av_verdict),
             vt_summary_json = COALESCE(?4, vt_summary_json),
             extracted_to    = COALESCE(?5, extracted_to),
             updated_at      = ?6
         WHERE id = ?1",
        params![
            id,
            postproc_status,
            av_verdict,
            vt_summary_json,
            extracted_to,
            now_epoch_ms()
        ],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn exec_upsert_host_max_conns(
    conn: &mut Connection,
    host_port: &str,
    learned_max_conns: u8,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.execute(
        "INSERT INTO host_policies (host_port, learned_max_conns, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(host_port) DO UPDATE SET
             learned_max_conns = excluded.learned_max_conns,
             updated_at = excluded.updated_at",
        params![host_port, i64::from(learned_max_conns), now_epoch_ms()],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn query_segments(conn: &Connection, id: &str) -> Result<Vec<SegmentView>, DbError> {
    let mut seg_stmt = conn
        .prepare(
            "SELECT segment_id, start_offset, end_offset, verified_cursor, state
             FROM segments WHERE download_id = ?1 ORDER BY segment_id ASC",
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let seg_rows = seg_stmt
        .query_map(params![id], |row| {
            let seg_state_str: String = row.get(4)?;
            Ok(SegmentView {
                segment_id: u32::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
                start_offset: u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                end_offset: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                verified_cursor: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                state: match seg_state_str.as_str() {
                    "Active" => SegmentState::Active,
                    "Done" => SegmentState::Done,
                    _ => SegmentState::Pending,
                },
                speed_bps: 0,
            })
        })
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let mut segments = Vec::new();
    for s in seg_rows {
        segments.push(s.map_err(|e| DbError::Backend(e.to_string()))?);
    }
    Ok(segments)
}

fn query_download_detail(conn: &Connection, id: &str) -> Result<DownloadDetail, DbError> {
    let (
        summary,
        final_url,
        referrer_url,
        source_title,
        accept_ranges,
        etag,
        last_modified,
        content_type,
        checksum_algo,
        expected_checksum,
        computed_sha256,
        tags_json,
        notes,
        error_message,
        postproc_status,
    ) = conn
        .query_row(
            "SELECT id, state, original_url, filename, dest_dir, final_path, total_bytes,
                    downloaded_bytes, category, priority_mode, file_presence, computed_blake3,
                    error_code, created_at, updated_at, completed_at,
                    final_url, referrer_url, source_title, accept_ranges, etag, last_modified,
                    content_type, checksum_algo, expected_checksum, computed_sha256,
                    tags_json, notes, error_message, postproc_status
             FROM downloads WHERE id = ?1",
            params![id],
            |row| {
                let summary = map_download_summary(row)?;
                Ok((
                    summary,
                    row.get::<_, Option<String>>(16)?,
                    row.get::<_, Option<String>>(17)?,
                    row.get::<_, Option<String>>(18)?,
                    row.get::<_, i64>(19)? != 0,
                    row.get::<_, Option<String>>(20)?,
                    row.get::<_, Option<String>>(21)?,
                    row.get::<_, Option<String>>(22)?,
                    row.get::<_, Option<String>>(23)?,
                    row.get::<_, Option<String>>(24)?,
                    row.get::<_, Option<String>>(25)?,
                    row.get::<_, String>(26)?,
                    row.get::<_, String>(27)?,
                    row.get::<_, Option<String>>(28)?,
                    row.get::<_, Option<String>>(29)?,
                ))
            },
        )
        .optional()
        .map_err(|e| DbError::Backend(e.to_string()))?
        .ok_or_else(|| DbError::NotFound(id.to_owned()))?;

    let segments = query_segments(conn, id)?;

    let expected = match (checksum_algo.as_deref(), expected_checksum) {
        (Some(a), Some(hex)) => str_to_checksum_algo(a).map(|algo| ChecksumSpec { algo, hex }),
        _ => None,
    };
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();

    Ok(DownloadDetail {
        summary,
        final_url,
        referrer_url,
        source_title,
        accept_ranges,
        etag,
        last_modified,
        content_type,
        expected_checksum: expected,
        computed_sha256,
        tags,
        notes,
        error_message,
        protocol: None,
        motw_mechanism: None,
        handoff: None,
        postproc_status,
        postproc_message: None,
        signature: None,
        request_header_names: Vec::new(),
        segments,
    })
}

/// The columns that [`map_download_summary`] reads, in its order.
const SUMMARY_COLUMNS: &str =
    "id, state, original_url, filename, dest_dir, final_path, total_bytes, downloaded_bytes,
     category, priority_mode, file_presence, computed_blake3, error_code, created_at, updated_at,
     completed_at, error_message";

/// The conditions of a list query. Only `?` stands in the SQL text, never a value.
#[derive(Default)]
struct Conditions {
    sql: Vec<String>,
    values: Vec<Value>,
}

impl Conditions {
    fn add(&mut self, sql: impl Into<String>, values: impl IntoIterator<Item = Value>) {
        self.sql.push(sql.into());
        self.values.extend(values);
    }

    fn of(filter: &ListFilter) -> Self {
        let mut found = Self::default();
        if !filter.states.is_empty() {
            let places = vec!["?"; filter.states.len()].join(", ");
            let names = filter.states.iter().map(|s| download_state_to_str(*s));
            found.add(
                format!("state IN ({places})"),
                names.map(|name| Value::from(name.to_owned())),
            );
        }
        if let Some(category) = &filter.category {
            found.add("category = ?", [Value::from(category.clone())]);
        }
        if let Some(bytes) = filter.min_bytes {
            // `NULL >= n` is not true, so an unknown size does not match.
            let bytes = i64::try_from(bytes).unwrap_or(i64::MAX);
            found.add("total_bytes >= ?", [Value::from(bytes)]);
        }
        if let Some(since) = filter.created_after_ms {
            found.add("created_at >= ?", [Value::from(since)]);
        }
        found
    }

    fn where_clause(&self) -> String {
        if self.sql.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", self.sql.join(" AND "))
        }
    }
}

fn query_list_downloads(
    conn: &Connection,
    filter: &ListFilter,
    limit: u32,
    cursor: Option<&str>,
) -> Result<Vec<DownloadSummary>, DbError> {
    let backend = |e: rusqlite::Error| DbError::Backend(e.to_string());
    let mut wanted = Conditions::of(filter);
    let after: Option<(i64, i64)> = match cursor {
        Some(cursor_id) => conn
            .query_row(
                "SELECT created_at, rowid_pk FROM downloads WHERE id = ?1",
                params![cursor_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(backend)?,
        None => None,
    };
    if let Some((created_at, rowid)) = after {
        wanted.add(
            "(created_at < ? OR (created_at = ? AND rowid_pk < ?))",
            [created_at, created_at, rowid].map(Value::from),
        );
    }
    let sql = format!(
        "SELECT {SUMMARY_COLUMNS} FROM downloads {} ORDER BY created_at DESC, rowid_pk DESC LIMIT ?",
        wanted.where_clause()
    );
    wanted
        .values
        .push(Value::from(i64::from(limit.clamp(1, 500))));
    let mut stmt = conn.prepare(&sql).map_err(backend)?;
    stmt.query_map(params_from_iter(wanted.values), map_download_summary)
        .map_err(backend)?
        .collect::<Result<_, _>>()
        .map_err(backend)
}

fn query_search_history(
    conn: &Connection,
    raw_query: &str,
    presence: Option<FilePresence>,
    limit: u32,
    offset: u32,
) -> Result<SearchResponse, DbError> {
    let started = Instant::now();
    let lim = i64::from(limit.clamp(1, 200));
    let off = i64::from(offset);
    let presence_str = presence.map(file_presence_to_str);

    let Some(fts_expr) = sanitize_fts5_query(raw_query) else {
        let mut stmt = conn
            .prepare(
                "SELECT id, state, original_url, filename, dest_dir, final_path, total_bytes,
                        downloaded_bytes, category, priority_mode, file_presence, computed_blake3,
                        error_code, created_at, updated_at, completed_at, error_message
                 FROM downloads
                 WHERE (?1 IS NULL OR file_presence = ?1)
                 ORDER BY created_at DESC, rowid_pk DESC
                 LIMIT ?2 OFFSET ?3",
            )
            .map_err(|e| DbError::Backend(e.to_string()))?;
        let rows = stmt
            .query_map(params![presence_str, lim, off], map_download_summary)
            .map_err(|e| DbError::Backend(e.to_string()))?;
        let mut items = Vec::new();
        for r in rows {
            items.push(r.map_err(|e| DbError::Backend(e.to_string()))?);
        }
        let total: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM downloads WHERE (?1 IS NULL OR file_presence = ?1)",
                params![presence_str],
                |row| row.get(0),
            )
            .map_err(|e| DbError::Backend(e.to_string()))?;
        return Ok(SearchResponse {
            items,
            total_estimate: u64::try_from(total).unwrap_or(0),
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
        });
    };

    let mut stmt = conn
        .prepare(
            "SELECT d.id, d.state, d.original_url, d.filename, d.dest_dir, d.final_path, d.total_bytes,
                    d.downloaded_bytes, d.category, d.priority_mode, d.file_presence, d.computed_blake3,
                    d.error_code, d.created_at, d.updated_at, d.completed_at, d.error_message
             FROM history_fts
             JOIN downloads d ON d.rowid_pk = history_fts.rowid
             WHERE history_fts MATCH ?1
               AND (?2 IS NULL OR d.file_presence = ?2)
             ORDER BY rank
             LIMIT ?3 OFFSET ?4",
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let rows = stmt
        .query_map(
            params![fts_expr, presence_str, lim, off],
            map_download_summary,
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let mut items = Vec::new();
    for r in rows {
        items.push(r.map_err(|e| DbError::Backend(e.to_string()))?);
    }

    let total: i64 = if presence_str.is_some() {
        conn.query_row(
            "SELECT COUNT(*) FROM (
                SELECT 1
                FROM history_fts
                JOIN downloads d ON d.rowid_pk = history_fts.rowid
                WHERE history_fts MATCH ?1
                  AND d.file_presence = ?2
                LIMIT 1001
             )",
            params![fts_expr, presence_str],
            |row| row.get(0),
        )
        .map_err(|e| DbError::Backend(e.to_string()))?
    } else {
        conn.query_row(
            "SELECT COUNT(*) FROM (
                SELECT 1
                FROM history_fts
                WHERE history_fts MATCH ?1
                LIMIT 1001
             )",
            params![fts_expr],
            |row| row.get(0),
        )
        .map_err(|e| DbError::Backend(e.to_string()))?
    };

    Ok(SearchResponse {
        items,
        total_estimate: u64::try_from(total).unwrap_or(0),
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(0),
    })
}

fn query_list_rules(conn: &Connection) -> Result<Vec<RoutingRuleSpec>, DbError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, priority, enabled, name, match_domain_glob, match_mime_glob,
                    match_ext_glob, match_url_regex, min_size_bytes, max_size_bytes,
                    target_dir, filename_template, category, priority_mode
             FROM routing_rules ORDER BY priority ASC",
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let rows = stmt
        .query_map([], |row| {
            let pmode_str: String = row.get(13)?;
            Ok(RoutingRuleSpec {
                id: Some(row.get(0)?),
                priority: row.get(1)?,
                enabled: row.get::<_, i64>(2)? != 0,
                name: row.get(3)?,
                match_domain_glob: row.get(4)?,
                match_mime_glob: row.get(5)?,
                match_ext_glob: row.get(6)?,
                match_url_regex: row.get(7)?,
                min_size_bytes: row
                    .get::<_, Option<i64>>(8)?
                    .and_then(|v| u64::try_from(v).ok()),
                max_size_bytes: row
                    .get::<_, Option<i64>>(9)?
                    .and_then(|v| u64::try_from(v).ok()),
                target_dir: row.get(10)?,
                filename_template: row.get(11)?,
                category: row.get(12)?,
                priority_mode: str_to_priority_mode(&pmode_str),
            })
        })
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| DbError::Backend(e.to_string()))?);
    }
    Ok(out)
}

fn map_download_summary(row: &Row<'_>) -> rusqlite::Result<DownloadSummary> {
    let state_str: String = row.get(1)?;
    let pmode_str: String = row.get(9)?;
    let presence_str: String = row.get(10)?;
    let err_code_opt: Option<String> = row.get(12)?;
    let total_opt: Option<i64> = row.get(6)?;
    let dl_i64: i64 = row.get(7)?;

    Ok(DownloadSummary {
        id: row.get(0)?,
        state: str_to_download_state(&state_str),
        original_url: row.get(2)?,
        filename: row.get(3)?,
        dest_dir: row.get(4)?,
        final_path: row.get(5)?,
        total_bytes: total_opt.and_then(|v| u64::try_from(v).ok()),
        downloaded_bytes: u64::try_from(dl_i64).unwrap_or(0),
        category: row.get(8)?,
        priority_mode: str_to_priority_mode(&pmode_str),
        file_presence: str_to_file_presence(&presence_str),
        computed_blake3: row.get(11)?,
        error_code: err_code_opt.as_deref().and_then(str_to_error_code),
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
        completed_at: row.get(15)?,
        error_message: row.get("error_message")?,
        pause_reason: None,
        line_place: None,
        max_bps: None,
        queue: None,
        extract: None,
        torrent: None,
    })
}

const fn download_state_to_str(state: DownloadState) -> &'static str {
    match state {
        DownloadState::Queued => "Queued",
        DownloadState::Probing => "Probing",
        DownloadState::Running => "Running",
        DownloadState::Paused => "Paused",
        DownloadState::AwaitingRefresh => "AwaitingRefresh",
        DownloadState::Verifying => "Verifying",
        DownloadState::Finalizing => "Finalizing",
        DownloadState::Completed => "Completed",
        DownloadState::Failed => "Failed",
        DownloadState::Cancelled => "Cancelled",
    }
}

fn str_to_download_state(s: &str) -> DownloadState {
    match s {
        "Probing" => DownloadState::Probing,
        "Running" => DownloadState::Running,
        "Paused" => DownloadState::Paused,
        "AwaitingRefresh" => DownloadState::AwaitingRefresh,
        "Verifying" => DownloadState::Verifying,
        "Finalizing" => DownloadState::Finalizing,
        "Completed" => DownloadState::Completed,
        "Failed" => DownloadState::Failed,
        "Cancelled" => DownloadState::Cancelled,
        _ => DownloadState::Queued,
    }
}

const fn priority_mode_to_str(mode: PriorityMode) -> &'static str {
    match mode {
        PriorityMode::NormalSegmented => "NormalSegmented",
        PriorityMode::Sequential => "Sequential",
        PriorityMode::HeadTailPreview => "HeadTailPreview",
    }
}

fn str_to_priority_mode(s: &str) -> PriorityMode {
    match s {
        "Sequential" => PriorityMode::Sequential,
        "HeadTailPreview" => PriorityMode::HeadTailPreview,
        _ => PriorityMode::NormalSegmented,
    }
}

const fn file_presence_to_str(p: FilePresence) -> &'static str {
    match p {
        FilePresence::NotFinalized => "NotFinalized",
        FilePresence::Present => "Present",
        FilePresence::Relocated => "Relocated",
        FilePresence::Missing => "Missing",
    }
}

fn str_to_file_presence(s: &str) -> FilePresence {
    match s {
        "Present" => FilePresence::Present,
        "Relocated" => FilePresence::Relocated,
        "Missing" => FilePresence::Missing,
        _ => FilePresence::NotFinalized,
    }
}

const fn checksum_algo_to_str(algo: ChecksumAlgo) -> &'static str {
    match algo {
        ChecksumAlgo::Blake3 => "blake3",
        ChecksumAlgo::Sha256 => "sha256",
        ChecksumAlgo::Sha512 => "sha512",
        ChecksumAlgo::Md5 => "md5",
    }
}

fn str_to_checksum_algo(s: &str) -> Option<ChecksumAlgo> {
    match s {
        "blake3" => Some(ChecksumAlgo::Blake3),
        "sha256" => Some(ChecksumAlgo::Sha256),
        "sha512" => Some(ChecksumAlgo::Sha512),
        "md5" => Some(ChecksumAlgo::Md5),
        _ => None,
    }
}

const fn error_code_to_str(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::Unauthorized => "UNAUTHORIZED",
        ErrorCode::InvalidUrl => "INVALID_URL",
        ErrorCode::SsrfBlocked => "SSRF_BLOCKED",
        ErrorCode::Fat32SizeLimit => "FAT32_SIZE_LIMIT",
        ErrorCode::InsufficientDiskSpace => "INSUFFICIENT_DISK_SPACE",
        ErrorCode::RemoteFileChanged => "REMOTE_FILE_CHANGED",
        ErrorCode::RefreshIdentityMismatch => "REFRESH_IDENTITY_MISMATCH",
        ErrorCode::LocalFileCorrupted => "LOCAL_FILE_CORRUPTED",
        ErrorCode::NotFound => "NOT_FOUND",
        ErrorCode::Conflict => "CONFLICT",
        ErrorCode::PayloadTooLarge => "PAYLOAD_TOO_LARGE",
        ErrorCode::VpnKillSwitchTriggered => "VPN_KILL_SWITCH_TRIGGERED",
        ErrorCode::InternalError => "INTERNAL_ERROR",
    }
}

fn str_to_error_code(s: &str) -> Option<ErrorCode> {
    match s {
        "UNAUTHORIZED" => Some(ErrorCode::Unauthorized),
        "INVALID_URL" => Some(ErrorCode::InvalidUrl),
        "SSRF_BLOCKED" => Some(ErrorCode::SsrfBlocked),
        "FAT32_SIZE_LIMIT" => Some(ErrorCode::Fat32SizeLimit),
        "INSUFFICIENT_DISK_SPACE" => Some(ErrorCode::InsufficientDiskSpace),
        "REMOTE_FILE_CHANGED" => Some(ErrorCode::RemoteFileChanged),
        "REFRESH_IDENTITY_MISMATCH" => Some(ErrorCode::RefreshIdentityMismatch),
        "LOCAL_FILE_CORRUPTED" => Some(ErrorCode::LocalFileCorrupted),
        "NOT_FOUND" => Some(ErrorCode::NotFound),
        "CONFLICT" => Some(ErrorCode::Conflict),
        "PAYLOAD_TOO_LARGE" => Some(ErrorCode::PayloadTooLarge),
        "VPN_KILL_SWITCH_TRIGGERED" => Some(ErrorCode::VpnKillSwitchTriggered),
        "INTERNAL_ERROR" => Some(ErrorCode::InternalError),
        _ => None,
    }
}
