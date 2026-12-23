use std::path::Path;

use dm_core::error::DbError;
use dm_core::scheduler::BLOCK_SIZE;
use rusqlite::{Connection, TransactionBehavior, params};

use crate::migrations::now_epoch_ms;

/// Dependency-inverted OS/storage hooks injected into `dm-db` crash recovery
/// so `dm-db` remains strictly decoupled from `dm-storage`.
pub trait RecoveryHooks: Send + Sync {
    /// Returns the actual on-disk byte length of `path`, or `None` if absent.
    fn file_len(&self, path: &Path) -> Option<u64>;

    /// Verifies that block `block_index` on `path` matches `expected_cv`
    /// (`blake3::hazmat` chaining value for multi-block files or standard hash
    /// for single-block files).
    fn verify_block_cv(&self, path: &Path, block_index: u64, expected_cv: [u8; 32]) -> bool;

    /// Verifies `final_path` integrity during `W5` post-rename reconciliation
    /// using the mandatory pre-rename persisted `computed_blake3` and optional
    /// stored block chaining values.
    fn verify_finalized_file(
        &self,
        final_path: &Path,
        total_bytes: Option<u64>,
        expected_blake3: &str,
        stored_cvs: &[(u64, [u8; 32])],
    ) -> bool;

    /// Re-applies MOTW idempotently and executes non-clobbering atomic rename
    /// during `W4` pre-rename `Finalizing` recovery.
    fn apply_motw_and_rename(
        &self,
        temp_path: &Path,
        final_path: &Path,
        host_url: &str,
        referrer_url: Option<&str>,
    ) -> Result<(), String>;
}

/// Summary report returned by startup `W1–W5` reconciliation.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Downloads cleanly rolled back to last verified `1 MiB` block & paused (`W1–W3`).
    pub paused_recovered: Vec<String>,
    /// Downloads whose pre-rename `Finalizing` was finished cleanly (`W4`).
    pub finalized_from_temp: Vec<String>,
    /// Downloads whose post-rename `Finalizing` was committed cleanly (`W5`).
    pub reconciled_completed: Vec<String>,
    /// Downloads transitioned to `Failed(LocalFileCorrupted)` due to missing/unrecoverable data.
    pub marked_corrupted: Vec<String>,
    /// Number of invalid `download_block_hashes` rows pruned during rollback.
    pub rolled_back_blocks: usize,
}

/// Result of auditing a paused download's `.ddpart` file (`W6`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartialAuditResult {
    /// All stored block chaining values matched disk bytes.
    Healthy,
    /// One or more blocks were corrupted or truncated; invalid blocks rolled back.
    RolledBack { invalid_blocks: usize },
    /// `.ddpart` file is missing or completely unreadable on disk.
    MissingPartialFile,
}

struct RecoveryCandidate {
    id: String,
    state: String,
    original_url: String,
    referrer_url: Option<String>,
    temp_path: Option<String>,
    final_path: Option<String>,
    total_bytes: Option<u64>,
    computed_blake3: Option<String>,
}

/// Runs deterministic startup crash-consistency reconciliation (`W1–W5`)
/// across all rows where `dirty = 1` or `state IN ('Running','Probing','Verifying','Finalizing')`.
pub fn reconcile_on_startup(
    conn: &mut Connection,
    hooks: &dyn RecoveryHooks,
) -> Result<RecoveryReport, DbError> {
    let mut report = RecoveryReport::default();
    let candidates = load_recovery_candidates(conn)?;

    for cand in candidates {
        // A native stream job reports `Finalizing` while it assembles, before there is a hash to
        // promise. Such a row is interrupted work, not a finished file waiting for its rename.
        let assembling = cand.computed_blake3.is_none() && has_stream_segments(conn, &cand.id)?;
        if cand.state == "Finalizing" && !assembling {
            reconcile_finalizing_row(conn, &cand, hooks, &mut report)?;
        } else {
            reconcile_active_or_dirty_row(conn, &cand, hooks, &mut report)?;
        }
    }

    Ok(report)
}

/// Audits a paused download's `.ddpart` against all stored `download_block_hashes`
/// rows (`W6`: external truncation or bit-flip corruption detection).
pub fn audit_partial_file(
    conn: &mut Connection,
    download_id: &str,
    hooks: &dyn RecoveryHooks,
) -> Result<PartialAuditResult, DbError> {
    let (temp_path, _total_bytes): (Option<String>, Option<i64>) = conn
        .query_row(
            "SELECT temp_path, total_bytes FROM downloads WHERE id = ?1",
            params![download_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| DbError::NotFound(download_id.to_owned()))?;

    let Some(temp_str) = temp_path else {
        return Ok(PartialAuditResult::MissingPartialFile);
    };
    let temp = Path::new(&temp_str);
    let Some(actual_len) = hooks.file_len(temp) else {
        return Ok(PartialAuditResult::MissingPartialFile);
    };

    let block_cvs = load_block_cvs(conn, download_id)?;
    let mut bad_blocks: Vec<u64> = Vec::new();
    for (block_idx, cv) in block_cvs {
        let block_start = block_idx.saturating_mul(BLOCK_SIZE);
        if block_start >= actual_len || !hooks.verify_block_cv(temp, block_idx, cv) {
            bad_blocks.push(block_idx);
        }
    }

    if bad_blocks.is_empty() {
        return Ok(PartialAuditResult::Healthy);
    }

    let now = now_epoch_ms();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;

    // Surgically roll back ONLY segments whose verified range contains a corrupted block,
    // preserving valid blocks in unaffected segments and pruning rolled-back block hashes.
    let segments = load_segments(&tx, download_id)?;
    let mut rolled_back_hashes = bad_blocks.clone();
    for (seg_id, start, _end, verified_cursor) in segments {
        if verified_cursor <= start {
            continue;
        }
        let first_seg_block = start / BLOCK_SIZE;
        let last_seg_block = (verified_cursor - 1) / BLOCK_SIZE;
        if let Some(&min_bad_in_seg) = bad_blocks
            .iter()
            .filter(|&&b| b >= first_seg_block && b <= last_seg_block)
            .min()
        {
            let new_cursor = min_bad_in_seg.saturating_mul(BLOCK_SIZE).max(start);
            tx.execute(
                "UPDATE segments
                 SET verified_cursor = ?3, state = 'Pending', updated_at = ?4
                 WHERE download_id = ?1 AND segment_id = ?2",
                params![
                    download_id,
                    i64::from(seg_id),
                    i64::try_from(new_cursor).unwrap_or(i64::MAX),
                    now
                ],
            )
            .map_err(|e| DbError::Backend(e.to_string()))?;
            for idx in min_bad_in_seg..=last_seg_block {
                rolled_back_hashes.push(idx);
            }
        }
    }

    rolled_back_hashes.sort_unstable();
    rolled_back_hashes.dedup();
    for bad_idx in &rolled_back_hashes {
        tx.execute(
            "DELETE FROM download_block_hashes WHERE download_id = ?1 AND block_index = ?2",
            params![download_id, i64::try_from(*bad_idx).unwrap_or(i64::MAX)],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    }

    let recomputed_downloaded = compute_verified_downloaded_bytes(&tx, download_id)?;
    tx.execute(
        "UPDATE downloads
         SET downloaded_bytes = ?2, state = 'Failed', error_code = 'LOCAL_FILE_CORRUPTED',
             error_message = ?3, dirty = 0, updated_at = ?4
         WHERE id = ?1",
        params![
            download_id,
            i64::try_from(recomputed_downloaded).unwrap_or(i64::MAX),
            format!(
                "{} corrupted/truncated block(s) detected in .ddpart",
                bad_blocks.len()
            ),
            now
        ],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;

    tx.commit().map_err(|e| DbError::Backend(e.to_string()))?;
    Ok(PartialAuditResult::RolledBack {
        invalid_blocks: bad_blocks.len(),
    })
}

fn reconcile_finalizing_row(
    conn: &mut Connection,
    cand: &RecoveryCandidate,
    hooks: &dyn RecoveryHooks,
    report: &mut RecoveryReport,
) -> Result<(), DbError> {
    let temp_exists = cand
        .temp_path
        .as_deref()
        .is_some_and(|p| hooks.file_len(Path::new(p)).is_some());
    let final_exists = cand
        .final_path
        .as_deref()
        .is_some_and(|p| hooks.file_len(Path::new(p)).is_some());
    let stored_cvs = load_block_cvs(conn, &cand.id)?;
    let now = now_epoch_ms();

    // W5: Crash AFTER atomic rename, BEFORE DB `Completed` commit.
    if !temp_exists && final_exists {
        return reconcile_w5_post_rename(conn, cand, hooks, &stored_cvs, now, report);
    }

    // W4: Crash AFTER sync_data/MOTW, BEFORE atomic rename.
    if temp_exists && !final_exists {
        return reconcile_w4_pre_rename(conn, cand, hooks, &stored_cvs, now, report);
    }

    mark_corrupted(
        conn,
        &cand.id,
        "Finalizing row has ambiguous or missing .ddpart and final_path",
        now,
    )?;
    report.marked_corrupted.push(cand.id.clone());
    Ok(())
}

fn reconcile_w5_post_rename(
    conn: &mut Connection,
    cand: &RecoveryCandidate,
    hooks: &dyn RecoveryHooks,
    stored_cvs: &[(u64, [u8; 32])],
    now: i64,
    report: &mut RecoveryReport,
) -> Result<(), DbError> {
    let Some(final_str) = cand.final_path.as_deref() else {
        return Ok(());
    };
    let Some(expected_b3) = cand.computed_blake3.as_deref() else {
        mark_corrupted(
            conn,
            &cand.id,
            "Finalizing row missing mandatory pre-rename computed_blake3",
            now,
        )?;
        report.marked_corrupted.push(cand.id.clone());
        return Ok(());
    };

    if hooks.verify_finalized_file(
        Path::new(final_str),
        cand.total_bytes,
        expected_b3,
        stored_cvs,
    ) {
        let size = hooks.file_len(Path::new(final_str)).unwrap_or(0);
        mark_completed_in_tx(conn, &cand.id, final_str, size, expected_b3, now)?;
        report.reconciled_completed.push(cand.id.clone());
    } else {
        mark_corrupted(
            conn,
            &cand.id,
            "Finalized file failed W5 integrity verification against computed_blake3",
            now,
        )?;
        report.marked_corrupted.push(cand.id.clone());
    }
    Ok(())
}

fn reconcile_w4_pre_rename(
    conn: &mut Connection,
    cand: &RecoveryCandidate,
    hooks: &dyn RecoveryHooks,
    stored_cvs: &[(u64, [u8; 32])],
    now: i64,
    report: &mut RecoveryReport,
) -> Result<(), DbError> {
    let (Some(temp_str), Some(final_str), Some(expected_b3)) = (
        cand.temp_path.as_deref(),
        cand.final_path.as_deref(),
        cand.computed_blake3.as_deref(),
    ) else {
        mark_corrupted(
            conn,
            &cand.id,
            "Finalizing W4 row missing temp_path, final_path, or computed_blake3",
            now,
        )?;
        report.marked_corrupted.push(cand.id.clone());
        return Ok(());
    };

    let temp_path = Path::new(temp_str);
    let final_path = Path::new(final_str);
    if !hooks.verify_finalized_file(temp_path, cand.total_bytes, expected_b3, stored_cvs) {
        mark_corrupted(
            conn,
            &cand.id,
            "Partial .ddpart failed W4 verification prior to rename",
            now,
        )?;
        report.marked_corrupted.push(cand.id.clone());
        return Ok(());
    }

    match hooks.apply_motw_and_rename(
        temp_path,
        final_path,
        &cand.original_url,
        cand.referrer_url.as_deref(),
    ) {
        Ok(()) => {
            let size = hooks.file_len(final_path).unwrap_or(0);
            mark_completed_in_tx(conn, &cand.id, final_str, size, expected_b3, now)?;
            report.finalized_from_temp.push(cand.id.clone());
        }
        Err(reason) => {
            mark_corrupted(
                conn,
                &cand.id,
                &format!("W4 finalize rename failed: {reason}"),
                now,
            )?;
            report.marked_corrupted.push(cand.id.clone());
        }
    }
    Ok(())
}

fn reconcile_active_or_dirty_row(
    conn: &mut Connection,
    cand: &RecoveryCandidate,
    hooks: &dyn RecoveryHooks,
    report: &mut RecoveryReport,
) -> Result<(), DbError> {
    let now = now_epoch_ms();
    let segments = load_segments(conn, &cand.id)?;
    let cvs = load_block_cvs(conn, &cand.id)?;
    let cv_map: std::collections::BTreeMap<u64, [u8; 32]> = cvs.into_iter().collect();

    let mut invalid_blocks: Vec<u64> = Vec::new();
    let mut updated_segments: Vec<(u32, u64)> = Vec::new();

    let mut clear_all_hashes = false;
    if let Some(ref temp_str) = cand.temp_path {
        let temp = Path::new(temp_str);
        let actual_len = hooks.file_len(temp);

        for (seg_id, start, _end, verified_cursor) in segments {
            let mut new_cursor = verified_cursor;
            if verified_cursor > start {
                match actual_len {
                    None => {
                        new_cursor = start;
                        clear_all_hashes = true;
                    }
                    Some(file_len) => {
                        // Walk backwards from `verified_cursor` until a valid 1 MiB
                        // checkpointed block is verified (or segment reaches `start`),
                        // preventing multi-block crash/truncation corruption (W3).
                        while new_cursor > start {
                            let last_block_idx = (new_cursor - 1) / BLOCK_SIZE;
                            let block_start = last_block_idx.saturating_mul(BLOCK_SIZE);
                            let valid = block_start < file_len
                                && cv_map.get(&last_block_idx).is_some_and(|cv| {
                                    hooks.verify_block_cv(temp, last_block_idx, *cv)
                                });
                            if valid {
                                break;
                            }
                            invalid_blocks.push(last_block_idx);
                            new_cursor = block_start.max(start);
                        }
                    }
                }
            }
            updated_segments.push((seg_id, new_cursor));
        }
    } else {
        clear_all_hashes = true;
        for (seg_id, start, _end, _vc) in segments {
            updated_segments.push((seg_id, start));
        }
    }

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;

    if clear_all_hashes {
        let pruned = tx
            .execute(
                "DELETE FROM download_block_hashes WHERE download_id = ?1",
                params![cand.id],
            )
            .map_err(|e| DbError::Backend(e.to_string()))?;
        report.rolled_back_blocks += pruned;
    } else {
        invalid_blocks.sort_unstable();
        invalid_blocks.dedup();
        for bad_idx in &invalid_blocks {
            tx.execute(
                "DELETE FROM download_block_hashes WHERE download_id = ?1 AND block_index = ?2",
                params![cand.id, i64::try_from(*bad_idx).unwrap_or(i64::MAX)],
            )
            .map_err(|e| DbError::Backend(e.to_string()))?;
        }
    }

    for (seg_id, new_cursor) in updated_segments {
        tx.execute(
            "UPDATE segments
             SET verified_cursor = ?3, state = CASE WHEN ?3 >= end_offset THEN 'Done' ELSE 'Pending' END,
                 updated_at = ?4
             WHERE download_id = ?1 AND segment_id = ?2",
            params![
                cand.id,
                i64::from(seg_id),
                i64::try_from(new_cursor).unwrap_or(i64::MAX),
                now
            ],
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    }

    let downloaded = compute_verified_downloaded_bytes(&tx, &cand.id)?;
    tx.execute(
        "UPDATE downloads
         SET state = 'Paused', downloaded_bytes = ?2, dirty = 0, updated_at = ?3
         WHERE id = ?1",
        params![cand.id, i64::try_from(downloaded).unwrap_or(i64::MAX), now],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;

    tx.commit().map_err(|e| DbError::Backend(e.to_string()))?;

    report.rolled_back_blocks += invalid_blocks.len();
    report.paused_recovered.push(cand.id.clone());
    Ok(())
}

fn load_recovery_candidates(conn: &Connection) -> Result<Vec<RecoveryCandidate>, DbError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, state, original_url, referrer_url, temp_path, final_path, total_bytes, computed_blake3
             FROM downloads
             WHERE dirty = 1 OR state IN ('Running','Probing','Verifying','Finalizing')",
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let rows = stmt
        .query_map([], |row| {
            let total_opt: Option<i64> = row.get(6)?;
            Ok(RecoveryCandidate {
                id: row.get(0)?,
                state: row.get(1)?,
                original_url: row.get(2)?,
                referrer_url: row.get(3)?,
                temp_path: row.get(4)?,
                final_path: row.get(5)?,
                total_bytes: total_opt.and_then(|v| u64::try_from(v).ok()),
                computed_blake3: row.get(7)?,
            })
        })
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| DbError::Backend(e.to_string()))?);
    }
    Ok(out)
}

fn load_segments(
    conn: &Connection,
    download_id: &str,
) -> Result<Vec<(u32, u64, u64, u64)>, DbError> {
    let mut stmt = conn
        .prepare(
            "SELECT segment_id, start_offset, end_offset, verified_cursor
             FROM segments WHERE download_id = ?1 ORDER BY segment_id ASC",
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let rows = stmt
        .query_map(params![download_id], |row| {
            let seg_id: i64 = row.get(0)?;
            let start: i64 = row.get(1)?;
            let end: i64 = row.get(2)?;
            let cursor: i64 = row.get(3)?;
            Ok((
                u32::try_from(seg_id).unwrap_or(0),
                u64::try_from(start).unwrap_or(0),
                u64::try_from(end).unwrap_or(0),
                u64::try_from(cursor).unwrap_or(0),
            ))
        })
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| DbError::Backend(e.to_string()))?);
    }
    Ok(out)
}

pub(crate) fn load_block_cvs(
    conn: &Connection,
    download_id: &str,
) -> Result<Vec<(u64, [u8; 32])>, DbError> {
    let mut stmt = conn
        .prepare(
            "SELECT block_index, blake3_cv
             FROM download_block_hashes
             WHERE download_id = ?1
             ORDER BY block_index ASC",
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let rows = stmt
        .query_map(params![download_id], |row| {
            let idx: i64 = row.get(0)?;
            let blob: Vec<u8> = row.get(1)?;
            Ok((idx, blob))
        })
        .map_err(|e| DbError::Backend(e.to_string()))?;

    let mut out = Vec::new();
    for r in rows {
        let (idx, blob) = r.map_err(|e| DbError::Backend(e.to_string()))?;
        let cv: [u8; 32] = blob
            .try_into()
            .map_err(|_| DbError::Corrupted("blake3_cv blob length != 32".to_owned()))?;
        out.push((u64::try_from(idx).unwrap_or(0), cv));
    }
    Ok(out)
}

fn has_stream_segments(conn: &Connection, download_id: &str) -> Result<bool, DbError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM stream_segments WHERE download_id = ?1)",
        params![download_id],
        |row| row.get(0),
    )
    .map_err(|e| DbError::Backend(e.to_string()))
}

fn compute_verified_downloaded_bytes(conn: &Connection, download_id: &str) -> Result<u64, DbError> {
    let sum: i64 = conn
        .query_row(
            "SELECT (SELECT COALESCE(SUM(MAX(0, verified_cursor - start_offset)), 0)
                     FROM segments WHERE download_id = ?1)
                  + (SELECT COALESCE(SUM(bytes), 0) FROM stream_segments WHERE download_id = ?1)",
            params![download_id],
            |row| row.get(0),
        )
        .map_err(|e| DbError::Backend(e.to_string()))?;
    Ok(u64::try_from(sum).unwrap_or(0))
}

fn mark_completed_in_tx(
    conn: &mut Connection,
    download_id: &str,
    final_path: &str,
    total_bytes: u64,
    computed_blake3: &str,
    now: i64,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    let total_i64 = i64::try_from(total_bytes).unwrap_or(i64::MAX);
    tx.execute(
        "UPDATE downloads
         SET state = 'Completed', final_path = ?2, total_bytes = ?3,
             downloaded_bytes = ?3, computed_blake3 = ?4, file_presence = 'Present',
             dirty = 0, error_code = NULL, error_message = NULL,
             completed_at = ?5, updated_at = ?5
         WHERE id = ?1",
        params![download_id, final_path, total_i64, computed_blake3, now],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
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
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}

fn mark_corrupted(
    conn: &mut Connection,
    download_id: &str,
    message: &str,
    now: i64,
) -> Result<(), DbError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.execute(
        "UPDATE downloads
         SET state = 'Failed', error_code = 'LOCAL_FILE_CORRUPTED',
             error_message = ?2, dirty = 0, updated_at = ?3
         WHERE id = ?1",
        params![download_id, message, now],
    )
    .map_err(|e| DbError::Backend(e.to_string()))?;
    tx.commit().map_err(|e| DbError::Backend(e.to_string()))
}
