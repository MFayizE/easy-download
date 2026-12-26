//! Phase 4 M4.3 daemon IPC handlers (`sidecars`, `media`, `extract`, `preview`,
//! `postproc/settings`, write-only `vault`, and session-only `power-action`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};

use dm_core::traits::{IntegrityVerifier as _, MetadataStore as _};
use dm_db::SqliteStore;
use dm_ipc::ApiError;
use dm_net::SecureHttpTransport;
use dm_postproc::archive::{ArchiveFormat, ExtractRequest, extract_beside};
use dm_postproc::av::{AvConfig, AvEngine};
use dm_postproc::hooks::HookConfig;
use dm_postproc::media::private_temp::sweep_stale;
use dm_postproc::media::runner::{RunnerError, YtDlpOptions, prepare_ytdlp};
use dm_postproc::postproc::{PostProcSettings, PostProcessor, SessionPowerAction};
use dm_postproc::sidecars::{
    InstallProgress, ReleaseSource, SidecarError, SidecarKind, SidecarManager, SidecarManifest,
    SidecarOrigin, SidecarRecord, SidecarVariant, ToolVersion,
};
use dm_postproc::vault::{SecretKind, SecretVault, build_default_vault};
use dm_postproc::webhooks::{WebhookConfig, WebhookTemplate};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    AvConfigDto, ChecksumAlgo, DownloadDetail, DownloadEvent, DownloadState,
    ExtractDownloadRequest, ExtractDownloadResponse, HookConfigDto, MediaEnqueueRequest,
    PostProcSettingsDto, PostProcSettingsView, PowerActionRequest, PowerActionResponse,
    PreviewDownloadResponse, SessionPowerActionDto, SidecarApprovePathRequest,
    SidecarInstallRequest, SidecarProgressDto, SidecarStatusDto, SidecarUpdateDto,
    VaultConfiguredView, VaultWriteRequest, WebhookConfigDto,
};
use dm_protocols::site_login::{FindLogin, Login};
use tokio_util::sync::CancellationToken;

mod media;

pub const POSTPROC_SETTINGS_DB_KEY: &str = "postproc_settings";
/// Labels of the archive passwords in the vault (JSON list).
const ARCHIVE_PASSWORDS_DB_KEY: &str = "archive_password_labels";
/// The sites that have a login in the vault (JSON list).
const SITE_LOGINS_DB_KEY: &str = "site_logins";
const MAX_TRIED_PASSWORDS: usize = 32;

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
    proxy_password: bool,
    site_logins: BTreeSet<String>,
}

/// Daemon-owned Phase 4 post-processing state.
pub struct DaemonPostProc {
    pub processor: Arc<PostProcessor>,
    settings: RwLock<PostProcSettingsDto>,
    vault_labels: Mutex<VaultLabelIndex>,
    probes: tokio::sync::Semaphore,
    /// `yt-dlp` runs that load something, for which the queue of downloads does not count.
    pub(crate) media_turns: tokio::sync::Semaphore,
    /// Lets webhooks reach a private address. Only tests set it.
    pub webhooks_reach_private_for_test: AtomicBool,
}

/// Whether the file at `path` is the one that the user expects.
pub(crate) async fn matches_checksum(
    detail: &DownloadDetail,
    path: &Path,
    verifier: Option<&dm_storage::LocalIntegrityVerifier>,
) -> bool {
    let Some(spec) = &detail.expected_checksum else {
        return false;
    };
    let known = match (verifier, spec.algo) {
        (Some(verifier), algo) => verifier.compute_digest(path, algo).await.ok(),
        (None, ChecksumAlgo::Blake3) => detail.summary.computed_blake3.clone(),
        (None, ChecksumAlgo::Sha256) => detail.computed_sha256.clone(),
        _ => None,
    };
    known.is_some_and(|actual| actual.eq_ignore_ascii_case(&spec.hex))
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
        if let Ok(true) = processor.vault.has(&SecretKind::ProxyPassword) {
            labels.proxy_password = true;
        }
        for (key, list) in [
            (ARCHIVE_PASSWORDS_DB_KEY, &mut labels.archive_passwords),
            (SITE_LOGINS_DB_KEY, &mut labels.site_logins),
        ] {
            let saved = store.get_setting(key).await.ok().flatten();
            *list = serde_json::from_str(&saved.unwrap_or_default()).unwrap_or_default();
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
        // Nothing of this daemon runs yet, so whatever is there belongs to a dead one.
        sweep_stale(processor.sidecars.data_dir());
        processor.sidecars.sweep_unlisted_versions();
        Self {
            processor,
            settings: RwLock::new(loaded_settings),
            vault_labels: Mutex::new(labels),
            probes: tokio::sync::Semaphore::new(media::PARALLEL_PROBES),
            media_turns: tokio::sync::Semaphore::new(media::PARALLEL_JOBS),
            webhooks_reach_private_for_test: AtomicBool::new(false),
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
            proxy_password: guard.proxy_password,
            site_logins: guard.site_logins.iter().cloned().collect(),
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
        let sidecars = &self.processor.sidecars;
        let manifest = sidecars
            .load_manifest()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(SidecarKind::ALL
            .into_iter()
            .map(|kind| sidecar_status(kind, &manifest, sidecars.install_progress(kind)))
            .collect())
    }

    fn current_sidecar(&self, kind: SidecarKind) -> Result<SidecarStatusDto, ApiError> {
        let sidecars = &self.processor.sidecars;
        let manifest = sidecars
            .load_manifest()
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(sidecar_status(
            kind,
            &manifest,
            sidecars.install_progress(kind),
        ))
    }

    /// Without addresses, `yt-dlp` and Deno come from their official release, where both hash
    /// sources are checked, and `FFmpeg` is the one build with a known hash. The older form with three addresses still works for every tool but
    /// Deno, which arrives as an archive, and Node, which is never installed.
    pub async fn install_sidecar(
        &self,
        name: &str,
        req: SidecarInstallRequest,
        cancel: CancellationToken,
    ) -> Result<SidecarStatusDto, ApiError> {
        let kind = parse_sidecar_kind(name)?;
        if !req.license_accepted {
            return Err(ApiError::bad_request(
                ErrorCode::Conflict,
                "explicit license acceptance is required before installing sidecars",
            ));
        }
        let sidecars = &self.processor.sidecars;
        let transport = &self.processor.transport;
        if kind == SidecarKind::Node {
            return Err(sidecar_error(&SidecarError::NoManagedInstall(kind)));
        }
        let named =
            req.binary_url.is_some() || req.checksums_url.is_some() || req.asset_name.is_some();
        if kind.has_managed_install() && !named {
            sidecars
                .install_release(
                    transport,
                    &ReleaseSource::github(),
                    kind,
                    req.version.as_deref(),
                    req.license_accepted,
                    cancel,
                )
                .await
                .map_err(|e| sidecar_error(&e))?;
            return self.current_sidecar(kind);
        }
        if kind == SidecarKind::Deno {
            return Err(ApiError::bad_request(
                ErrorCode::InvalidUrl,
                "Deno is installed only from its official release",
            ));
        }
        let variant = parse_sidecar_variant(&req.variant)?;
        let required = |value: &Option<String>, name: &str| {
            value.clone().ok_or_else(|| {
                ApiError::bad_request(ErrorCode::InvalidUrl, format!("{name} is required"))
            })
        };
        let has_minimum = kind.minimum_version().is_some();
        sidecars
            .install_managed_sidecar(
                transport,
                kind,
                variant,
                req.license_accepted,
                &required(&req.binary_url, "binary_url")?,
                &required(&req.checksums_url, "checksums_url")?,
                &required(&req.asset_name, "asset_name")?,
                false, // Never allow private network on IPC install route.
                // A minimum is not enforced on what the caller says the version is.
                req.version.filter(|_| !has_minimum),
                cancel.clone(),
            )
            .await
            .map_err(|e| sidecar_error(&e))?;
        if has_minimum {
            sidecars
                .confirm_version(kind, cancel)
                .await
                .map_err(|e| sidecar_error(&e))?;
        }
        self.current_sidecar(kind)
    }

    pub async fn approve_sidecar_path(
        &self,
        name: &str,
        req: &SidecarApprovePathRequest,
        cancel: CancellationToken,
    ) -> Result<SidecarStatusDto, ApiError> {
        let kind = parse_sidecar_kind(name)?;
        let variant = match req.variant.as_deref() {
            Some(v) => parse_sidecar_variant(v)?,
            None if kind == SidecarKind::Ffmpeg => SidecarVariant::Lgpl,
            None => SidecarVariant::Upstream,
        };
        self.processor
            .sidecars
            .approve_local_program(kind, Path::new(&req.path), variant, cancel)
            .await
            .map_err(|e| sidecar_error(&e))?;
        let mut status = self.current_sidecar(kind)?;
        status.origin = Some("user_approved_path".to_owned());
        Ok(status)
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

    pub async fn check_sidecar_update(
        &self,
        name: &str,
        cancel: CancellationToken,
    ) -> Result<SidecarUpdateDto, ApiError> {
        if name == "downdeck" {
            return self.check_own_update(cancel).await;
        }
        let kind = parse_sidecar_kind(name)?;
        let found = self
            .processor
            .sidecars
            .check_update(
                &self.processor.transport,
                &ReleaseSource::github(),
                kind,
                cancel,
            )
            .await
            .map_err(|e| sidecar_error(&e))?;
        Ok(SidecarUpdateDto {
            installed: found.installed,
            latest: found.latest,
            minimum: kind.minimum_version().map(str::to_owned),
            update_available: found.update_available,
            download_bytes: found.download_bytes,
        })
    }

    /// Only looks: the app shows where the new version is, and the user installs it.
    async fn check_own_update(
        &self,
        cancel: CancellationToken,
    ) -> Result<SidecarUpdateDto, ApiError> {
        let latest = ReleaseSource::github()
            .newest_downdeck(&self.processor.transport, cancel)
            .await
            .map_err(|e| sidecar_error(&e))?;
        let installed = env!("CARGO_PKG_VERSION");
        Ok(SidecarUpdateDto {
            update_available: ToolVersion::parse(installed).is_some_and(|here| here < latest),
            installed: Some(installed.to_owned()),
            latest: latest.to_string(),
            minimum: None,
            download_bytes: 0,
        })
    }

    pub async fn rollback_sidecar(&self, name: &str) -> Result<SidecarStatusDto, ApiError> {
        let kind = parse_sidecar_kind(name)?;
        let sidecars = self.processor.sidecars.clone();
        tokio::task::spawn_blocking(move || sidecars.rollback(kind))
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
            .map_err(|e| sidecar_error(&e))?;
        self.current_sidecar(kind)
    }

    pub fn validate_media_enqueue(
        &self,
        req: &MediaEnqueueRequest,
        default_dest_dir: &str,
    ) -> Result<YtDlpOptions, ApiError> {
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
            verified_ffmpeg: None,
            js_runtime: None,
            cookies_file: None,
            proxy: None,
        };
        // Reports a missing, changed or outdated tool now. The job verifies again when it starts.
        prepare_ytdlp(&self.processor.sidecars, &opts).map_err(|e| match e {
            RunnerError::Sidecar(e) => ApiError::conflict(ErrorCode::Conflict, e.to_string()),
            e => ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()),
        })?;
        Ok(opts)
    }

    pub async fn extract_download(
        self: &Arc<Self>,
        store: &SqliteStore,
        hash_verifier: Option<&dm_storage::LocalIntegrityVerifier>,
        id: &str,
        req: ExtractDownloadRequest,
    ) -> Result<ExtractDownloadResponse, ApiError> {
        let detail = store
            .get_download(id)
            .await
            .map_err(|e| ApiError::not_found(e.to_string()))?;
        let archive_path = crate::orchestrator::DownloadManager::complete_file(&detail)?;
        if ArchiveFormat::detect(&archive_path).is_none() {
            return Err(ApiError::bad_request(
                ErrorCode::Conflict,
                "unsupported archive format",
            ));
        }
        let mut ereq = ExtractRequest::new(&archive_path, "");
        ereq.password = req.password.map(|r| r.expose_secret().to_owned());
        ereq.delete_archive_after_extract = req.delete_archive;
        ereq.require_checksum_verified = detail.expected_checksum.is_some();
        ereq.checksum_verified =
            req.delete_archive && matches_checksum(&detail, &archive_path, hash_verifier).await;
        let service = Arc::clone(self);
        let (folder, report) = tokio::task::spawn_blocking(move || {
            extract_beside(&service.processor.sidecars, ereq, || {
                service.saved_archive_passwords()
            })
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?;

        let _ = store
            .update_postproc_result(
                id,
                Some("extracted".to_owned()),
                None,
                None,
                Some(folder.to_string_lossy().into_owned()),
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
        if matches!(sk, SecretKind::SiteLogin(_))
            && Login::parse(req.secret.expose_secret()).is_none()
        {
            return Err(ApiError::bad_request(
                ErrorCode::InvalidUrl,
                "a login is `name:password`, and the name may have no colon",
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
            SecretKind::ProxyPassword => labels.proxy_password = true,
            SecretKind::SiteLogin(site) => {
                labels.site_logins.insert(site);
            }
            // Saved remotes keep their own list; the vault routes never name this kind.
            SecretKind::RemoteApiKey(_) => {}
        }
        Ok(())
    }

    /// Writes down which archive passwords and logins there are. The vault cannot list them.
    pub async fn save_labels(&self, store: &SqliteStore) -> Result<(), ApiError> {
        let lists = {
            let labels = self.labels();
            [
                (
                    ARCHIVE_PASSWORDS_DB_KEY,
                    serde_json::to_string(&labels.archive_passwords),
                ),
                (
                    SITE_LOGINS_DB_KEY,
                    serde_json::to_string(&labels.site_logins),
                ),
            ]
        };
        for (key, json) in lists {
            let json = json.map_err(|e| ApiError::internal(e.to_string()))?;
            let saved = store.set_setting(key, json).await;
            saved.map_err(|e| ApiError::internal(e.to_string()))?;
        }
        Ok(())
    }

    /// [`Self::site_login`] for the transport and for file servers.
    pub fn find_login(self: &Arc<Self>) -> FindLogin {
        let this = Arc::downgrade(self);
        Arc::new(move |site| {
            let this = this.clone();
            Box::pin(async move {
                let find = move || this.upgrade()?.site_login(&site);
                tokio::task::spawn_blocking(find).await.ok().flatten()
            })
        })
    }

    /// The login for a site. Blocking: some systems ask the user first.
    pub fn site_login(&self, site: &str) -> Option<Login> {
        if !self.labels().site_logins.contains(site) {
            return None;
        }
        let kind = SecretKind::SiteLogin(site.to_owned());
        let secret = self.processor.vault.get(&kind).ok().flatten()?;
        Login::parse(secret.expose_secret())
    }

    fn labels(&self) -> std::sync::MutexGuard<'_, VaultLabelIndex> {
        self.vault_labels
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The archive passwords in the vault. Blocking: some systems ask the user first.
    pub fn saved_archive_passwords(&self) -> Vec<String> {
        let labels = self.labels().archive_passwords.clone();
        labels
            .into_iter()
            .take(MAX_TRIED_PASSWORDS)
            .filter_map(|label| {
                let kind = SecretKind::ArchivePassword(label);
                let secret = self.processor.vault.get(&kind).ok().flatten()?;
                Some(secret.expose_secret().to_owned())
            })
            .collect()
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
            SecretKind::ProxyPassword => labels.proxy_password = false,
            SecretKind::SiteLogin(site) => {
                labels.site_logins.remove(&site);
            }
            // Saved remotes keep their own list; the vault routes never name this kind.
            SecretKind::RemoteApiKey(_) => {}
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
    let name = raw.to_ascii_lowercase();
    match name.as_str() {
        "yt_dlp" | "ytdlp" => Some(SidecarKind::YtDlp),
        "sevenzip" | "seven_zip" => Some(SidecarKind::SevenZip),
        name => SidecarKind::from_name(name),
    }
    .ok_or_else(|| ApiError::not_found(format!("unknown sidecar `{raw}`")))
}

fn sidecar_error(error: &SidecarError) -> ApiError {
    match error {
        SidecarError::NoPreviousVersion(_) | SidecarError::NotInstalled(_) => {
            ApiError::not_found(error.to_string())
        }
        _ => ApiError::bad_request(ErrorCode::Conflict, error.to_string()),
    }
}

fn sidecar_status(
    kind: SidecarKind,
    manifest: &SidecarManifest,
    installing: Option<InstallProgress>,
) -> SidecarStatusDto {
    let current = manifest.entries.get(&kind);
    let previous = manifest.previous.get(&kind);
    let version = |r: &SidecarRecord| r.version.as_deref().and_then(ToolVersion::parse);
    let minimum = kind.minimum_version().and_then(ToolVersion::parse);
    let default_variant = if kind == SidecarKind::Ffmpeg {
        SidecarVariant::Lgpl
    } else {
        SidecarVariant::Upstream
    };
    let usable = |r: &SidecarRecord| {
        minimum
            .as_ref()
            .is_none_or(|min| version(r).is_some_and(|v| v >= *min))
    };
    SidecarStatusDto {
        name: kind.as_str().to_owned(),
        installed: current.is_some(),
        path: current.map(|r| r.path.to_string_lossy().into_owned()),
        sha256_hex: current.map(|r| r.sha256_hex.clone()),
        variant: current.map(|r| variant_str(r.variant).to_owned()),
        origin: current.map(|r| {
            match r.origin {
                SidecarOrigin::Managed => "managed",
                SidecarOrigin::UserApprovedPath => "userapprovedpath",
            }
            .to_owned()
        }),
        version: current.and_then(|r| r.version.clone()),
        license_disclosure: SidecarVariant::license_disclosure(
            kind,
            current.map_or(default_variant, |r| r.variant),
        )
        .to_owned(),
        managed_install: kind.has_managed_install(),
        installing: installing.map(|p| SidecarProgressDto {
            done_bytes: p.done,
            total_bytes: p.total,
        }),
        minimum_version: kind.minimum_version().map(str::to_owned),
        below_minimum: current.is_some_and(|r| !usable(r)),
        previous_version: previous
            .filter(|r| usable(r))
            .map(|r| r.version.clone().unwrap_or_else(|| "unknown".to_owned())),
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
        "proxy_password" => Ok(SecretKind::ProxyPassword),
        "site_login" => {
            let site = label.and_then(|l| url::Url::parse(l.trim()).ok());
            let site = site.and_then(|url| dm_net::login::site_of(&url));
            site.map(SecretKind::SiteLogin).ok_or_else(|| {
                ApiError::bad_request(
                    ErrorCode::InvalidUrl,
                    "site_login vault entry requires the address of the site as `label`",
                )
            })
        }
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
