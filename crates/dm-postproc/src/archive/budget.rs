//! Streaming decompression-bomb accounting and bounded reader (`T16`).

use std::io::{self, Read};

use tokio_util::sync::CancellationToken;

/// Configurable extraction safety limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractLimits {
    /// Hard cap on total uncompressed bytes written across all entries.
    pub max_total_bytes: u64,
    /// Hard cap on total entries (files + directories) extracted.
    pub max_file_count: u64,
    /// Maximum allowed actual ratio (`written_bytes / archive_size`) once
    /// `ratio_grace_bytes` have been written.
    pub max_compression_ratio: u64,
    /// Minimum bytes written before compression-ratio enforcement activates
    /// (prevents false positives on tiny legitimate text archives).
    pub ratio_grace_bytes: u64,
    /// Maximum nesting depth (1 = nested archives are extracted as ordinary files).
    pub max_nesting_depth: u8,
}

impl ExtractLimits {
    /// Locked default limits for an archive of size `archive_size` bytes:
    /// - `max_total_bytes`: `max(64 MiB, min(10 * archive_size, 20 GiB))`
    /// - `max_file_count`: `50_000`
    /// - `max_compression_ratio`: `100:1` after `1 MiB` written
    /// - `max_nesting_depth`: `1`
    pub fn for_archive_size(archive_size: u64) -> Self {
        const MIB_64: u64 = 64 * 1024 * 1024;
        const GIB_20: u64 = 20 * 1024 * 1024 * 1024;
        let scaled = archive_size.saturating_mul(10);
        Self {
            max_total_bytes: scaled.clamp(MIB_64, GIB_20),
            max_file_count: 50_000,
            max_compression_ratio: 100,
            ratio_grace_bytes: 1024 * 1024,
            max_nesting_depth: 1,
        }
    }
}

/// Reason a streaming decompression budget aborted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BombLimitError {
    #[error("archive exceeded maximum total extracted bytes ({limit} B)")]
    MaxTotalBytes { limit: u64 },
    #[error("archive exceeded maximum entry count ({limit})")]
    MaxFileCount { limit: u64 },
    #[error("archive exceeded maximum compression ratio ({max_ratio}:1)")]
    MaxCompressionRatio { max_ratio: u64 },
    #[error("extraction was cancelled")]
    Cancelled,
}

/// Shared cumulative extraction budget measured strictly on actual bytes written.
#[derive(Debug)]
pub struct ExtractBudget {
    archive_size: u64,
    limits: ExtractLimits,
    total_written: u64,
    file_count: u64,
    cancel: Option<CancellationToken>,
}

impl ExtractBudget {
    pub fn new(archive_size: u64, limits: ExtractLimits) -> Self {
        Self {
            archive_size: archive_size.max(1),
            limits,
            total_written: 0,
            file_count: 0,
            cancel: None,
        }
    }

    /// Also stops when `cancel` is cancelled.
    #[must_use]
    pub fn with_cancel(mut self, cancel: Option<CancellationToken>) -> Self {
        self.cancel = cancel;
        self
    }

    fn check_cancelled(&self) -> Result<(), BombLimitError> {
        if self
            .cancel
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(BombLimitError::Cancelled);
        }
        Ok(())
    }

    pub fn record_entry(&mut self) -> Result<(), BombLimitError> {
        self.check_cancelled()?;
        self.file_count = self.file_count.saturating_add(1);
        if self.file_count > self.limits.max_file_count {
            return Err(BombLimitError::MaxFileCount {
                limit: self.limits.max_file_count,
            });
        }
        Ok(())
    }

    pub fn record_bytes(&mut self, delta: u64) -> Result<(), BombLimitError> {
        self.check_cancelled()?;
        self.total_written = self.total_written.saturating_add(delta);
        if self.total_written > self.limits.max_total_bytes {
            return Err(BombLimitError::MaxTotalBytes {
                limit: self.limits.max_total_bytes,
            });
        }
        if self.total_written > self.limits.ratio_grace_bytes {
            let max_by_ratio = self
                .archive_size
                .saturating_mul(self.limits.max_compression_ratio);
            if self.total_written > max_by_ratio {
                return Err(BombLimitError::MaxCompressionRatio {
                    max_ratio: self.limits.max_compression_ratio,
                });
            }
        }
        Ok(())
    }

    pub const fn total_written(&self) -> u64 {
        self.total_written
    }

    pub const fn file_count(&self) -> u64 {
        self.file_count
    }
}

/// Copies all bytes from `reader` into `writer` in fixed `64 KiB` chunks while
/// enforcing `budget` strictly on actual bytes written (never header metadata).
pub fn copy_budgeted<R: Read + ?Sized, W: io::Write + ?Sized>(
    reader: &mut R,
    writer: &mut W,
    budget: &mut ExtractBudget,
) -> Result<u64, CopyBudgetError> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut written = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        budget.record_bytes(n as u64)?;
        writer.write_all(&buf[..n])?;
        written = written.saturating_add(n as u64);
    }
    Ok(written)
}

#[derive(Debug, thiserror::Error)]
pub enum CopyBudgetError {
    #[error(transparent)]
    Bomb(#[from] BombLimitError),
    #[error(transparent)]
    Io(#[from] io::Error),
}
