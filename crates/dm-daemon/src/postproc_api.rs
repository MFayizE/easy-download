//! Phase 4 M4.3 daemon IPC handlers (`sidecars`, `media`, `extract`, `preview`,
//! `postproc/settings`, write-only `vault`, and session-only `power-action`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use dm_core::traits::{IntegrityVerifier as _, MetadataStore as _};
use dm_db::SqliteStore;
use dm_ipc::ApiError;
use dm_net::SecureHttpTransport;
use dm_postproc::archive::{
    ArchiveFormat, ExtractRequest, extract_archive, rar::extract_rar_with_sidecar,
};
use dm_postproc::av::{AvConfig, AvEngine};
use dm_postproc::hooks::HookConfig;
use dm_postproc::media::manifest::{
    DrmVerdict, MAX_MANIFEST_BYTES, ManifestKind, inspect_manifest,
};
use dm_postproc::media::runner::{YtDlpOptions, build_ytdlp_args};
use dm_postproc::postproc::{PostProcSettings, PostProcessor, SessionPowerAction};
use dm_postproc::sidecars::{SidecarKind, SidecarManager, SidecarVariant};
use dm_postproc::vault::{SecretKind, SecretVault, build_default_vault};
use dm_postproc::webhooks::{WebhookConfig, WebhookTemplate};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    AvConfigDto, DownloadEvent, DownloadState, EnqueueResponse, ExtractDownloadRequest,
    ExtractDownloadResponse, HookConfigDto, MediaEnqueueRequest, MediaInspectRequest,
    MediaInspectResponse, MediaVariantDto, PostProcSettingsDto, PostProcSettingsView,
    PowerActionRequest, PowerActionResponse, PreviewDownloadResponse, SessionPowerActionDto,
    SidecarApprovePathRequest, SidecarInstallRequest, SidecarStatusDto, VaultConfiguredView,
    VaultWriteRequest, WebhookConfigDto,
};
use tokio_util::sync::CancellationToken;

pub const POSTPROC_SETTINGS_DB_KEY: &str = "postproc_settings";

/// Allowed safe media extensions for `POST /v1/downloads/{id}/preview`.
const SAFE_MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "avi", "mp3", "flac", "ogg", "wav", "m4a", "aac", "opus",
];

/// Explicitly blocked executable/installer extensions for preview (defense-in-depth).
const BLOCKED_PREVIEW_EXTS: &[&str] = &[
    "exe", "msi", "bat", "cmd", "ps1", "sh", "app", "dmg", "pkg", "deb", "rpm", "scr", "vbs", "js",
    "jar", "com", "dll", "so", "dylib",
];

/// Non-secret tracking index of configured vault labels (never stores secret values).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default)]
struct VaultLabelIndex {
    virustotal_api_key: bool,
    webhooks: BTreeSet<String>,
    archive_passwords: BTreeSet<String>,
    s3_access_key: bool,
    s3_secret_key: bool,
    hf_token: bool,
    github_token: bool,
    ssh_private_key: bool,
    ssh_passphrase: bool,
    sftp_password: bool,
    ftp_password: bool,
}

/// Daemon-owned Phase 4 post-processing state.
pub struct DaemonPostProc {
    pub processor: Arc<PostProcessor>,
    settings: RwLock<PostProcSettingsDto>,
    vault_labels: Mutex<VaultLabelIndex>,
}

impl DaemonPostProc {
    pub async fn new(
        store: &SqliteStore,
        transport: Arc<SecureHttpTransport>,
        sidecars_dir: PathBuf,
        portable: bool,
    ) -> Self {
        let vault: Arc<dyn SecretVault> = build_default_vault(portable);
        let sidecars = SidecarManager::new(sidecars_dir);
        let processor = Arc::new(PostProcessor::new((*transport).clone(), vault, sidecars));
        let loaded_settings = match store.get_setting(POSTPROC_SETTINGS_DB_KEY).await {
            Ok(Some(json)) => {
                serde_json::from_str::<PostProcSettingsDto>(&json).unwrap_or_default()
            }
            _ => PostProcSettingsDto::default(),
        };
        let mut labels = VaultLabelIndex::default();
        if let Ok(true) = processor.vault.has(&SecretKind::VirusTotalApiKey) {
            labels.virustotal_api_key = true;
        }
        if let Ok(true) = processor.vault.has(&SecretKind::S3AccessKey) {
            labels.s3_access_key = true;
        }
        if let Ok(true) = processor.vault.has(&SecretKind::S3SecretKey) {
            labels.s3_secret_key = true;
        }
        if let Ok(true) = processor.vault.has(&SecretKind::HfToken) {
            labels.hf_token = true;
        }
        if let Ok(true) = processor.vault.has(&SecretKind::GithubToken) {
            labels.github_token = true;
        }
        if let Ok(true) = processor.vault.has(&SecretKind::SshPrivateKey) {
            labels.ssh_private_key = true;
        }
        if let Ok(true) = processor.vault.has(&SecretKind::SshPassphrase) {
            labels.ssh_passphrase = true;
        }
        if let Ok(true) = processor.vault.has(&SecretKind::SftpPassword) {
            labels.sftp_password = true;
        }
        if let Ok(true) = processor.vault.has(&SecretKind::FtpPassword) {
            labels.ftp_password = true;
        }
        for wh in &loaded_settings.webhooks {
            if !wh.name.is_empty()
                && let Ok(true) = processor
                    .vault
                    .has(&SecretKind::WebhookSecret(wh.name.clone()))
            {
                labels.webhooks.insert(wh.name.clone());
            }
            if let Some(ref bearer_label) = wh.bearer_secret_label
                && !bearer_label.is_empty()
                && let Ok(true) = processor
                    .vault
                    .has(&SecretKind::WebhookSecret(bearer_label.clone()))
            {
                labels.webhooks.insert(bearer_label.clone());
            }
        }
        Self {
            processor,
            settings: RwLock::new(loaded_settings),
            vault_labels: Mutex::new(labels),
        }
    }

    pub fn current_settings_dto(&self) -> PostProcSettingsDto {
        self.settings
            .read()
            .map_or_else(|_| PostProcSettingsDto::default(), |g| g.clone())
    }

    pub fn current_settings_runtime(&self) -> PostProcSettings {
        dto_to_runtime(&self.current_settings_dto())
    }

    pub fn vault_configured_view(&self) -> VaultConfiguredView {
        let guard = self
            .vault_labels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        VaultConfiguredView {
            virustotal_api_key: guard.virustotal_api_key,
            webhooks: guard.webhooks.iter().cloned().collect(),
            archive_passwords: guard.archive_passwords.iter().cloned().collect(),
            s3_access_key: guard.s3_access_key,
            s3_secret_key: guard.s3_secret_key,
            hf_token: guard.hf_token,
            github_token: guard.github_token,
            ssh_private_key: guard.ssh_private_key,
            ssh_passphrase: guard.ssh_passphrase,
            sftp_password: guard.sftp_password,
            ftp_password: guard.ftp_password,
            memory_only: self.processor.vault.is_memory_only(),
        }
    }

    pub fn settings_view(&self) -> PostProcSettingsView {
        PostProcSettingsView {
            settings: self.current_settings_dto(),
            vault_configured: self.vault_configured_view(),
        }
    }

    pub async fn update_settings(
        &self,
        store: &SqliteStore,
        dto: PostProcSettingsDto,
    ) -> Result<PostProcSettingsView, ApiError> {
        // Validate hook timeout bounds cleanly.
        let mut clean = dto;
        if dm_ipc::caller::is_remote() {
            // What runs a program or calls out on completion is chosen locally.
            let current = self.current_settings_dto();
            clean.hook = current.hook;
            clean.av = current.av;
            clean.webhooks = current.webhooks;
        }
        clean.hook.timeout_secs = clean.hook.timeout_secs.clamp(1, 300);
        let json = serde_json::to_string(&clean).map_err(|e| ApiError::internal(e.to_string()))?;
        store
            .set_setting(POSTPROC_SETTINGS_DB_KEY, json)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        if let Ok(mut g) = self.settings.write() {
            *g = clean;
        }
        Ok(self.settings_view())
    }

    pub fn list_sidecars(&self) -> Result<Vec<SidecarStatusDto>, ApiError> {
        let manifest = self
            .processor
            .sidecars
            .load_manifest()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let mut out = Vec::with_capacity(SidecarKind::ALL.len());
        for kind in SidecarKind::ALL {
            if let Some(rec) = manifest.entries.get(&kind) {
                out.push(SidecarStatusDto {
                    name: sidecar_kind_str(kind).to_owned(),
                    installed: true,
                    path: Some(rec.path.to_string_lossy().into_owned()),
                    sha256_hex: Some(rec.sha256_hex.clone()),
                    variant: Some(variant_str(rec.variant).to_owned()),
                    origin: Some(format!("{:?}", rec.origin).to_ascii_lowercase()),
                    version: rec.version.clone(),
                    license_disclosure: SidecarVariant::license_disclosure(kind, rec.variant)
                        .to_owned(),
                });
            } else {
                let default_var = if kind == SidecarKind::Ffmpeg {
                    SidecarVariant::Lgpl
                } else {
                    SidecarVariant::Upstream
                };
                out.push(SidecarStatusDto {
                    name: sidecar_kind_str(kind).to_owned(),
                    installed: false,
                    path: None,
                    sha256_hex: None,
                    variant: None,
                    origin: None,
                    version: None,
                    license_disclosure: SidecarVariant::license_disclosure(kind, default_var)
                        .to_owned(),
                });
            }
        }
        Ok(out)
    }

    pub async fn install_sidecar(
        &self,
        name: &str,
        req: SidecarInstallRequest,
        cancel: CancellationToken,
    ) -> Result<SidecarStatusDto, ApiError> {
        let kind = parse_sidecar_kind(name)?;
        let variant = parse_sidecar_variant(&req.variant)?;
        if !req.license_accepted {
            return Err(ApiError::bad_request(
                ErrorCode::Conflict,
                "explicit license acceptance is required before installing sidecars",
            ));
        }
        let binary_url = req.binary_url.as_deref().ok_or_else(|| {
            ApiError::bad_request(ErrorCode::InvalidUrl, "binary_url is required")
        })?;
        let checksums_url = req.checksums_url.as_deref().ok_or_else(|| {
            ApiError::bad_request(ErrorCode::InvalidUrl, "checksums_url is required")
        })?;
        let asset_name = req.asset_name.as_deref().ok_or_else(|| {
            ApiError::bad_request(ErrorCode::InvalidUrl, "asset_name is required")
        })?;

        let verified = self
            .processor
            .sidecars
            .install_managed_sidecar(
                &self.processor.transport,
                kind,
                variant,
                req.license_accepted,
                binary_url,
                checksums_url,
                asset_name,
                false, // Never allow private network on IPC install route.
                req.version.clone(),
                cancel,
            )
            .await
            .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?;

        Ok(SidecarStatusDto {
            name: sidecar_kind_str(kind).to_owned(),
            installed: true,
            path: Some(verified.exe_path.to_string_lossy().into_owned()),
            sha256_hex: Some(verified.sha256_hex),
            variant: Some(variant_str(verified.variant).to_owned()),
            origin: Some("managed".to_owned()),
            version: req.version,
            license_disclosure: SidecarVariant::license_disclosure(kind, verified.variant)
                .to_owned(),
        })
    }

    pub fn approve_sidecar_path(
        &self,
        name: &str,
        req: &SidecarApprovePathRequest,
    ) -> Result<SidecarStatusDto, ApiError> {
        let kind = parse_sidecar_kind(name)?;
        let variant = match req.variant.as_deref() {
            Some(v) => parse_sidecar_variant(v)?,
            None if kind == SidecarKind::Ffmpeg => SidecarVariant::Lgpl,
            None => SidecarVariant::Upstream,
        };
        let path = PathBuf::from(&req.path);
        let verified = self
            .processor
            .sidecars
            .approve_system_path(kind, &path, variant, None)
            .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?;
        Ok(SidecarStatusDto {
            name: sidecar_kind_str(kind).to_owned(),
            installed: true,
            path: Some(verified.exe_path.to_string_lossy().into_owned()),
            sha256_hex: Some(verified.sha256_hex),
            variant: Some(variant_str(verified.variant).to_owned()),
            origin: Some("user_approved_path".to_owned()),
            version: None,
            license_disclosure: SidecarVariant::license_disclosure(kind, verified.variant)
                .to_owned(),
        })
    }

    pub fn remove_sidecar(&self, name: &str) -> Result<(), ApiError> {
        let kind = parse_sidecar_kind(name)?;
        let _ = self
            .processor
            .sidecars
            .remove_sidecar(kind)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(())
    }

    pub async fn inspect_media(
        &self,
        req: MediaInspectRequest,
        cancel: CancellationToken,
    ) -> Result<MediaInspectResponse, ApiError> {
        let resp = self
            .processor
            .transport
            .get_bounded(
                &req.url,
                req.headers,
                req.referrer_url.as_deref(),
                None,
                req.allow_private_network,
                None,
                MAX_MANIFEST_BYTES,
                cancel,
            )
            .await
            .map_err(|e| ApiError::bad_request(e.to_error_code(), e.to_string()))?;

        if resp.status >= 400 {
            return Err(ApiError::bad_request(
                ErrorCode::InternalError,
                format!("manifest fetch returned HTTP {}", resp.status),
            ));
        }

        let inspected = inspect_manifest(&resp.body, Some(&resp.final_url))
            .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?;

        let kind = match inspected.kind {
            ManifestKind::Hls => "hls",
            ManifestKind::Dash => "dash",
            ManifestKind::Unknown => "unknown",
        }
        .to_owned();

        let (drm_status, drm_systems) = match inspected.drm {
            DrmVerdict::Clear => ("clear".to_owned(), Vec::new()),
            DrmVerdict::ClearKeyAes128 => ("clear_key_aes128".to_owned(), Vec::new()),
            DrmVerdict::DrmUnsupported { systems } => ("drm_unsupported".to_owned(), systems),
        };

        let variants = inspected
            .variants
            .into_iter()
            .map(|v| MediaVariantDto {
                url: v.url,
                bandwidth: v.bandwidth,
                resolution: v.resolution,
                codecs: v.codecs,
                mime_type: v.mime_type,
            })
            .collect();

        Ok(MediaInspectResponse {
            kind,
            is_live: inspected.is_live,
            drm_status,
            drm_systems,
            variants,
        })
    }

    pub fn validate_media_enqueue(
        &self,
        req: &MediaEnqueueRequest,
        default_dest_dir: &str,
    ) -> Result<(PathBuf, Vec<std::ffi::OsString>), ApiError> {
        let verified_ytdlp = self
            .processor
            .sidecars
            .verify_before_exec(SidecarKind::YtDlp)
            .map_err(|e| ApiError::conflict(ErrorCode::Conflict, e.to_string()))?;
        let verified_ffmpeg = self
            .processor
            .sidecars
            .verify_before_exec(SidecarKind::Ffmpeg)
            .ok()
            .map(|v| v.exe_path);
        let out_tpl = ytdlp_output_template(
            req.dest_dir.as_deref().unwrap_or(default_dest_dir),
            req.filename.as_deref(),
        )?;
        let opts = YtDlpOptions {
            url: req.url.clone(),
            output_template: out_tpl,
            format_selector: req.format_selector.clone(),
            allow_playlist: req.allow_playlist,
            sponsorblock_remove: None, // Default strictly OFF.
            embed_subtitles: req.embed_subtitles,
            embed_chapters: req.embed_chapters,
            embed_thumbnail: req.embed_thumbnail,
            verified_ffmpeg,
        };
        let args = build_ytdlp_args(&opts)
            .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))?;
        Ok((verified_ytdlp.exe_path, args))
    }

    pub async fn extract_download(
        &self,
        store: &SqliteStore,
        hash_verifier: Option<&dm_storage::LocalIntegrityVerifier>,
        id: &str,
        req: ExtractDownloadRequest,
    ) -> Result<ExtractDownloadResponse, ApiError> {
        let detail = store
            .get_download(id)
            .await
            .map_err(|e| ApiError::not_found(e.to_string()))?;
        if detail.summary.state != DownloadState::Completed {
            return Err(ApiError::conflict(
                ErrorCode::Conflict,
                "cannot extract a download that has not completed",
            ));
        }
        let archive_path = detail
            .summary
            .final_path
            .as_deref()
            .map(PathBuf::from)
            .ok_or_else(|| ApiError::conflict(ErrorCode::Conflict, "missing final_path"))?;
        // Extraction writes beside the archive and may delete it.
        dm_ipc::caller::jail_stored_path(&archive_path)?;
        let format = ArchiveFormat::detect(&archive_path).ok_or_else(|| {
            ApiError::bad_request(ErrorCode::Conflict, "unsupported archive format")
        })?;
        let dest_dir = archive_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let mut ereq = ExtractRequest::new(&archive_path, &dest_dir);
        ereq.password = req.password.map(|r| r.expose_secret().to_owned());
        ereq.delete_archive_after_extract = req.delete_archive;
        if req.delete_archive {
            if let Some(ref spec) = detail.expected_checksum {
                // If an expected checksum exists, delete the source archive ONLY when it matches.
                ereq.require_checksum_verified = true;
                ereq.checksum_verified = match hash_verifier {
                    Some(v) => v
                        .compute_digest(&archive_path, spec.algo)
                        .await
                        .is_ok_and(|actual| actual.eq_ignore_ascii_case(&spec.hex)),
                    None => match spec.algo {
                        dm_protocol::v1::ChecksumAlgo::Blake3 => detail
                            .summary
                            .computed_blake3
                            .as_deref()
                            .is_some_and(|actual| actual.eq_ignore_ascii_case(&spec.hex)),
                        dm_protocol::v1::ChecksumAlgo::Sha256 => detail
                            .computed_sha256
                            .as_deref()
                            .is_some_and(|actual| actual.eq_ignore_ascii_case(&spec.hex)),
                        _ => false,
                    },
                };
            } else {
                // No expected checksum on record: `extract_archive` still only deletes after
                // 100% staging extraction + atomic move succeed.
                ereq.require_checksum_verified = false;
                ereq.checksum_verified = false;
            }
        }

        let report = if format == ArchiveFormat::Rar {
            let verified = self
                .processor
                .sidecars
                .verify_before_exec(SidecarKind::Unrar)
                .or_else(|_| {
                    self.processor
                        .sidecars
                        .verify_before_exec(SidecarKind::SevenZip)
                })
                .map_err(|e| ApiError::conflict(ErrorCode::Conflict, e.to_string()))?;
            extract_rar_with_sidecar(&verified, &ereq)
                .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?
        } else {
            extract_archive(&ereq)
                .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?
        };

        let _ = store
            .update_postproc_result(
                id,
                Some("extracted".to_owned()),
                None,
                None,
                Some(dest_dir.to_string_lossy().into_owned()),
            )
            .await;

        Ok(ExtractDownloadResponse {
            format: format!("{:?}", report.format).to_ascii_lowercase(),
            files_extracted: report.files_extracted,
            bytes_written: report.bytes_written,
            motw_applied: report.motw_applied,
            unwrapped_root: report.unwrapped_root,
            archive_deleted: report.archive_deleted,
        })
    }

    pub async fn preview_download(
        &self,
        store: &SqliteStore,
        id: &str,
    ) -> Result<PreviewDownloadResponse, ApiError> {
        let detail = store
            .get_download(id)
            .await
            .map_err(|e| ApiError::not_found(e.to_string()))?;

        let (chosen_path, is_partial) = if detail.summary.state == DownloadState::Completed {
            (
                detail
                    .summary
                    .final_path
                    .clone()
                    .ok_or_else(|| ApiError::not_found("completed file path missing"))?,
                false,
            )
        } else {
            let temp_path = store
                .get_temp_path_and_block_cvs(id)
                .await
                .ok()
                .and_then(|(tp, _)| tp);
            (
                temp_path
                    .or_else(|| detail.summary.final_path.clone())
                    .ok_or_else(|| ApiError::not_found("no previewable file path yet"))?,
                true,
            )
        };

        // Strict media-only gate: reject executables/scripts/installers with 400!
        if !is_safe_media_for_preview(&detail.summary.filename, detail.content_type.as_deref()) {
            return Err(ApiError::bad_request(
                ErrorCode::Conflict,
                "preview is restricted strictly to video/audio media files",
            ));
        }

        Ok(PreviewDownloadResponse {
            id: id.to_owned(),
            path: chosen_path,
            mime_type: detail.content_type,
            is_partial,
        })
    }

    pub fn vault_set(&self, kind: &str, req: &VaultWriteRequest) -> Result<(), ApiError> {
        let sk = parse_secret_kind(kind, req.label.as_deref())?;
        if req.secret.expose_secret().is_empty() {
            return Err(ApiError::bad_request(
                ErrorCode::InvalidUrl,
                "vault secret must not be empty",
            ));
        }
        self.processor
            .vault
            .set(&sk, &req.secret)
            .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?;
        let mut labels = self
            .vault_labels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match sk {
            SecretKind::VirusTotalApiKey => labels.virustotal_api_key = true,
            SecretKind::WebhookSecret(l) => {
                labels.webhooks.insert(l);
            }
            SecretKind::ArchivePassword(l) => {
                labels.archive_passwords.insert(l);
            }
            SecretKind::S3AccessKey => labels.s3_access_key = true,
            SecretKind::S3SecretKey => labels.s3_secret_key = true,
            SecretKind::HfToken => labels.hf_token = true,
            SecretKind::GithubToken => labels.github_token = true,
            SecretKind::SshPrivateKey => labels.ssh_private_key = true,
            SecretKind::SshPassphrase => labels.ssh_passphrase = true,
            SecretKind::SftpPassword => labels.sftp_password = true,
            SecretKind::FtpPassword => labels.ftp_password = true,
        }
        Ok(())
    }

    pub fn vault_delete(&self, kind: &str, label: Option<&str>) -> Result<(), ApiError> {
        let sk = parse_secret_kind(kind, label)?;
        let _ = self
            .processor
            .vault
            .delete(&sk)
            .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?;
        let mut labels = self
            .vault_labels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match sk {
            SecretKind::VirusTotalApiKey => labels.virustotal_api_key = false,
            SecretKind::WebhookSecret(l) => {
                labels.webhooks.remove(&l);
            }
            SecretKind::ArchivePassword(l) => {
                labels.archive_passwords.remove(&l);
            }
            SecretKind::S3AccessKey => labels.s3_access_key = false,
            SecretKind::S3SecretKey => labels.s3_secret_key = false,
            SecretKind::HfToken => labels.hf_token = false,
            SecretKind::GithubToken => labels.github_token = false,
            SecretKind::SshPrivateKey => labels.ssh_private_key = false,
            SecretKind::SshPassphrase => labels.ssh_passphrase = false,
            SecretKind::SftpPassword => labels.sftp_password = false,
            SecretKind::FtpPassword => labels.ftp_password = false,
        }
        Ok(())
    }

    pub fn set_power_action(&self, req: &PowerActionRequest) -> PowerActionResponse {
        let action = match req.action {
            SessionPowerActionDto::None => SessionPowerAction::None,
            SessionPowerActionDto::Sleep => SessionPowerAction::Sleep,
            SessionPowerActionDto::Shutdown => SessionPowerAction::Shutdown,
        };
        self.processor.power_action.set(action);
        PowerActionResponse { action: req.action }
    }

    pub fn take_armed_power_event(&self) -> Option<DownloadEvent> {
        let armed = self.processor.power_action.take_if_armed()?;
        let action = match armed {
            SessionPowerAction::None => return None,
            SessionPowerAction::Sleep => SessionPowerActionDto::Sleep,
            SessionPowerAction::Shutdown => SessionPowerActionDto::Shutdown,
        };
        Some(DownloadEvent::QueueDrainedPowerAction {
            action,
            countdown_secs: 60,
        })
    }
}

pub fn is_safe_media_for_preview(filename: &str, content_type: Option<&str>) -> bool {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if let Some(ref e) = ext
        && BLOCKED_PREVIEW_EXTS.contains(&e.as_str())
    {
        return false;
    }
    let mime_ok = content_type.is_some_and(|ct| {
        let lower = ct.trim().to_ascii_lowercase();
        lower.starts_with("video/") || lower.starts_with("audio/")
    });
    let ext_ok = ext.is_some_and(|e| SAFE_MEDIA_EXTS.contains(&e.as_str()));
    mime_ok || ext_ok
}

fn parse_sidecar_kind(raw: &str) -> Result<SidecarKind, ApiError> {
    match raw.to_ascii_lowercase().as_str() {
        "yt-dlp" | "yt_dlp" | "ytdlp" => Ok(SidecarKind::YtDlp),
        "ffmpeg" => Ok(SidecarKind::Ffmpeg),
        "7z" | "sevenzip" | "seven_zip" => Ok(SidecarKind::SevenZip),
        "unrar" => Ok(SidecarKind::Unrar),
        _ => Err(ApiError::not_found(format!("unknown sidecar `{raw}`"))),
    }
}

fn sidecar_kind_str(kind: SidecarKind) -> &'static str {
    match kind {
        SidecarKind::YtDlp => "yt-dlp",
        SidecarKind::Ffmpeg => "ffmpeg",
        SidecarKind::SevenZip => "7z",
        SidecarKind::Unrar => "unrar",
    }
}

fn parse_sidecar_variant(raw: &str) -> Result<SidecarVariant, ApiError> {
    match raw.to_ascii_lowercase().as_str() {
        "lgpl" => Ok(SidecarVariant::Lgpl),
        "gpl" => Ok(SidecarVariant::Gpl),
        "upstream" => Ok(SidecarVariant::Upstream),
        _ => Err(ApiError::bad_request(
            ErrorCode::Conflict,
            format!("unknown sidecar variant `{raw}`"),
        )),
    }
}

fn variant_str(v: SidecarVariant) -> &'static str {
    match v {
        SidecarVariant::Lgpl => "lgpl",
        SidecarVariant::Gpl => "gpl",
        SidecarVariant::Upstream => "upstream",
    }
}

fn parse_secret_kind(kind: &str, label: Option<&str>) -> Result<SecretKind, ApiError> {
    match kind.to_ascii_lowercase().as_str() {
        "virustotal_api_key" | "virustotal" => Ok(SecretKind::VirusTotalApiKey),
        "webhook" | "webhook_secret" => {
            let l = label.ok_or_else(|| {
                ApiError::bad_request(ErrorCode::Conflict, "webhook vault entry requires `label`")
            })?;
            Ok(SecretKind::WebhookSecret(l.to_owned()))
        }
        "archive_password" | "archive_pw" => {
            let l = label.ok_or_else(|| {
                ApiError::bad_request(
                    ErrorCode::Conflict,
                    "archive_password vault entry requires `label`",
                )
            })?;
            Ok(SecretKind::ArchivePassword(l.to_owned()))
        }
        "s3_access_key" => Ok(SecretKind::S3AccessKey),
        "s3_secret_key" => Ok(SecretKind::S3SecretKey),
        "hf_token" => Ok(SecretKind::HfToken),
        "github_token" => Ok(SecretKind::GithubToken),
        "ssh_private_key" => Ok(SecretKind::SshPrivateKey),
        "ssh_passphrase" => Ok(SecretKind::SshPassphrase),
        "sftp_password" => Ok(SecretKind::SftpPassword),
        "ftp_password" => Ok(SecretKind::FtpPassword),
        _ => Err(ApiError::bad_request(
            ErrorCode::Conflict,
            format!("unknown vault secret kind `{kind}`"),
        )),
    }
}

fn dto_to_runtime(dto: &PostProcSettingsDto) -> PostProcSettings {
    let AvConfigDto {
        enabled: av_enabled,
        ref engine,
        ref executable,
    } = dto.av;
    let HookConfigDto {
        enabled: hook_enabled,
        executable: ref hook_exe,
        ref args_template,
        timeout_secs,
    } = dto.hook;
    PostProcSettings {
        sibling_checksum_autofetch: dto.sibling_checksum_autofetch,
        auto_extract: dto.auto_extract,
        delete_archive_after_extract: dto.delete_archive_after_extract,
        av: AvConfig {
            enabled: av_enabled,
            engine: match engine.to_ascii_lowercase().as_str() {
                "defender" => AvEngine::Defender,
                _ => AvEngine::ClamAv,
            },
            executable: executable
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
        },
        virustotal_enabled: dto.virustotal_enabled,
        hook: HookConfig {
            enabled: hook_enabled,
            executable: PathBuf::from(hook_exe),
            args_template: args_template.clone(),
            timeout_secs: timeout_secs.clamp(1, 300),
        },
        webhooks: dto
            .webhooks
            .iter()
            .map(|w: &WebhookConfigDto| WebhookConfig {
                name: w.name.clone(),
                enabled: w.enabled,
                template: match w.template.to_ascii_lowercase().as_str() {
                    "discord" => WebhookTemplate::Discord,
                    "telegram" => WebhookTemplate::Telegram,
                    "ntfy" => WebhookTemplate::Ntfy,
                    _ => WebhookTemplate::GenericJson,
                },
                bearer_secret_label: w.bearer_secret_label.clone(),
                telegram_chat_id: w.telegram_chat_id.clone(),
            })
            .collect(),
    }
}

/// Unused helper import guard kept clean.
#[allow(dead_code)]
fn _unused_enqueue_resp(_: EnqueueResponse, _: BTreeMap<String, String>) {}

/// `yt-dlp -o` expands `%(field)s`, `$VAR` and a leading `~` wherever they appear, but the folder
/// is a literal path. `%%` is a literal `%`; there is no escape for `$` (`$$HOME` still expands), so
/// a folder in which it could start a variable is refused. An absolute path has no leading `~`.
fn ytdlp_output_template(dir: &str, filename: Option<&str>) -> Result<PathBuf, ApiError> {
    let folder = std::path::absolute(dir)
        .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, format!("media folder: {e}")))?;
    let folder = folder.to_string_lossy();
    let starts_variable = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '{');
    if folder.contains("$$")
        || folder
            .split('$')
            .skip(1)
            .any(|rest| rest.starts_with(starts_variable))
    {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "media downloads cannot be saved in a folder whose path contains `$name`",
        ));
    }
    Ok(PathBuf::from(folder.replace('%', "%%")).join(filename.unwrap_or("%(title)s.%(ext)s")))
}

#[cfg(test)]
mod template_tests {
    use super::ytdlp_output_template;

    #[test]
    fn a_folder_name_is_never_a_template() {
        let root = std::path::absolute("/root").expect("absolute");
        let render = |dir: &str| ytdlp_output_template(&root.join(dir).to_string_lossy(), None);
        assert_eq!(
            render("%(n|..)s").expect("literal percent"),
            root.join("%%(n|..)s").join("%(title)s.%(ext)s")
        );
        assert_eq!(
            render("Media$").expect("a trailing dollar is no variable"),
            root.join("Media$").join("%(title)s.%(ext)s")
        );
        for dir in ["$HOME", "a$b", "x/${HOME}/y", "a$$HOME", "a$$"] {
            assert!(render(dir).is_err(), "{dir}");
        }
        assert!(
            ytdlp_output_template("~x", None)
                .expect("relative")
                .is_absolute()
        );
    }
}
