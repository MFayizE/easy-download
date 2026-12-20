//! Multi-volume archive completeness detection (`.7z.001..NNN` and `.part1.rar`).

use std::path::{Path, PathBuf};

/// Detected multi-volume archive set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiVolumeSet {
    /// Sorted list of volume paths present on disk starting from volume 1.
    pub parts: Vec<PathBuf>,
    /// True when the sequence appears incomplete (e.g. `.7z.001` exists with no `.7z.002`).
    pub missing_part: Option<String>,
}

/// Inspects `path` for split-volume naming patterns (`.7z.001` / `.7z.002`, `.part1.rar`).
///
/// Returns `Ok(None)` for ordinary single-file archives.
/// Returns `Ok(Some(set))` when `path` is part of a split set.
pub fn inspect_multivolume(path: &Path) -> Option<MultiVolumeSet> {
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    let parent = path.parent()?;

    // Pattern 1: `<base>.7z.<digits>` (e.g. `backup.7z.001`, `backup.7z.002`)
    if let Some(pos) = lower.rfind(".7z.") {
        let digits = &name[pos + 4..];
        if digits.len() >= 3 && digits.bytes().all(|b| b.is_ascii_digit()) {
            let base = &name[..pos + 4];
            let width = digits.len();
            let mut parts = Vec::new();
            let mut idx: u32 = 1;
            let first_path = parent.join(format!("{base}{idx:0width$}"));
            if !first_path.is_file() {
                return Some(MultiVolumeSet {
                    parts,
                    missing_part: Some(format!("{base}{idx:0width$}")),
                });
            }
            while idx <= 9999 {
                let candidate = parent.join(format!("{base}{idx:0width$}"));
                if !candidate.is_file() {
                    break;
                }
                parts.push(candidate);
                idx = idx.saturating_add(1);
            }
            // A `.7z.001` archive is inherently multi-volume: if only part 1 exists,
            // refuse premature extraction because `.7z.002` has not finished yet.
            let missing_part = if parts.len() < 2 {
                Some(format!("{base}{:0width$}", 2))
            } else {
                None
            };
            return Some(MultiVolumeSet {
                parts,
                missing_part,
            });
        }
    }

    // Pattern 2: `<base>.part<N>.rar` (ready for M4.2 external `.rar` sidecar bridge).
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("rar"))
        && let Some(pos) = lower.rfind(".part")
    {
        let num_str = &name[pos + 5..name.len() - 4];
        if !num_str.is_empty() && num_str.bytes().all(|b| b.is_ascii_digit()) {
            let base = &name[..pos + 5];
            let width = if num_str.starts_with('0') {
                num_str.len()
            } else {
                1
            };
            let mut parts = Vec::new();
            let mut idx: u32 = 1;
            let first_path = parent.join(format!("{base}{idx:0width$}.rar"));
            if !first_path.is_file() {
                return Some(MultiVolumeSet {
                    parts,
                    missing_part: Some(format!("{base}{idx:0width$}.rar")),
                });
            }
            while idx <= 9999 {
                let candidate = parent.join(format!("{base}{idx:0width$}.rar"));
                if !candidate.is_file() {
                    break;
                }
                parts.push(candidate);
                idx = idx.saturating_add(1);
            }
            let missing_part = if parts.len() < 2 {
                Some(format!("{base}{:0width$}.rar", 2))
            } else {
                None
            };
            return Some(MultiVolumeSet {
                parts,
                missing_part,
            });
        }
    }

    None
}
