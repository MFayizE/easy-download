use std::fs::{self, File};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use dm_core::scheduler::BLOCK_SIZE;
use dm_db::RecoveryHooks;
use dm_platform::OriginMetadata;
use dm_storage::merkle::{fold_chaining_values, hash_block_chaining_value};

/// Production `W1–W6` startup crash-recovery hooks wiring `dm-db` cleanly to
/// `dm-storage` (`blake3::hazmat` block CV verification & folding) and
/// `dm-platform` (CRLF-safe OS MOTW & non-clobbering atomic rename).
#[derive(Debug, Default, Clone, Copy)]
pub struct StorageRecoveryHooks;

impl RecoveryHooks for StorageRecoveryHooks {
    fn file_len(&self, path: &Path) -> Option<u64> {
        fs::metadata(path).ok().map(|m| m.len())
    }

    fn verify_block_cv(&self, path: &Path, block_index: u64, expected_cv: [u8; 32]) -> bool {
        let Ok(file) = File::open(path) else {
            return false;
        };
        let Ok(meta) = file.metadata() else {
            return false;
        };
        let file_len = meta.len();
        let offset = block_index.saturating_mul(BLOCK_SIZE);
        if offset >= file_len {
            return false;
        }
        let read_len = usize::try_from((file_len - offset).min(BLOCK_SIZE)).unwrap_or(0);
        if read_len == 0 {
            return false;
        }
        let mut buf = vec![0u8; read_len];
        let Ok(n) = dm_platform::read_at_offset(&file, offset, &mut buf) else {
            return false;
        };
        buf.truncate(n);
        if buf.is_empty() {
            return false;
        }

        if file_len <= BLOCK_SIZE && block_index == 0 {
            *blake3::hash(&buf).as_bytes() == expected_cv
        } else {
            hash_block_chaining_value(block_index, &buf).is_ok_and(|cv| cv == expected_cv)
        }
    }

    fn verify_finalized_file(
        &self,
        final_path: &Path,
        total_bytes: Option<u64>,
        expected_blake3: &str,
        stored_cvs: &[(u64, [u8; 32])],
    ) -> bool {
        let Ok(meta) = fs::metadata(final_path) else {
            return false;
        };
        let actual_len = meta.len();
        if let Some(expected_len) = total_bytes
            && actual_len != expected_len
        {
            return false;
        }

        // Fast path: if we have all 1 MiB block CVs for a multi-block file, spot-check
        // Block 0 and the tail block against disk and fold in < 1 ms without full re-read.
        if actual_len > BLOCK_SIZE {
            let expected_blocks = usize::try_from(actual_len.div_ceil(BLOCK_SIZE)).unwrap_or(0);
            if stored_cvs.len() == expected_blocks && expected_blocks >= 2 {
                let first_ok = self.verify_block_cv(final_path, 0, stored_cvs[0].1);
                let last_idx = (expected_blocks - 1) as u64;
                let last_ok =
                    self.verify_block_cv(final_path, last_idx, stored_cvs[expected_blocks - 1].1);
                if first_ok && last_ok {
                    let cvs: Vec<[u8; 32]> = stored_cvs.iter().map(|(_, cv)| *cv).collect();
                    if let Ok(folded) = fold_chaining_values(actual_len, &cvs) {
                        return folded
                            .to_hex()
                            .as_str()
                            .eq_ignore_ascii_case(expected_blake3);
                    }
                }
                return false;
            }
        }

        // Streaming fallback (small files <= 1 MiB or when stored CVs were pruned).
        let Ok(mut file) = File::open(final_path) else {
            return false;
        };
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match std::io::Read::read(&mut file, &mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    hasher.update(&buf[..n]);
                }
                Err(_) => return false,
            }
        }
        hasher
            .finalize()
            .to_hex()
            .as_str()
            .eq_ignore_ascii_case(expected_blake3)
    }

    fn apply_motw_and_rename(
        &self,
        temp_path: &Path,
        final_path: &Path,
        host_url: &str,
        referrer_url: Option<&str>,
    ) -> Result<(), String> {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let motw = OriginMetadata {
            host_url: host_url.to_owned(),
            referrer_url: referrer_url.map(ToOwned::to_owned),
            timestamp_secs: now_secs,
        };
        let _ = dm_platform::apply_motw(temp_path, &motw);
        dm_platform::rename_noreplace(temp_path, final_path).map_err(|e| e.to_string())?;
        dm_platform::sync_parent_dir(final_path).map_err(|e| e.to_string())
    }
}
