//! Audited `blake3::hazmat` Merkle subtree folding module.
//!
//! All `blake3::hazmat` usage in `EASY DOWNLOAD` is strictly confined to this
//! module. Each `1 MiB` (`2^10` BLAKE3 chunks) aligned block produces a 32-byte
//! subtree [`blake3::hazmat::ChainingValue`] that folds in RAM in `< 1 ms` to
//! the exact standard `blake3::hash()` with zero full-file disk re-read.

use blake3::hazmat::{
    ChainingValue, HasherExt as _, Mode, merge_subtrees_non_root, merge_subtrees_root,
};
use dm_core::error::StorageError;

/// Exact power-of-two BLAKE3 subtree block size (`1 MiB` = `1024 * 1024` = `2^10` chunks).
pub const MERKLE_BLOCK_SIZE: usize = 1_048_576;
pub const MERKLE_BLOCK_SIZE_U64: u64 = 1_048_576;

/// Creates a streaming [`blake3::Hasher`] positioned at `block_index * 1 MiB`
/// so aligned block chaining values are computed directly in RAM without any
/// full-block disk read-back.
pub fn new_block_hasher(block_index: u64) -> Result<blake3::Hasher, StorageError> {
    let input_offset = block_index
        .checked_mul(MERKLE_BLOCK_SIZE_U64)
        .ok_or_else(|| StorageError::Io("merkle block offset overflow".to_owned()))?;
    let mut hasher = blake3::Hasher::new();
    hasher.set_input_offset(input_offset);
    Ok(hasher)
}

/// Finalizes a streaming block [`blake3::Hasher`] as a non-root 32-byte
/// BLAKE3 subtree chaining value.
pub fn finalize_block_hasher_cv(hasher: &blake3::Hasher) -> ChainingValue {
    hasher.finalize_non_root()
}

/// Computes the 32-byte BLAKE3 subtree chaining value for an aligned `1 MiB`
/// block (or the final non-empty partial tail block of a multi-block file).
///
/// Requires `1 <= data.len() <= 1 MiB`.
pub fn hash_block_chaining_value(
    block_index: u64,
    data: &[u8],
) -> Result<ChainingValue, StorageError> {
    if data.is_empty() || data.len() > MERKLE_BLOCK_SIZE {
        return Err(StorageError::Io(format!(
            "invalid merkle block length {} for block {block_index} (must be 1..={MERKLE_BLOCK_SIZE})",
            data.len()
        )));
    }

    let input_offset = block_index
        .checked_mul(MERKLE_BLOCK_SIZE_U64)
        .ok_or_else(|| StorageError::Io("merkle block offset overflow".to_owned()))?;

    let mut hasher = blake3::Hasher::new();
    hasher.set_input_offset(input_offset);
    hasher.update(data);
    Ok(hasher.finalize_non_root())
}

/// Computes the exact standard BLAKE3 root hash for files `<= 1 MiB` (0 or 1 block).
///
/// Single-block files MUST finalize directly via `blake3::Hasher::finalize()`
/// and MUST NEVER call `merge_subtrees_root` on a single child.
pub fn hash_single_block_file(data: &[u8]) -> Result<blake3::Hash, StorageError> {
    if data.len() > MERKLE_BLOCK_SIZE {
        return Err(StorageError::Io(format!(
            "hash_single_block_file called with {} bytes (> {MERKLE_BLOCK_SIZE})",
            data.len()
        )));
    }
    Ok(blake3::hash(data))
}

/// Folds ordered `1 MiB` block chaining values (`cv_0..cv_{M-1}`) for a
/// multi-block file (`total_len > 1 MiB`, `M >= 2`) into the exact standard
/// `blake3::Hash` in RAM (`< 1 ms`, zero disk I/O) using BLAKE3's power-of-two
/// binary stack reducer.
pub fn fold_chaining_values(
    total_len: u64,
    block_cvs: &[ChainingValue],
) -> Result<blake3::Hash, StorageError> {
    if total_len <= MERKLE_BLOCK_SIZE_U64 {
        return Err(StorageError::Io(format!(
            "fold_chaining_values requires total_len > 1 MiB (got {total_len}); use hash_single_block_file"
        )));
    }

    let expected_blocks = usize::try_from(total_len.div_ceil(MERKLE_BLOCK_SIZE_U64))
        .map_err(|_| StorageError::Io("block count exceeds usize".to_owned()))?;
    if block_cvs.len() != expected_blocks || block_cvs.len() < 2 {
        return Err(StorageError::Io(format!(
            "merkle fold block count mismatch: expected {expected_blocks} (>= 2), got {}",
            block_cvs.len()
        )));
    }

    let m = block_cvs.len();
    let mut stack: Vec<ChainingValue> = Vec::with_capacity(64);

    // 1. Push every full 1 MiB block strictly before the final block, eagerly
    //    merging completed power-of-two left subtrees.
    for (i, &cv) in block_cvs[..m - 1].iter().enumerate() {
        stack.push(cv);
        let mut merges = (i + 1).trailing_zeros();
        while merges > 0 {
            let right = stack
                .pop()
                .ok_or_else(|| StorageError::Io("merkle stack underflow (right)".to_owned()))?;
            let left = stack
                .pop()
                .ok_or_else(|| StorageError::Io("merkle stack underflow (left)".to_owned()))?;
            stack.push(merge_subtrees_non_root(&left, &right, Mode::Hash));
            merges -= 1;
        }
    }

    // 2. Push the final block (full or partial tail) without eager merging.
    stack.push(block_cvs[m - 1]);

    // 3. Drain remaining unbalanced right-hand subtrees right-to-left until
    //    only the top-level (left, right) root children remain.
    while stack.len() > 2 {
        let right = stack
            .pop()
            .ok_or_else(|| StorageError::Io("merkle drain underflow (right)".to_owned()))?;
        let left = stack
            .pop()
            .ok_or_else(|| StorageError::Io("merkle drain underflow (left)".to_owned()))?;
        stack.push(merge_subtrees_non_root(&left, &right, Mode::Hash));
    }

    // 4. Produce the final root hash from the top two children.
    let right = stack
        .pop()
        .ok_or_else(|| StorageError::Io("merkle root underflow (right)".to_owned()))?;
    let left = stack
        .pop()
        .ok_or_else(|| StorageError::Io("merkle root underflow (left)".to_owned()))?;

    Ok(merge_subtrees_root(&left, &right, Mode::Hash))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn compute_via_out_of_order_merkle(data: &[u8], reverse_order: bool) -> blake3::Hash {
        if data.len() <= MERKLE_BLOCK_SIZE {
            return hash_single_block_file(data).expect("single-block hash");
        }
        let num_blocks = data.len().div_ceil(MERKLE_BLOCK_SIZE);
        let mut indices: Vec<usize> = (0..num_blocks).collect();
        if reverse_order {
            indices.reverse();
        } else {
            // Deterministic pseudo-shuffled out-of-order arrival: odds then evens.
            indices.sort_by_key(|&i| (i % 2, num_blocks - i));
        }

        let mut cvs = vec![[0u8; 32]; num_blocks];
        for idx in indices {
            let start = idx * MERKLE_BLOCK_SIZE;
            let end = (start + MERKLE_BLOCK_SIZE).min(data.len());
            cvs[idx] = hash_block_chaining_value(idx as u64, &data[start..end])
                .expect("block chaining value");
        }

        fold_chaining_values(data.len() as u64, &cvs).expect("fold chaining values")
    }

    #[test]
    fn exact_edge_sizes_match_standard_blake3_bit_for_bit() {
        let edge_sizes: &[usize] = &[
            0,
            1,
            1023,
            1024,
            1025,
            MERKLE_BLOCK_SIZE - 1,
            MERKLE_BLOCK_SIZE,
            MERKLE_BLOCK_SIZE + 1,
            2 * MERKLE_BLOCK_SIZE,
            3 * MERKLE_BLOCK_SIZE + 137,
            4 * MERKLE_BLOCK_SIZE,
            5 * MERKLE_BLOCK_SIZE + 7,
            7 * MERKLE_BLOCK_SIZE + 99,
            8 * MERKLE_BLOCK_SIZE,
        ];

        for &size in edge_sizes {
            let data: Vec<u8> = (0..size)
                .map(|i| u8::try_from((i.wrapping_mul(31).wrapping_add(17)) & 0xFF).unwrap_or(0))
                .collect();
            let expected = blake3::hash(&data);
            let actual_rev = compute_via_out_of_order_merkle(&data, true);
            let actual_shuf = compute_via_out_of_order_merkle(&data, false);
            assert_eq!(actual_rev, expected, "mismatch (reverse) for size {size}");
            assert_eq!(actual_shuf, expected, "mismatch (shuffled) for size {size}");
        }
    }

    #[test]
    fn fold_rejects_single_block_and_mismatched_lengths() {
        assert!(fold_chaining_values(MERKLE_BLOCK_SIZE_U64, &[[0u8; 32]]).is_err());
        assert!(fold_chaining_values(2 * MERKLE_BLOCK_SIZE_U64, &[[0u8; 32]]).is_err());
        assert!(hash_block_chaining_value(0, &[]).is_err());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(16))]

        #[test]
        fn random_multi_mib_out_of_order_files_match_standard_blake3(
            size in (MERKLE_BLOCK_SIZE + 1)..=(12 * MERKLE_BLOCK_SIZE),
            seed in any::<u8>(),
        ) {
            let mut data = vec![0u8; size];
            for (idx, byte) in data.iter_mut().enumerate() {
                *byte = seed.wrapping_add(u8::try_from(idx & 0xFF).unwrap_or(0));
            }
            let expected = blake3::hash(&data);
            let actual = compute_via_out_of_order_merkle(&data, seed % 2 == 0);
            prop_assert_eq!(actual, expected);
        }
    }
}
