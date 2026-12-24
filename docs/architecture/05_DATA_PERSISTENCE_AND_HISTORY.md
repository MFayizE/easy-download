# 05 — Data Persistence, Permanent History & Crash-Consistency Proof

**Status:** Stage 0B Approved (Patched & Locked for Stage 0C)  
**Crate Covered:** `dm-db` (`rusqlite >= 0.44.0`, `features = ["bundled"]`, SQLite `3.55.0` via `libsqlite3-sys 0.41.0`)  
**SLO Targets:** Daemon idle RSS `< 25 MB`, FTS5 search `< 50 ms` p95 across `50,000+` records, `0` silent byte corruption, bounded uncheckpointed crash window `<= 8–16 MB`, true portable mode.

---

## 1. SQLite WAL Baseline & `PRAGMA` Configuration

Every SQLite connection opened by `dm-db` runs a deterministic initialization sequence. Security baseline: `rusqlite >= 0.44.0` bundles SQLite `3.55.0`, fully remediating **`RUSTSEC-2026-0459`** (`CVE-2026-119375`, uninitialized page-cache read on mismatched WAL page sizes in SQLite `< 3.54.0`).

| PRAGMA | Value | Rationale & Trade-Off Analysis |
| :--- | :--- | :--- |
| `journal_mode` | `WAL` | Enables lock-free concurrent readers (UI/CLI FTS5 queries) alongside single-writer checkpoints. |
| `synchronous` | `NORMAL` *(default)* | **Trade-Off Analysis:** In WAL mode, `NORMAL` guarantees the SQLite database **never corrupts** on OS crash or power loss. The only difference vs `FULL` is that the single most recent un-fsynced WAL transaction could roll back on sudden power loss. Because every download checkpoint is strictly monotonic and `.ddpart` bytes are `sync_data()`-flushed *before* DB commit, a rolled-back WAL commit simply re-downloads at most `1` checkpoint window (`<= 8 MiB`) with **zero corruption**. Setting `FULL` would force an extra fsync on every 2-second checkpoint (hurting HDDs). *Optional:* expose `db.synchronous = full` for paranoid users, and force `PRAGMA wal_checkpoint(PASSIVE)` on `Completed` transitions. |
| `foreign_keys` | `ON` | Enforces referential integrity (`segments` and `download_block_hashes` cascade-delete cleanly). |
| `busy_timeout` | `5000` (ms) | Defensive guard against transient lock waits during checkpoints. |
| `cache_size` | `-4000` (~4 MiB) | Keeps SQLite page cache strictly bounded so headless daemon stays comfortably `< 25 MB` RSS. |
| `mmap_size` | `0` | Disables `mmap` to avoid inflated RSS accounting and prevent `SIGBUS` crashes if a portable USB drive is abruptly yanked. |
| `temp_store` | `MEMORY` | Fast temporary sort/FTS5 operations without creating loose temp files outside portable `./data/`. |
| `wal_autocheckpoint` | `1000` (pages, ~4 MiB) | Bounds WAL file growth; daemon also runs `PRAGMA wal_checkpoint(TRUNCATE)` on idle & graceful shutdown. |

---

## 2. Relational & FTS5 Schema Design

> **Secret Hygiene Rule:** Ephemeral authentication headers (`Authorization`, `Cookie`, `Proxy-Authorization`) are **never** stored in plaintext inside the permanent `downloads` ledger. Active/paused downloads keep ephemeral headers strictly in daemon memory (or optional OS keychain in Phase 2+) and scrub them on completion/cancellation.

```sql
-- 1. Forward-only transactional schema migrations
CREATE TABLE IF NOT EXISTS schema_migrations (
    version     INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    applied_at  INTEGER NOT NULL, -- Unix epoch milliseconds (UTC)
    checksum    TEXT NOT NULL     -- SHA-256 of migration SQL
);

-- 2. Primary permanent download & history ledger (never auto-purged on external file move)
CREATE TABLE IF NOT EXISTS downloads (
    rowid_pk            INTEGER PRIMARY KEY AUTOINCREMENT, -- Stable integer rowid for FTS5
    id                  TEXT NOT NULL UNIQUE,              -- ULID / UUIDv7 (time-sortable)
    state               TEXT NOT NULL CHECK (state IN (
                            'Queued','Probing','Running','Paused','AwaitingRefresh',
                            'Verifying','Finalizing','Completed','Failed','Cancelled'
                        )),
    scheme              TEXT NOT NULL DEFAULT 'https',
    original_url        TEXT NOT NULL,
    final_url           TEXT,
    referrer_url        TEXT,
    source_title        TEXT,                              -- Webpage title (Phase 3/4)
    filename            TEXT NOT NULL,
    dest_dir            TEXT NOT NULL,
    final_path          TEXT,                              -- Set once finalized or computed target
    temp_path           TEXT,                              -- <dest_dir>/<filename>.ddpart while active
    total_bytes         INTEGER,                           -- NULL if server omits Content-Length
    downloaded_bytes    INTEGER NOT NULL DEFAULT 0,
    accept_ranges       INTEGER NOT NULL DEFAULT 0,        -- 0/1 boolean
    etag                TEXT,
    last_modified       TEXT,
    content_type        TEXT,
    priority_mode       TEXT NOT NULL DEFAULT 'NormalSegmented' CHECK (priority_mode IN (
                            'NormalSegmented','Sequential','HeadTailPreview'
                        )),
    checksum_algo       TEXT,                              -- 'blake3' | 'sha256' | 'sha512' | 'md5'
    expected_checksum   TEXT,
    computed_blake3     TEXT,                              -- Hex digest (always computed on completion)
    computed_sha256     TEXT,                              -- Hex digest (when requested/enabled)
    category            TEXT NOT NULL DEFAULT 'General',
    tags_json           TEXT NOT NULL DEFAULT '[]',        -- JSON array of user tags
    notes               TEXT NOT NULL DEFAULT '',
    file_presence       TEXT NOT NULL DEFAULT 'NotFinalized' CHECK (file_presence IN (
                            'NotFinalized','Present','Relocated','Missing'
                        )),
    dirty               INTEGER NOT NULL DEFAULT 0,        -- 1 while actively writing; cleared on clean pause/complete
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

-- 3. Active segment leases & durable verified cursors (pruned on Completed/Cancelled)
CREATE TABLE IF NOT EXISTS segments (
    download_id         TEXT NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
    segment_id          INTEGER NOT NULL,
    start_offset        INTEGER NOT NULL,
    end_offset          INTEGER NOT NULL,                  -- Exclusive [start_offset, end_offset)
    verified_cursor     INTEGER NOT NULL,                  -- Strictly <= end_offset; durably fsynced on disk
    state               TEXT NOT NULL CHECK (state IN ('Pending','Active','Done')),
    updated_at          INTEGER NOT NULL,
    PRIMARY KEY (download_id, segment_id)
);

-- 4. Durable 1 MiB block BLAKE3 hazmat chaining values for crash recovery, zero-reread root fold & Smart Refresh
--    (32 bytes per 1 MiB = 320 KiB for a 10 GiB file; pruned on Completed except optional block 0)
CREATE TABLE IF NOT EXISTS download_block_hashes (
    download_id         TEXT NOT NULL REFERENCES downloads(id) ON DELETE CASCADE,
    block_index         INTEGER NOT NULL,                  -- offset / 1_048_576
    blake3_cv           BLOB NOT NULL CHECK (length(blake3_cv) = 32), -- blake3::hazmat subtree ChainingValue
    PRIMARY KEY (download_id, block_index)
) WITHOUT ROWID;

-- 5. FTS5 external-content full-text search index (< 50 ms p95 at 50k+ rows)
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

-- Triggers keeping history_fts atomically synchronized with downloads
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

-- 6. Rule-based smart router rules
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

-- 7. Learned per-host networking & rate-limit policies
CREATE TABLE IF NOT EXISTS host_policies (
    host_port           TEXT PRIMARY KEY,                  -- e.g. 'cdn.example.com:443'
    learned_max_conns   INTEGER,
    h3_disabled_until   INTEGER,                           -- Epoch ms circuit-breaker expiry
    rate_limit_until    INTEGER,
    proxy_config_json   TEXT,                              -- Optional per-host proxy override (no secrets)
    max_bps             INTEGER,
    updated_at          INTEGER NOT NULL
);

-- 8. Key-value daemon & engine settings
CREATE TABLE IF NOT EXISTS settings (
    key                 TEXT PRIMARY KEY,
    value_json          TEXT NOT NULL,
    updated_at          INTEGER NOT NULL
);
```

---

## 3. Single-Writer Actor & Concurrent Read Pool

To completely prevent `SQLITE_BUSY` write contention and avoid per-KB DB thrashing at `1 Gbps+`:

1. **Single-Writer Actor (`DbWriterThread`):**
   - Owns the **sole** read-write `rusqlite::Connection` on a dedicated OS thread, receiving typed `WriteCmd`s via a bounded `tokio::sync::mpsc::channel(256)`.
   - Every mutation runs inside `BEGIN IMMEDIATE ... COMMIT` so SQLite never upgrades a read lock mid-transaction.
   - **Batched Checkpoint Coalescing:** Segment progress and `download_block_hashes` are committed **only** after a storage `sync_data()` barrier (every `8 MiB` written per download or `2.0 s`), coalescing all pending block hashes and segment cursor updates for a download into **one** SQLite transaction! At `125 MB/s`, that is ~15 tiny WAL transactions/sec instead of thousands.
2. **Read-Only Connection Pool (`DbReadPool`) & Deterministic FTS5 Query Sanitizer:**
   - `2–4` read-only `rusqlite::Connection`s (`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`) served via `spawn_blocking` / small worker pool.
   - Handles `GET /v1/downloads`, paginated history slices (`LIMIT/OFFSET` or keyset cursor on `(created_at, rowid_pk)`), and `history_fts MATCH ?` queries with `< 50 ms` p95 latency at `50,000+` rows without ever blocking active download checkpoints.
   - **Mandatory FTS5 Query Sanitizer (`dm_db::fts::sanitize_fts5_query`):** Raw user search strings containing filenames like `ubuntu-24.04.1-desktop.iso`, `https://cdn.example.com:443`, `foo"bar`, or FTS5 reserved keywords (`NOT`, `NEAR`, `OR`) would trigger `SQLITE_ERROR: fts5: syntax error` if passed raw to `MATCH`. Before binding, `sanitize_fts5_query` splits input on whitespace (capping at 16 terms / 256 chars), strips control characters, escapes internal `"` as `""`, wraps each token in double quotes (`"token"`), and appends `*` for prefix matching on non-quoted trailing terms (joined by implicit `AND`). Empty/punctuation-only queries short-circuit cleanly to unfiltered recent history without hitting FTS5.
3. **Database Corruption Defense:**
   - On daemon startup, run `PRAGMA quick_check(1)` (fast O(1)/low-ms structural header check). If corrupt (e.g., damaged removable drive), quarantine `downdeck.db` to `downdeck.db.corrupt.<timestamp>`, emit a critical `DatabaseRecovered` event, and initialize a fresh DB (never silently delete the user's corrupt file so manual recovery remains possible).

---

## 4. Formal Filesystem ↔ SQLite Crash-Consistency Proof

**Core Ordering Invariant (Write-Ahead Disk Barrier):**  
For every checkpoint epoch and finalization step, operations **MUST** occur in strict causal order:

$$\text{Write } \texttt{.ddpart} \xrightarrow{\text{1}} \texttt{sync\_data(.ddpart)} \xrightarrow{\text{2}} \text{SQLite } \texttt{BEGIN IMMEDIATE} \text{ (block hashes + segment cursors)} \xrightarrow{\text{3}} \text{Finalize: } \texttt{sync\_data} \to \text{MOTW} \to \text{Atomic Rename} \xrightarrow{\text{4}} \text{SQLite } \texttt{Completed}$$

### Exhaustive Failure-Window Analysis

| Crash Window | Exact State on Disk & in SQLite After `SIGKILL` / Power Loss | Deterministic Startup Recovery Procedure | Outcome Guarantee |
| :--- | :--- | :--- | :--- |
| **W1: Crash after `.ddpart` write, BEFORE `sync_data()` & DB commit** | `.ddpart` contains newly written bytes (possibly torn/unflushed); SQLite `verified_cursor` still points to the *previous* checkpoint (`<= 8 MiB` earlier); `dirty = 1`. | Daemon detects `dirty = 1`, resets every segment's active cursor to `verified_cursor`, and resumes overwriting bytes `>= verified_cursor`. | **0 silent corruption.** Uncheckpointed bytes (`<= 8 MiB`) are cleanly overwritten. |
| **W2: Crash after `sync_data(.ddpart)`, BEFORE SQLite commit** | `.ddpart` has durable newer bytes on disk, but SQLite `verified_cursor` points to previous checkpoint. | Identical to W1: resumes from `verified_cursor` and safely overwrites the durable uncheckpointed tail (`<= 8 MiB`). | **0 silent corruption.** Strictly idempotent. |
| **W3: Crash after SQLite WAL commit (power loss under `synchronous=NORMAL`)** | Either the WAL commit survived (and because `sync_data(.ddpart)` preceded it, `.ddpart` bytes `<= verified_cursor` are already durable!), OR SQLite cleanly rolls back the un-fsynced WAL commit to the prior checkpoint. **Invariant:** `verified_cursor` advances *only* at completed `1 MiB` block boundaries (plus final EOF partial block), so every durable cursor aligns 1:1 with a `download_block_hashes` row—zero unhashed sub-block gap! | On `dirty = 1` recovery, daemon re-hashes the last checkpointed `1 MiB` block per segment via `blake3::hazmat` against `download_block_hashes`. Any block failing verification rolls `verified_cursor` back to `block_index * 1 MiB` and deletes its invalid row. | **0 silent corruption.** Bounded re-download `<= 8–16 MiB`. |
| **W4: Crash during `Finalizing` AFTER `sync_data` + MOTW, BEFORE atomic rename** | DB state is `Finalizing` (`dirty = 1`); `.ddpart` exists with 100% of bytes; `<final_name>` does not exist. | Startup reconciler sees `state = Finalizing` + `.ddpart` present: re-verifies boundary/missing blocks via `download_block_hashes` and folds exact standard `blake3::hash()` in RAM via `blake3::hazmat` (`< 1 ms`, zero 10 GB full re-read unless `.ddpart` size/metadata looks tampered), re-applies MOTW idempotently, performs non-clobbering atomic rename, commits `Completed`. | **0 data loss, 0 corruption.** Finishes cleanly in `O(1)` rename. |
| **W5: Crash during `Finalizing` AFTER atomic rename, BEFORE DB `Completed` commit** | DB state is `Finalizing`; `computed_blake3` was **mandatorily persisted** inside the `Verifying -> Finalizing` SQLite transaction *before* atomic rename; `.ddpart` no longer exists; `<final_name>` **exists** at `final_path`. | Startup reconciler sees `state = Finalizing`, `.ddpart` absent, `final_path` present: confirms `final_path` file size matches `total_bytes` and spot-checks Block 0 + tail block `blake3::hazmat` CV (or full hash on `<= 1 MiB` files) against the mandatory persisted `computed_blake3` / `download_block_hashes` -> commits `state = Completed, file_presence = Present, dirty = 0`! | **0 data loss, 0 duplicate download.** Unconditional deterministic reconciliation. |
| **W6: External corruption / truncation of `.ddpart` while paused** | `.ddpart` size `< max(verified_cursor)` or tampered bytes on disk. | On resume, daemon checks `.ddpart` size and spot-checks boundary + random sampled `download_block_hashes` (or full scan if `dirty = 1`). If mismatch detected, transitions to `Failed(LocalFileCorrupted)` or re-downloads only corrupted `1 MiB` blocks! | **0 silent corruption.** Corrupted blocks are never served as valid. |

### Native Stream Jobs: Two-Step `Finalizing` (Phase 7)

A native stream job (`scheme = 'stream'`) shows `Finalizing` with progress while it assembles its segments, which takes much longer than a rename. The hash of the output does not exist yet at that point. The job therefore reaches the rename through **two** transactions:

1. `state = 'Finalizing', dirty = 1`, with `computed_blake3 IS NULL`. This row makes no promise about the output file.
2. After the output is written, hashed and synced: `computed_blake3` is stored while the row is already `Finalizing`. Only then may the download mark and the atomic rename follow.

**Invariant:** no file is renamed to `final_path` while `computed_blake3 IS NULL`. `W4` and `W5` therefore always find the hash they need.

Startup recovery (`crates/dm-db/src/recovery.rs`) handles `state = 'Finalizing' AND computed_blake3 IS NULL` as follows:

| Row | Meaning | Recovery |
| :--- | :--- | :--- |
| Has rows in `stream_segments` | Assembly was interrupted. | The job becomes `Paused` and keeps its recorded segments. Resuming assembles again from the segments on disk and downloads only missing ones. |
| Has none | The state cannot be proven. | `Failed(LocalFileCorrupted)`. It is never reported as `Completed`. |

**Proof Conclusion:** Across all six failure windows (`W1–W6`), the causal barrier (`sync_data` before DB commit) + `1 MiB` BLAKE3 verification on `dirty = 1` recovery + `Finalizing` dual-path reconciliation mathematically guarantees **zero silent byte corruption** and caps uncheckpointed work loss strictly at the `8–16 MiB` flush window.

---

## 5. Portable Mode Layout & Permanent History Semantics

### 5.1 Directory Layout (Standard OS vs True Portable Mode)

Portable mode activates if **any** of these hold (priority order): `--portable <dir>` is passed; the `DOWNDECK_PORTABLE` environment variable is set (`1`/`true`/`yes`/`on` = rooted at the executable's directory, any other non-empty value except `0`/`false`/`no`/`off` = the portable root directory); or a `.portable` marker file exists alongside the executable. Resolution lives in `dm_platform::resolve_app_dirs`, shared by `downdeck`, `downdeck-daemon` and the desktop shell so they can never disagree.

| Artifact | Standard OS Mode | True Portable Mode (`./data/` next to exe or `<dir>`) |
| :--- | :--- | :--- |
| **SQLite DB + WAL/SHM** | Windows: `%LOCALAPPDATA%\downdeck-data\db\`<br>macOS: `~/Library/Application Support/downdeck/db/`<br>Linux: `$XDG_DATA_HOME/downdeck/db/` | `<portable_root>/data/db/downdeck.db` |
| **Config & Logs** | Windows: `%LOCALAPPDATA%\downdeck-data\config\` & `…\logs\`<br>macOS, Linux: OS Config/Cache dirs | `<portable_root>/data/config/` & `<portable_root>/data/logs/` |
| **Runtime IPC & Token** | Windows: Named Pipe + `%LOCALAPPDATA%\downdeck-data\run\daemon.token`<br>Unix: `$XDG_RUNTIME_DIR/downdeck/` (`0700`) | Windows: Named Pipe (mode-scoped name) + `<portable_root>/data/run/daemon.token`<br>Unix: `<portable_root>/data/run/daemon.sock` *(fallback `/tmp/dd-<uid>-<hash>/daemon.sock` if portable path exceeds 104-byte Unix `sun_path` limit!)* |
| **Window state** (`ui-state.json`) | Windows: `%LOCALAPPDATA%\downdeck-data\`<br>macOS, Linux: Tauri's `app_local_data_dir()` | `<portable_root>/data/ui-state.json` |
| **WebView Profile (Phase 2)** | Default OS WebView dir (Windows: `%LOCALAPPDATA%\io.github.mfayize.downdeck\`) | `<portable_root>/data/` (Windows: `EBWebView/`) via Tauri `AppDirectoriesOverride` *(macOS WKWebView cache caveat documented in ADR-005)* |

**Windows: three separate folders under `%LOCALAPPDATA%`.** They must never contain one another, also when the case of names is ignored; unit tests in `dm-platform` and in the desktop shell check this.

| Folder | Contents | Removed by the uninstaller |
| :--- | :--- | :--- |
| `Downdeck\` | Programs and licences, written by the `.exe` installer (the `.msi` uses `Program Files`) | yes; `downdeck-daemon.exe` stays if the daemon still runs |
| `io.github.mfayize.downdeck\` | WebView2 profile and cache, cached update files | only if the user ticks "Delete the application data" |
| `downdeck-data\` | Database, receipt keys, token, logs, `ui-state.json`, registered copy of the native host | never |

### 5.2 Permanent History & *Relocated / Missing* Detection
Unlike download managers (such as FDM) that silently delete history rows when users move downloaded files externally:
- `downloads` rows are **permanent** until explicitly deleted by the user.
- **Presence Checks:** On user inspection (`downdeck inspect <id>`), UI viewport visibility, or optional low-priority background sweep, `dm-daemon` checks `Path::exists(final_path)`:
  - Exists -> `file_presence = Present`.
  - Missing -> transitions `file_presence = Missing` (record, URL, tags, notes, and `computed_blake3` remain intact in FTS5!).
  - **1-Click Re-Link / Re-Download:** Users can point a `Missing` record to its new moved path (`POST /v1/downloads/{id}/relink`, optionally verifying `computed_blake3` to confirm identity -> sets `file_presence = Relocated` and updates `final_path`), or click **Re-Download** to queue a fresh copy from `original_url`.
