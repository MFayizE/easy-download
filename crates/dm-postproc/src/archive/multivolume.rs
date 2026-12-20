//! Multi-volume archive completeness detection (`.7z.001..NNN` and `.part1.rar`).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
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

/// Concatenating `Read + Seek` view across ordered sibling archive volumes
/// (e.g. `.7z.001`, `.7z.002`, `.7z.003`), enabling 100% pure-Rust multi-volume
/// `.7z` extraction without temporary disk concatenation copies.
pub struct ChainedVolumeReader {
    volumes: Vec<(File, u64)>,
    total_len: u64,
    pos: u64,
}

impl ChainedVolumeReader {
    /// Opens all volume paths in order and validates their lengths.
    pub fn open(paths: &[PathBuf]) -> io::Result<Self> {
        if paths.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "volume list must not be empty",
            ));
        }
        let mut volumes = Vec::with_capacity(paths.len());
        let mut total_len = 0u64;
        for p in paths {
            let f = File::open(p)?;
            let len = f.metadata()?.len();
            total_len = total_len.checked_add(len).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "total volume size overflow")
            })?;
            volumes.push((f, len));
        }
        Ok(Self {
            volumes,
            total_len,
            pos: 0,
        })
    }

    pub const fn total_len(&self) -> u64 {
        self.total_len
    }

    fn locate(&self, offset: u64) -> Option<(usize, u64)> {
        let mut cursor = 0u64;
        for (idx, &(_, len)) in self.volumes.iter().enumerate() {
            let end = cursor.saturating_add(len);
            if offset < end {
                return Some((idx, offset - cursor));
            }
            cursor = end;
        }
        None
    }
}

impl Read for ChainedVolumeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.total_len {
            return Ok(0);
        }
        let Some((idx, inner_off)) = self.locate(self.pos) else {
            return Ok(0);
        };
        let (file, len) = &mut self.volumes[idx];
        file.seek(SeekFrom::Start(inner_off))?;
        let remaining = len.saturating_sub(inner_off);
        let to_read = usize::try_from(remaining)
            .unwrap_or(buf.len())
            .min(buf.len());
        let n = file.read(&mut buf[..to_read])?;
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl Seek for ChainedVolumeReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next = match style {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::End(delta) => i128::from(self.total_len) + i128::from(delta),
            SeekFrom::Current(delta) => i128::from(self.pos) + i128::from(delta),
        };
        if next < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid seek to a negative position",
            ));
        }
        let clamped = u64::try_from(next)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek position overflow"))?;
        self.pos = clamped;
        Ok(self.pos)
    }
}
