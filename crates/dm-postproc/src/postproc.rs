//! Unified post-download automation pipeline & session-scoped power-action state
//! (`ADR-021`, `T21`).
//!
//! Pipeline order for a `Completed` download (all opt-in steps default **OFF**):
//! 1. Same-origin sibling checksum auto-fetch (`<= 64 KiB`, zero auth/cookies)
//! 2. Opt-in local AV CLI (`MpCmdRun.exe` / `clamscan`)
//! 3. Opt-in hash-only VirusTotal v3 (`GET /api/v3/files/{sha256}`, `4 req/min`)
//! 4. Opt-in safe auto-extraction (pure-Rust or verified external `.rar` sidecar)
//! 5. Opt-in `argv`-only user hook (`60 s` default timeout)
//! 6. Opt-in SSRF-safe webhook notification (`Redacted<String>` secrets)
//!
//! **Hard invariant:** A failure in ANY post-processing step is recorded honestly
//! in [`PostProcReport`] and **NEVER** deletes the completed download file.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use dm_net::SecureHttpTransport;
use dm_protocol::v1::ChecksumAlgo;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256, Sha512};
use tokio_util::sync::CancellationToken;

use crate::archive::{
    ArchiveFormat, ExtractRequest, extract_archive, rar::extract_rar_with_sidecar,
};
use crate::av::{AvConfig, AvVerdict, scan_file};
use crate::checksum::{SiblingChecksum, fetch_sibling_checksum};
use crate::hooks::{HookConfig, HookContext, HookResult, run_hook};
use crate::sidecars::{SidecarKind, SidecarManager};
use crate::vault::{SecretKind, SecretVault};
use crate::virustotal::{VtLookupResult, VtRateLimiter, lookup_sha256};
use crate::webhooks::{WebhookConfig, WebhookEventPayload, WebhookResult, send_webhook};

/// Non-secret persisted post-processing settings (all optional steps default **OFF**).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct PostProcSettings {
    #[serde(default)]
    pub sibling_checksum_autofetch: bool,
    #[serde(default)]
    pub auto_extract: bool,
    #[serde(default)]
    pub delete_archive_after_extract: bool,
    #[serde(default)]
    pub av: AvConfig,
    #[serde(default)]
    pub virustotal_enabled: bool,
    #[serde(default)]
    pub hook: HookConfig,
    #[serde(default)]
    pub webhooks: Vec<WebhookConfig>,
}

/// Pure in-memory session-scoped power action (`None | Sleep | Shutdown`).
/// NEVER written to SQLite — always resets to `None` on daemon restart!
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPowerAction {
    #[default]
    None,
    Sleep,
    Shutdown,
}

/// Thread-safe session-only holder for [`SessionPowerAction`].
#[derive(Debug, Default, Clone)]
pub struct PowerActionState {
    action: Arc<Mutex<SessionPowerAction>>,
}

impl PowerActionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self) -> SessionPowerAction {
        *self
            .action
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn set(&self, action: SessionPowerAction) {
        *self
            .action
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = action;
    }

    /// Atomically takes the armed action (resets back to `None`) when queue drains.
    pub fn take_if_armed(&self) -> Option<SessionPowerAction> {
        let mut guard = self
            .action
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match *guard {
            SessionPowerAction::None => None,
            armed => {
                *guard = SessionPowerAction::None;
                Some(armed)
            }
        }
    }
}

/// Inputs describing a completed download passed into [`PostProcessor::run`].
#[derive(Debug, Clone)]
pub struct CompletedDownloadCtx {
    pub download_id: String,
    pub final_url: String,
    pub file_path: PathBuf,
    pub filename: String,
    pub total_bytes: Option<u64>,
    pub sha256_hex: Option<String>,
    pub blake3_hex: Option<String>,
    pub archive_password_label: Option<String>,
    pub allow_private_for_test: bool,
    pub vt_base_url_override_for_test: Option<String>,
}

/// Non-secret outcome report produced by [`PostProcessor::run`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PostProcReport {
    pub status: String,
    pub sibling_checksum_algo: Option<ChecksumAlgo>,
    pub sibling_checksum_hex: Option<String>,
    pub sibling_checksum_verified: Option<bool>,
    pub av_verdict: Option<AvVerdict>,
    pub vt_result: Option<VtLookupResult>,
    pub extracted_to: Option<PathBuf>,
    pub extract_error: Option<String>,
    pub hook_result: Option<HookResult>,
    pub webhook_results: Vec<(String, WebhookResult)>,
}

/// Unified sequential post-download automation runner.
pub struct PostProcessor {
    pub transport: SecureHttpTransport,
    pub vault: Arc<dyn SecretVault>,
    pub sidecars: SidecarManager,
    pub vt_limiter: Arc<VtRateLimiter>,
    pub power_action: PowerActionState,
}

impl PostProcessor {
    pub fn new(
        transport: SecureHttpTransport,
        vault: Arc<dyn SecretVault>,
        sidecars: SidecarManager,
    ) -> Self {
        Self {
            transport,
            vault,
            sidecars,
            vt_limiter: Arc::new(VtRateLimiter::new()),
            power_action: PowerActionState::new(),
        }
    }

    /// Runs all enabled post-processing steps sequentially. Never deletes
    /// `ctx.file_path` on any error.
    #[allow(clippy::too_many_lines)]
    pub async fn run(
        &self,
        settings: &PostProcSettings,
        ctx: &CompletedDownloadCtx,
        cancel: CancellationToken,
    ) -> PostProcReport {
        let mut report = PostProcReport {
            status: "ok".to_owned(),
            ..Default::default()
        };
        let mut had_warning_or_error = false;

        let mut effective_sha256 = ctx.sha256_hex.clone();

        // 1. Same-origin sibling checksum auto-fetch (`<= 64 KiB`).
        if settings.sibling_checksum_autofetch
            && let Some(found) = fetch_sibling_checksum(
                &self.transport,
                &ctx.final_url,
                &ctx.filename,
                ctx.allow_private_for_test,
                cancel.clone(),
            )
            .await
        {
            report.sibling_checksum_algo = Some(found.algo);
            report.sibling_checksum_hex = Some(found.expected_hex.clone());
            match found.algo {
                ChecksumAlgo::Sha256 => {
                    if effective_sha256.is_none()
                        && let Ok(computed) = compute_file_sha256_async(&ctx.file_path).await
                    {
                        effective_sha256 = Some(computed);
                    }
                    if let Some(ref actual) = effective_sha256 {
                        let matched = actual.eq_ignore_ascii_case(&found.expected_hex);
                        report.sibling_checksum_verified = Some(matched);
                        if !matched {
                            had_warning_or_error = true;
                        }
                    } else {
                        report.sibling_checksum_verified = Some(false);
                        had_warning_or_error = true;
                    }
                }
                ChecksumAlgo::Sha512 => {
                    if let Ok(actual) = compute_file_sha512_async(&ctx.file_path).await {
                        let matched = actual.eq_ignore_ascii_case(&found.expected_hex);
                        report.sibling_checksum_verified = Some(matched);
                        if !matched {
                            had_warning_or_error = true;
                        }
                    } else {
                        report.sibling_checksum_verified = Some(false);
                        had_warning_or_error = true;
                    }
                }
                ChecksumAlgo::Blake3 => {
                    if let Some(ref actual) = ctx.blake3_hex {
                        let matched = actual.eq_ignore_ascii_case(&found.expected_hex);
                        report.sibling_checksum_verified = Some(matched);
                        if !matched {
                            had_warning_or_error = true;
                        }
                    }
                }
                ChecksumAlgo::Md5 => {}
            }
        }

        // 2. Opt-in local AV CLI scan.
        if settings.av.enabled {
            let verdict = scan_file(&settings.av, &ctx.file_path, cancel.clone()).await;
            if !matches!(verdict, AvVerdict::Clean) {
                had_warning_or_error = true;
            }
            report.av_verdict = Some(verdict);
        }

        // 3. Opt-in hash-only VirusTotal v3 lookup (zero uploads!).
        if settings.virustotal_enabled {
            if effective_sha256.is_none()
                && let Ok(computed) = compute_file_sha256_async(&ctx.file_path).await
            {
                effective_sha256 = Some(computed);
            }
            if let Some(ref sha256) = effective_sha256 {
                let vt = lookup_sha256(
                    &self.transport,
                    self.vault.as_ref(),
                    &self.vt_limiter,
                    sha256,
                    ctx.vt_base_url_override_for_test.as_deref(),
                    cancel.clone(),
                )
                .await;
                if !matches!(vt, VtLookupResult::Found { summary, .. } if summary.malicious == 0) {
                    had_warning_or_error = true;
                }
                report.vt_result = Some(vt);
            } else {
                had_warning_or_error = true;
                report.vt_result = Some(VtLookupResult::Error {
                    detail: "could not compute SHA-256 for VirusTotal lookup".to_owned(),
                });
            }
        }

        // 4. Opt-in safe auto-extraction.
        if settings.auto_extract
            && let Some(format) = ArchiveFormat::detect(&ctx.file_path)
        {
            let dest_dir = ctx
                .file_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            let password = ctx
                .archive_password_label
                .as_ref()
                .and_then(|label| {
                    self.vault
                        .get(&SecretKind::ArchivePassword(label.clone()))
                        .ok()
                        .flatten()
                })
                .map(|r| r.expose_secret().to_owned());
            let mut req = ExtractRequest::new(&ctx.file_path, &dest_dir);
            req.password = password;
            req.delete_archive_after_extract = settings.delete_archive_after_extract;
            // Only require verified checksum when an external sibling checksum was actually found;
            // if a checksum was found and failed verification, deletion is strictly blocked.
            req.require_checksum_verified = report.sibling_checksum_hex.is_some();
            req.checksum_verified = report.sibling_checksum_verified == Some(true);

            let res = if format == ArchiveFormat::Rar {
                match self
                    .sidecars
                    .verify_before_exec(SidecarKind::Unrar)
                    .or_else(|_| self.sidecars.verify_before_exec(SidecarKind::SevenZip))
                {
                    Ok(verified) => extract_rar_with_sidecar(&verified, &req),
                    Err(e) => {
                        had_warning_or_error = true;
                        report.extract_error = Some(e.to_string());
                        Err(crate::archive::ArchiveError::UnsupportedFormat(
                            e.to_string(),
                        ))
                    }
                }
            } else {
                extract_archive(&req)
            };

            match res {
                Ok(_) => {
                    report.extracted_to = Some(dest_dir);
                }
                Err(e) => {
                    had_warning_or_error = true;
                    if report.extract_error.is_none() {
                        report.extract_error = Some(e.to_string());
                    }
                }
            }
        }

        // 5. Opt-in `argv`-only user hook.
        if settings.hook.enabled {
            let parent = ctx.file_path.parent().unwrap_or_else(|| Path::new("."));
            let hctx = HookContext {
                file: &ctx.file_path,
                dir: parent,
                filename: &ctx.filename,
                sha256: effective_sha256.as_deref(),
                blake3: ctx.blake3_hex.as_deref(),
            };
            let hr = run_hook(&settings.hook, &hctx, cancel.clone()).await;
            if !matches!(hr, HookResult::Succeeded | HookResult::Skipped) {
                had_warning_or_error = true;
            }
            report.hook_result = Some(hr);
        }

        report.status = if had_warning_or_error {
            "completed_with_warnings".to_owned()
        } else {
            "ok".to_owned()
        };

        // 6. Opt-in SSRF-safe webhooks.
        if !settings.webhooks.is_empty() {
            let payload = WebhookEventPayload {
                download_id: ctx.download_id.clone(),
                filename: ctx.filename.clone(),
                total_bytes: ctx.total_bytes,
                sha256: effective_sha256.clone(),
                blake3: ctx.blake3_hex.clone(),
                postproc_status: report.status.clone(),
            };
            for wh in &settings.webhooks {
                if !wh.enabled {
                    continue;
                }
                let wr = send_webhook(
                    &self.transport,
                    self.vault.as_ref(),
                    wh,
                    &payload,
                    ctx.allow_private_for_test,
                    cancel.clone(),
                )
                .await;
                if !matches!(wr, WebhookResult::Delivered { .. } | WebhookResult::Skipped) {
                    had_warning_or_error = true;
                }
                report.webhook_results.push((wh.name.clone(), wr));
            }
            if had_warning_or_error {
                "completed_with_warnings".clone_into(&mut report.status);
            }
        }

        report
    }
}

async fn compute_file_sha256_async(path: &Path) -> Result<String, std::io::Error> {
    let owned = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut f = File::open(&owned)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hex_lower(&hasher.finalize()))
    })
    .await
    .map_err(|e| std::io::Error::other(e.to_string()))?
}

async fn compute_file_sha512_async(path: &Path) -> Result<String, std::io::Error> {
    let owned = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut f = File::open(&owned)?;
        let mut hasher = Sha512::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hex_lower(&hasher.finalize()))
    })
    .await
    .map_err(|e| std::io::Error::other(e.to_string()))?
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX[(b >> 4) as usize]));
        out.push(char::from(HEX[(b & 0x0f) as usize]));
    }
    out
}

#[allow(dead_code)]
fn _keep_sibling_checksum_import(_: &SiblingChecksum) {}
