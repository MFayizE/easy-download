use dm_core::error::DbError;
use rusqlite::Connection;

/// Minimum bundled SQLite version required to remediate `RUSTSEC-2026-0459`
/// (`CVE-2026-119375`: uninitialized page-cache read on mismatched WAL page sizes).
pub const MIN_SAFE_SQLITE_VERSION_NUMBER: i32 = 3_054_000;

/// Returns the runtime bundled SQLite version number (e.g. `3_055_000` for `3.55.0`).
pub fn sqlite_version_number() -> i32 {
    rusqlite::version_number()
}

/// Returns the runtime bundled SQLite version string (e.g. `"3.55.0"`).
pub fn sqlite_version_string() -> &'static str {
    rusqlite::version()
}

/// Fails fast if the linked SQLite library is vulnerable to `RUSTSEC-2026-0459`.
pub fn assert_safe_sqlite_version() -> Result<(), DbError> {
    let ver = sqlite_version_number();
    if ver < MIN_SAFE_SQLITE_VERSION_NUMBER {
        return Err(DbError::Backend(format!(
            "bundled SQLite {} ({ver}) is below safe minimum 3.54.0 (RUSTSEC-2026-0459)",
            sqlite_version_string()
        )));
    }
    Ok(())
}

/// Applies the deterministic `PRAGMA` baseline to a read-write connection
/// (2 MiB cache; combined with 2 × 1 MiB read-pool connections stays `<= 4 MiB`).
pub fn configure_writer_pragmas(conn: &Connection, synchronous_full: bool) -> Result<(), DbError> {
    let sync_mode = if synchronous_full { "FULL" } else { "NORMAL" };
    let sql = format!(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = {sync_mode};
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA cache_size = -2000;
         PRAGMA mmap_size = 0;
         PRAGMA temp_store = MEMORY;
         PRAGMA wal_autocheckpoint = 1000;"
    );
    conn.execute_batch(&sql)
        .map_err(|e| DbError::Backend(format!("failed to apply writer PRAGMAs: {e}")))
}

/// Applies the deterministic `PRAGMA` baseline to a read-only pool connection
/// (1 MiB cache per reader so process-wide SQLite cache stays `<= 4 MiB`).
pub fn configure_reader_pragmas(conn: &Connection) -> Result<(), DbError> {
    conn.execute_batch(
        "PRAGMA busy_timeout = 5000;
         PRAGMA cache_size = -1000;
         PRAGMA mmap_size = 0;
         PRAGMA temp_store = MEMORY;
         PRAGMA query_only = ON;",
    )
    .map_err(|e| DbError::Backend(format!("failed to apply reader PRAGMAs: {e}")))
}

/// Forward-only initial schema (`v001_initial`).
///
/// NOTE: Ephemeral auth headers (`Authorization`, `Cookie`, `Proxy-Authorization`)
/// are intentionally absent from this schema and MUST never be persisted in plaintext.
pub const MIGRATION_V001_SQL: &str = r"
CREATE TABLE IF NOT EXISTS downloads (
    rowid_pk            INTEGER PRIMARY KEY AUTOINCREMENT,
    id                  TEXT NOT NULL UNIQUE,
    state               TEXT NOT NULL CHECK (state IN (
                            'Queued','Probing','Running','Paused','AwaitingRefresh',
                            'Verifying','Finalizing','Completed','Failed','Cancelled'
                        )),
    scheme              TEXT NOT NULL DEFAULT 'https',
    original_url        TEXT NOT NULL,
    final_url           TEXT,
    referrer_url        TEXT,
    source_title        TEXT,
    filename            TEXT NOT NULL,
    dest_dir            TEXT NOT NULL,
    final_path          TEXT,
    temp_path           TEXT,
    total_bytes         INTEGER,
    downloaded_bytes    INTEGER NOT NULL DEFAULT 0,
    accept_ranges       INTEGER NOT NULL DEFAULT 0,
    etag                TEXT,
    last_modified       TEXT,
    content_type        TEXT,
    priority_mode       TEXT NOT NULL DEFAULT 'NormalSegmented' CHECK (priority_mode IN (
                            'NormalSegmented','Sequential','HeadTailPreview'
                        )),
    checksum_algo       TEXT,
    expected_checksum   TEXT,
    computed_blake3     TEXT,
    computed_sha256     TEXT,
    category            TEXT NOT NULL DEFAULT 'General',
    tags_json           TEXT NOT NULL DEFAULT '[]',
    notes               TEXT NOT NULL DEFAULT '',
    file_presence       TEXT NOT NULL DEFAULT 'NotFinalized' CHECK (file_presence IN (
                            'NotFinalized','Present','Relocated','Missing'
                        )),
    dirty               INTEGER NOT NULL DEFAULT 0,
    error_code          TEXT,
    error_message       TEXT,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    completed_at        INTEGER
);

CREATE INDEX IF NOT EXISTS idx_downloads_state_created ON downloads(state, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_downloads_completed_at  ON downloads(completed_at DESC);
CREATE INDEX IF NOT EXISTS idx_downloads_category      ON downloads(category, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_downloads_blake3        ON downloads(computed_blake3) WHERE computed_blake3 IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_downloads_original_url  ON downloads(original_url);

CREATE TABLE IF NOT EXISTS segments (
    download_id         TEXT NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
    segment_id          INTEGER NOT NULL,
    start_offset        INTEGER NOT NULL,
    end_offset          INTEGER NOT NULL,
    verified_cursor     INTEGER NOT NULL,
    state               TEXT NOT NULL CHECK (state IN ('Pending','Active','Done')),
    updated_at          INTEGER NOT NULL,
    PRIMARY KEY (download_id, segment_id)
);

CREATE TABLE IF NOT EXISTS download_block_hashes (
    download_id         TEXT NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
    block_index         INTEGER NOT NULL,
    blake3_cv           BLOB NOT NULL CHECK (length(blake3_cv) = 32),
    PRIMARY KEY (download_id, block_index)
) WITHOUT ROWID;

CREATE VIRTUAL TABLE IF NOT EXISTS history_fts USING fts5(
    filename,
    final_path,
    original_url,
    category,
    tags_json,
    notes,
    source_title,
    content='downloads',
    content_rowid='rowid_pk',
    tokenize='unicode61 remove_diacritics 2'
);

CREATE TRIGGER IF NOT EXISTS downloads_ai AFTER INSERT ON downloads BEGIN
    INSERT INTO history_fts(rowid, filename, final_path, original_url, category, tags_json, notes, source_title)
    VALUES (new.rowid_pk, new.filename, COALESCE(new.final_path,''), new.original_url, new.category, new.tags_json, new.notes, COALESCE(new.source_title,''));
END;

CREATE TRIGGER IF NOT EXISTS downloads_ad AFTER DELETE ON downloads BEGIN
    INSERT INTO history_fts(history_fts, rowid, filename, final_path, original_url, category, tags_json, notes, source_title)
    VALUES ('delete', old.rowid_pk, old.filename, COALESCE(old.final_path,''), old.original_url, old.category, old.tags_json, old.notes, COALESCE(old.source_title,''));
END;

CREATE TRIGGER IF NOT EXISTS downloads_au AFTER UPDATE OF filename, final_path, original_url, category, tags_json, notes, source_title ON downloads BEGIN
    INSERT INTO history_fts(history_fts, rowid, filename, final_path, original_url, category, tags_json, notes, source_title)
    VALUES ('delete', old.rowid_pk, old.filename, COALESCE(old.final_path,''), old.original_url, old.category, old.tags_json, old.notes, COALESCE(old.source_title,''));
    INSERT INTO history_fts(rowid, filename, final_path, original_url, category, tags_json, notes, source_title)
    VALUES (new.rowid_pk, new.filename, COALESCE(new.final_path,''), new.original_url, new.category, new.tags_json, new.notes, COALESCE(new.source_title,''));
END;

CREATE TABLE IF NOT EXISTS routing_rules (
    id                  TEXT PRIMARY KEY,
    priority            INTEGER NOT NULL,
    enabled             INTEGER NOT NULL DEFAULT 1,
    name                TEXT NOT NULL,
    match_domain_glob   TEXT,
    match_mime_glob     TEXT,
    match_ext_glob      TEXT,
    match_url_regex     TEXT,
    min_size_bytes      INTEGER,
    max_size_bytes      INTEGER,
    target_dir          TEXT NOT NULL,
    filename_template   TEXT NOT NULL DEFAULT '{name}.{ext}',
    category            TEXT NOT NULL,
    priority_mode       TEXT NOT NULL DEFAULT 'NormalSegmented',
    created_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS host_policies (
    host_port           TEXT PRIMARY KEY,
    learned_max_conns   INTEGER,
    h3_disabled_until   INTEGER,
    rate_limit_until    INTEGER,
    proxy_config_json   TEXT,
    max_bps             INTEGER,
    updated_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key                 TEXT PRIMARY KEY,
    value_json          TEXT NOT NULL,
    updated_at          INTEGER NOT NULL
);
";

/// Forward-only Phase 6 migration (`v003_phase6_remote_keys`).
///
/// Stores ONLY Argon2id PHC verifiers for remote API keys; the key secret itself never enters
/// SQLite. `created_at` / `last_used_at` / `revoked_at` are epoch milliseconds.
pub const MIGRATION_V003_SQL: &str = r"
CREATE TABLE IF NOT EXISTS remote_keys (
    id8          TEXT PRIMARY KEY,
    label        TEXT NOT NULL,
    scope        TEXT NOT NULL CHECK (scope IN ('read','control','admin')),
    phc          TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER,
    revoked_at   INTEGER
);
CREATE INDEX IF NOT EXISTS idx_remote_keys_active ON remote_keys(revoked_at);
";

/// Forward-only Phase 7 migration (`v004_phase7_stream_segments`): which segment files of a
/// native stream job are durable. A row is written only after its file has been synced.
pub const MIGRATION_V004_SQL: &str = r"
CREATE TABLE IF NOT EXISTS stream_segments (
    download_id TEXT NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
    track       INTEGER NOT NULL,
    seq         INTEGER NOT NULL,
    bytes       INTEGER NOT NULL,
    PRIMARY KEY (download_id, track, seq)
) WITHOUT ROWID;
";

/// Forward-only Phase 7 migration (`v005_phase7_remotes`).
///
/// `saved_remotes` never holds an API key: that is only in the OS credential store.
/// `enqueue_keys` remembers which download a request with an idempotency key created. It stores
/// a hash of the URL, and it has no foreign key because it is written before the download.
pub const MIGRATION_V005_SQL: &str = r"
CREATE TABLE IF NOT EXISTS saved_remotes (
    id          TEXT PRIMARY KEY,
    label       TEXT NOT NULL,
    url         TEXT NOT NULL,
    pin_sha256  TEXT,
    created_at  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS enqueue_keys (
    idempotency_key TEXT PRIMARY KEY,
    download_id     TEXT NOT NULL,
    url_sha256      TEXT NOT NULL,
    created_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_enqueue_keys_download ON enqueue_keys(download_id);
";

/// Forward-only Phase 7 migration (`v006_phase7_signing_keys`): minisign public keys the user has
/// approved. `id` is the key ID as minisign prints it.
pub const MIGRATION_V006_SQL: &str = r"
CREATE TABLE IF NOT EXISTS signing_keys (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    public_key  TEXT NOT NULL,
    created_at  INTEGER NOT NULL
);
";

/// Forward-only Phase 4 migration (`v002_phase4_postproc`).
///
/// Strictly nullable non-secret columns only — API keys, webhook URLs/tokens,
/// and archive passwords NEVER enter SQLite.
pub const MIGRATION_V002_SQL: &str = r"
ALTER TABLE downloads ADD COLUMN postproc_status TEXT;
ALTER TABLE downloads ADD COLUMN av_verdict TEXT;
ALTER TABLE downloads ADD COLUMN vt_summary_json TEXT;
ALTER TABLE downloads ADD COLUMN extracted_to TEXT;
";
