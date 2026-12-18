use dm_protocol::v1::RefreshVerificationMethod;

use crate::error::CoreError;

/// Minimum durable Block-0 bytes required before Smart Refresh performs a
/// cryptographic Block-0 BLAKE3 identity check; below `64 KiB`, restarting from
/// byte 0 is faster and strictly safer.
pub const SMART_REFRESH_MIN_DURABLE_BYTES: u64 = 65_536;

/// Saved metadata from a previously paused or `AwaitingRefresh` download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedDownloadIdentity {
    pub total_bytes: Option<u64>,
    pub durable_bytes: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// Metadata observed when probing the server on resume or refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteProbeIdentity {
    pub status_code: u16,
    pub total_bytes: Option<u64>,
    pub accept_ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

/// Outcome of validating a paused download before resuming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeDecision {
    /// Identity matches; safe to resume from durable `verified_cursor` offsets.
    ResumeAtOffset,
    /// Caller explicitly requested `restart_from_zero: true` (or zero bytes were durable).
    RestartFromZero,
    /// Remote file changed or refused ranged resume (`200 OK` instead of `206`).
    RemoteFileChanged { reason: String },
}

/// Evaluates whether a paused download can safely resume at existing offsets.
pub fn validate_resume_probe(
    saved: &SavedDownloadIdentity,
    probe: &RemoteProbeIdentity,
    restart_from_zero: bool,
) -> ResumeDecision {
    if restart_from_zero || saved.durable_bytes == 0 {
        return ResumeDecision::RestartFromZero;
    }

    if probe.status_code == 200 {
        return ResumeDecision::RemoteFileChanged {
            reason: "server returned 200 OK instead of 206 Partial Content on ranged resume"
                .to_owned(),
        };
    }

    if !probe.accept_ranges && probe.status_code != 206 {
        return ResumeDecision::RemoteFileChanged {
            reason: "server no longer advertises Accept-Ranges: bytes".to_owned(),
        };
    }

    if let (Some(saved_len), Some(new_len)) = (saved.total_bytes, probe.total_bytes)
        && saved_len != new_len
    {
        return ResumeDecision::RemoteFileChanged {
            reason: format!("Content-Length changed from {saved_len} to {new_len}"),
        };
    }

    if let (Some(saved_etag), Some(new_etag)) = (&saved.etag, &probe.etag)
        && is_strong_etag(saved_etag)
        && is_strong_etag(new_etag)
        && saved_etag != new_etag
    {
        return ResumeDecision::RemoteFileChanged {
            reason: format!("strong ETag changed from {saved_etag} to {new_etag}"),
        };
    }

    if saved.etag.is_none()
        && let (Some(saved_lm), Some(new_lm)) = (&saved.last_modified, &probe.last_modified)
        && saved_lm != new_lm
    {
        return ResumeDecision::RemoteFileChanged {
            reason: format!("Last-Modified changed from {saved_lm} to {new_lm}"),
        };
    }

    ResumeDecision::ResumeAtOffset
}

/// First-stage decision for 1-Click Expired Signed-URL Smart Refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmartRefreshDecision {
    /// `< 64 KiB` of Block 0 was ever durably written -> restart cleanly from byte 0.
    RestartFromZero,
    /// Strong `ETag` and `Content-Length` match -> verified immediately without sample fetch.
    VerifiedByEtag,
    /// `ETag` absent or differs across CDN edges -> caller MUST fetch Block-0 sample
    /// (`Range: bytes=0-<sample_end>`) and call [`verify_smart_refresh_sample`].
    RequireBlock0Sample { sample_end_inclusive: u64 },
}

/// Evaluates whether a refreshed signed URL can resume an `AwaitingRefresh` download.
pub fn evaluate_smart_refresh(
    saved: &SavedDownloadIdentity,
    probe: &RemoteProbeIdentity,
) -> Result<SmartRefreshDecision, CoreError> {
    if saved.durable_bytes < SMART_REFRESH_MIN_DURABLE_BYTES {
        return Ok(SmartRefreshDecision::RestartFromZero);
    }

    let Some(saved_len) = saved.total_bytes else {
        return Err(CoreError::RefreshIdentityMismatch(
            "original download has unknown Content-Length; cannot safely resume".to_owned(),
        ));
    };

    let Some(new_len) = probe.total_bytes else {
        return Err(CoreError::RefreshIdentityMismatch(
            "refreshed URL omitted Content-Length".to_owned(),
        ));
    };

    if saved_len != new_len {
        return Err(CoreError::RefreshIdentityMismatch(format!(
            "Content-Length mismatch: expected {saved_len}, got {new_len}"
        )));
    }

    if let (Some(saved_etag), Some(new_etag)) = (&saved.etag, &probe.etag)
        && is_strong_etag(saved_etag)
        && is_strong_etag(new_etag)
        && saved_etag == new_etag
    {
        return Ok(SmartRefreshDecision::VerifiedByEtag);
    }

    let sample_len = saved_len.min(crate::scheduler::BLOCK_SIZE);
    Ok(SmartRefreshDecision::RequireBlock0Sample {
        sample_end_inclusive: sample_len.saturating_sub(1),
    })
}

/// Final cryptographic identity check comparing Block-0 BLAKE3 digests.
pub fn verify_smart_refresh_sample(
    local_block0_blake3: &[u8; 32],
    remote_block0_blake3: &[u8; 32],
) -> Result<RefreshVerificationMethod, CoreError> {
    if local_block0_blake3 == remote_block0_blake3 {
        Ok(RefreshVerificationMethod::Block0Blake3)
    } else {
        Err(CoreError::RefreshIdentityMismatch(
            "Block 0 BLAKE3 digest does not match local .edpart".to_owned(),
        ))
    }
}

fn is_strong_etag(etag: &str) -> bool {
    let trimmed = etag.trim();
    !trimmed.is_empty() && !trimmed.starts_with("W/") && !trimmed.starts_with("w/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_detects_etag_length_and_200_ok_mismatch_and_supports_restart() {
        let saved = SavedDownloadIdentity {
            total_bytes: Some(10_000_000),
            durable_bytes: 2_097_152,
            etag: Some("\"v1-abc\"".to_owned()),
            last_modified: None,
        };

        let mismatch_etag = RemoteProbeIdentity {
            status_code: 206,
            total_bytes: Some(10_000_000),
            accept_ranges: true,
            etag: Some("\"v2-xyz\"".to_owned()),
            last_modified: None,
        };
        assert!(matches!(
            validate_resume_probe(&saved, &mismatch_etag, false),
            ResumeDecision::RemoteFileChanged { .. }
        ));
        assert_eq!(
            validate_resume_probe(&saved, &mismatch_etag, true),
            ResumeDecision::RestartFromZero
        );

        let returned_200 = RemoteProbeIdentity {
            status_code: 200,
            total_bytes: Some(10_000_000),
            accept_ranges: true,
            etag: Some("\"v1-abc\"".to_owned()),
            last_modified: None,
        };
        assert!(matches!(
            validate_resume_probe(&saved, &returned_200, false),
            ResumeDecision::RemoteFileChanged { .. }
        ));
    }

    #[test]
    fn smart_refresh_restarts_below_64kib_and_verifies_etag_or_block0_blake3() {
        let tiny_progress = SavedDownloadIdentity {
            total_bytes: Some(50_000_000),
            durable_bytes: 32_768,
            etag: None,
            last_modified: None,
        };
        let probe = RemoteProbeIdentity {
            status_code: 206,
            total_bytes: Some(50_000_000),
            accept_ranges: true,
            etag: None,
            last_modified: None,
        };
        assert_eq!(
            evaluate_smart_refresh(&tiny_progress, &probe),
            Ok(SmartRefreshDecision::RestartFromZero)
        );

        let cdn_saved = SavedDownloadIdentity {
            total_bytes: Some(50_000_000),
            durable_bytes: 5_242_880,
            etag: Some("\"edge-a\"".to_owned()),
            last_modified: None,
        };
        let cdn_different_etag = RemoteProbeIdentity {
            status_code: 206,
            total_bytes: Some(50_000_000),
            accept_ranges: true,
            etag: Some("\"edge-b\"".to_owned()),
            last_modified: None,
        };
        assert_eq!(
            evaluate_smart_refresh(&cdn_saved, &cdn_different_etag),
            Ok(SmartRefreshDecision::RequireBlock0Sample {
                sample_end_inclusive: 1_048_575
            })
        );

        let local_hash = [0xABu8; 32];
        assert_eq!(
            verify_smart_refresh_sample(&local_hash, &local_hash),
            Ok(RefreshVerificationMethod::Block0Blake3)
        );
        assert!(matches!(
            verify_smart_refresh_sample(&local_hash, &[0xCDu8; 32]),
            Err(CoreError::RefreshIdentityMismatch(_))
        ));
    }
}
