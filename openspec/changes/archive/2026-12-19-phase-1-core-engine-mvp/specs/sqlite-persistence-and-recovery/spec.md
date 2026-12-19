# Spec Delta: SQLite Persistence, Sanitized FTS5 & Crash Recovery

## Purpose
Provide crash-safe SQLite WAL persistence (`dm-db` via `rusqlite >= 0.44.0` bundling SQLite `3.55.0`), a single-writer actor + read pool, sanitized `< 50 ms` FTS5 permanent history search, proven `W1–W6` crash reconciliation, and true portable mode.

## ADDED Requirements

### Requirement: Single-Writer SQLite WAL Actor and Patched Bundled Engine
`dm-db` SHALL use `rusqlite >= 0.44.0` (`bundled`, SQLite `>= 3.55.0`, fixing `RUSTSEC-2026-0459`) with `WAL`, `synchronous=NORMAL` (opt-in `FULL`), `foreign_keys=ON`, `cache_size=-4000`, `mmap_size=0`, a single-writer actor (`BEGIN IMMEDIATE`, `8 MiB`/`2 s` batched commits), and a `2–4` connection read pool. Plaintext auth headers MUST NOT be stored in `downloads`.

#### Scenario: Concurrent reads and batched checkpoints run without SQLITE_BUSY errors
- **WHEN** 4 active downloads commit `8 MiB` checkpoints while concurrent FTS5 queries run against `50,000` history rows
- **THEN** zero `SQLITE_BUSY` failures SHALL occur and FTS5 p95 query latency MUST remain `< 50 ms`

### Requirement: Ephemeral Auth Header Redaction and Secret Hygiene
Ephemeral `Authorization`, `Cookie`, and `Proxy-Authorization` headers SHALL be wrapped in `Redacted<T>` (printing `[REDACTED]` in `Debug`/`Display`), MUST NEVER be persisted in plaintext inside SQLite `downloads` rows, and MUST be scrubbed from daemon memory upon completion or cancellation.

#### Scenario: Auth and cookie secrets never leak into SQLite or tracing logs
- **WHEN** a download is enqueued and executed with `Authorization: Bearer secret-tok`, `Cookie: sid=topsecret`, and `Proxy-Authorization: Basic c2VjcmV0`
- **THEN** serialized SQLite `downloads` rows and `tracing` log output MUST contain zero occurrences of `secret-tok`, `topsecret`, or `c2VjcmV0`

### Requirement: Deterministic FTS5 Query Sanitizer and Permanent History Ledger
`dm_db::fts::sanitize_fts5_query` SHALL deterministically tokenize, escape `"`, and quote arbitrary user search strings (with prefix `*` matching and `<= 256` chars / `16` terms) before binding to `history_fts MATCH ?`. History records MUST NEVER be auto-purged when finalized files are externally moved or deleted; instead, presence checks mark them `Missing` and `relink` updates them to `Relocated` (verifying `computed_blake3` by default).

#### Scenario: Special-character filename search never causes FTS5 syntax error
- **WHEN** a user searches for `ubuntu-24.04.1-desktop.iso`, `https://cdn.example.com:443`, `foo"bar`, or `NOT OR NEAR`
- **THEN** `history_fts` search MUST return matching results cleanly without throwing `SQLITE_ERROR: fts5: syntax error`

#### Scenario: Externally moved file preserves permanent history and supports relink
- **WHEN** a completed file is moved externally and `relink` is called with the new path
- **THEN** the history record MUST remain searchable in FTS5, verify matching `computed_blake3`, and update `file_presence = Relocated` with the new `final_path`

### Requirement: Block-Aligned Checkpoints and `W1–W6` Crash-Consistency Reconciliation
`verified_cursor` MUST advance ONLY at completed `1 MiB` block boundaries (plus EOF block) after `sync_data(.edpart)`. `computed_blake3` MUST be persisted in the `Verifying -> Finalizing` SQLite transaction BEFORE atomic rename. On `dirty = 1` or `Finalizing` recovery, the reconciler SHALL verify boundary `download_block_hashes` and reconcile `W1–W6` with zero silent corruption and `<= 8–16 MiB` rollback.

#### Scenario: Repeated SIGKILL crash loop produces bit-exact output
- **WHEN** `ezdl-daemon` is hard-killed (`SIGKILL` / `TerminateProcess`) repeatedly during active multi-segment downloads and during `Finalizing`, then restarted and resumed to completion
- **THEN** the finalized file's SHA-256 and BLAKE3 MUST match the reference fixture bit-for-bit with zero silent corruptions and rollback `<= 8–16 MiB` per crash

### Requirement: True Portable Mode Isolation
When `.portable` exists alongside the executable or `--portable <dir>` is passed, `ezdl-daemon` and `ezdl` MUST store SQLite DB, WAL/SHM, config, logs, lockfile, and bearer token exclusively inside `<portable_root>/data/` with zero writes to `%APPDATA%`/`%LOCALAPPDATA%`/`~/.config`.

#### Scenario: Portable mode writes zero files outside portable data root
- **WHEN** `ezdl-daemon --portable <tmp_dir>` runs a full download lifecycle
- **THEN** all DB, config, log, and runtime artifacts MUST reside strictly under `<tmp_dir>/data/` (except Unix `sun_path` > 96-byte fallback socket in `/tmp/ed-<uid>-<hash>/`)
