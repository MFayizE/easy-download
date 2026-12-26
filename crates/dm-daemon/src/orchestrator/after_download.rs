//! What happens to a file when its bytes have arrived: the minisign check before it gets its
//! final name, the post-download actions after that, and signed receipts. Also the choice of the
//! overflow folder, which is made before any byte is written.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dm_core::error::{DbError, StorageError};
use dm_core::sanitize::{SafeDestPath, resolve_safe_dest};
use dm_core::traits::MetadataStore as _;
use dm_db::SigningKeyRow;
use dm_ipc::ApiError;
use dm_postproc::archive::ArchiveFormat;
use dm_postproc::checksum::{SiblingAccess, fetch_sibling_signature};
use dm_postproc::minisign::{self, MinisignError, PublicKey, Signature};
use dm_postproc::postproc::{CompletedDownloadCtx, PostProcSettings};
use dm_postproc::receipt::ReceiptSigner;
use dm_protocol::ErrorCode;
use dm_protocol::receipt::{RECEIPT_SCHEMA, Receipt};
use dm_protocol::v1::{
    DownloadDetail, DownloadEvent, DownloadState, SignatureStatus, SignatureView,
    SigningKeyCreateRequest, SigningKeyListResponse, SigningKeyView, VerifyRequest,
};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use super::handoff::is_deceptive;
use super::unpacking::Plan;
use super::{DownloadManager, EphemeralJobConfig, FOLDER_KEY, db_to_api_error, now_epoch_ms};

/// Settings key prefix of a download's [`SignatureRecord`].
pub(super) const SIGNATURE_KEY: &str = "dl_sig";
/// Settings key prefix of the text shown with `postproc_status`.
pub(super) const POSTPROC_KEY: &str = "dl_post";
/// Settings key prefix of the overflow folder a remote caller's download may use; empty for none.
/// Without an entry the setting applies.
pub(super) const OVERFLOW_KEY: &str = "dl_overflow";

/// Name in the `RuleApplied` event of a download that went to the overflow folder.
const OVERFLOW_RULE: &str = "Overflow folder";
const SIGNATURE_FAILED: &str = "signature check failed: the file, its trusted comment or its signature was changed; \
     the file is not opened, extracted or used";
/// Budget for looking for a `.minisig` file, on top of the limits of the transport.
const SIGNATURE_FETCH_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_SIGNING_KEYS: usize = 64;
const MAX_KEY_NAME_CHARS: usize = 64;
/// How many downloads are processed at the same time.
pub(super) const PARALLEL_ACTIONS: usize = 2;
/// How long a delete waits for the actions of its download to stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// The signature of a download and what checking it gave.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SignatureRecord {
    view: SignatureView,
    /// The `.minisig` text, to check again when a key is approved later.
    text: String,
    /// The check failed after the file had its final name, so that file belongs to the download.
    #[serde(default)]
    was_completed: bool,
}

/// Answer of the search for a `.minisig` file.
pub(super) enum FoundSignature {
    Text(Vec<u8>),
    None,
    /// The job was stopped while it was looking.
    Interrupted,
}

/// The post-download actions of one download.
pub(super) struct ActionTask {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
    /// The user asked for this work on this file.
    asked_for: bool,
}

/// A completed web download, for its post-download actions.
pub(super) struct CompletedFile {
    pub final_url: String,
    pub path: PathBuf,
    pub total_bytes: u64,
    pub blake3_hex: String,
    pub sha256_hex: Option<String>,
}

fn status_only(status: SignatureStatus) -> SignatureView {
    SignatureView {
        status,
        key_id: None,
        key_name: None,
        trusted_comment: None,
    }
}

fn unreadable(error: &impl std::fmt::Display) -> ApiError {
    ApiError::internal(format!("the file cannot be read: {error}"))
}

/// Checks `signature` against the approved `keys`. Blocking: reads the whole file when one of the
/// keys made the signature.
fn check_signature(
    signature: &Signature,
    keys: &[SigningKeyRow],
    file: &Path,
) -> std::io::Result<SignatureView> {
    let key_id = signature.key_id();
    let known = keys
        .iter()
        .find(|k| k.id == key_id)
        .and_then(|row| Some((row, PublicKey::parse(&row.public_key).ok()?)));
    let Some((row, key)) = known else {
        return Ok(SignatureView {
            key_id: Some(key_id),
            ..status_only(SignatureStatus::NotVerified)
        });
    };
    let digest = minisign::digest(std::fs::File::open(file)?)?;
    let valid = signature.verify(&key, &digest);
    Ok(SignatureView {
        status: if valid {
            SignatureStatus::Verified
        } else {
            SignatureStatus::Failed
        },
        key_id: Some(key_id),
        key_name: Some(row.name.clone()),
        trusted_comment: valid.then(|| {
            signature
                .trusted_comment()
                .chars()
                .filter(|c| !is_deceptive(*c))
                .collect()
        }),
    })
}

impl DownloadManager {
    // ----- signatures -------------------------------------------------------------------------

    fn sibling_access(&self, config: &EphemeralJobConfig) -> SiblingAccess {
        SiblingAccess {
            transport: (*self.job_transport(config)).clone(),
            proxy: config.proxy.clone(),
            allow_private_network: config.allow_private_network,
        }
    }

    /// Looks for `<address>.minisig`. A daemon without approved keys and without the look for
    /// checksum files sends no extra request.
    pub(super) async fn find_signature(
        &self,
        config: &EphemeralJobConfig,
        final_url: &str,
        cancel: &CancellationToken,
    ) -> FoundSignature {
        let wanted = self
            .postproc
            .current_settings_dto()
            .sibling_checksum_autofetch
            || match self.store.list_signing_keys().await {
                Ok(keys) => !keys.is_empty(),
                Err(_) => true,
            };
        if !wanted {
            return FoundSignature::None;
        }
        let access = self.sibling_access(config);
        let fetch = fetch_sibling_signature(&access, final_url, cancel.clone());
        tokio::select! {
            biased;
            () = cancel.cancelled() => FoundSignature::Interrupted,
            found = tokio::time::timeout(SIGNATURE_FETCH_TIMEOUT, fetch) => match found {
                _ if cancel.is_cancelled() => FoundSignature::Interrupted,
                Ok(Some(raw)) => FoundSignature::Text(raw),
                Ok(None) | Err(_) => FoundSignature::None,
            }
        }
    }

    /// Checks a complete file before it gets its final name and records the result. An error
    /// means that the file must not be used.
    pub(super) async fn admit_file(
        &self,
        id: &str,
        found: Option<Vec<u8>>,
        partial: &Path,
    ) -> Result<(), String> {
        let _ = self
            .store
            .delete_setting(&format!("{SIGNATURE_KEY}:{id}"))
            .await;
        let Some(raw) = found else {
            return Ok(());
        };
        let view = match Signature::parse(&raw) {
            Err(MinisignError::Unsupported) => status_only(SignatureStatus::Unsupported),
            // Many servers answer every address with a page. That is not a signature.
            Err(_) => return Ok(()),
            Ok(signature) => self
                .checked(signature, partial.to_path_buf())
                .await
                .map_err(|e| format!("the signature could not be checked: {e}"))?,
        };
        let failed = view.status == SignatureStatus::Failed;
        let record = SignatureRecord {
            view,
            text: String::from_utf8_lossy(&raw).into_owned(),
            was_completed: false,
        };
        self.save_signature(id, &record)
            .await
            .map_err(|e| format!("the signature result could not be stored: {e}"))?;
        if failed {
            return Err(SIGNATURE_FAILED.to_owned());
        }
        Ok(())
    }

    async fn checked(&self, signature: Signature, file: PathBuf) -> Result<SignatureView, String> {
        let keys = self
            .store
            .list_signing_keys()
            .await
            .map_err(|e| e.to_string())?;
        tokio::task::spawn_blocking(move || check_signature(&signature, &keys, &file))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())
    }

    async fn save_signature(&self, id: &str, record: &SignatureRecord) -> Result<(), DbError> {
        let json = serde_json::to_string(record).map_err(|e| DbError::Backend(e.to_string()))?;
        self.store
            .set_setting(&format!("{SIGNATURE_KEY}:{id}"), json)
            .await
    }

    async fn signature_record(&self, id: &str) -> Result<Option<SignatureRecord>, DbError> {
        self.store
            .get_setting(&format!("{SIGNATURE_KEY}:{id}"))
            .await?
            .map(|json| {
                serde_json::from_str(&json)
                    .map_err(|_| DbError::Backend("damaged signature record".to_owned()))
            })
            .transpose()
    }

    /// Whether the file at the final path belongs to a download whose signature failed later.
    pub(super) async fn failed_after_completion(&self, id: &str) -> bool {
        self.signature_record(id)
            .await
            .ok()
            .flatten()
            .is_some_and(|r| r.was_completed)
    }

    /// Refuses the use of a file whose signature failed. A record that cannot be read counts as
    /// failed.
    pub(super) async fn refuse_failed_signature(&self, id: &str) -> Result<(), ApiError> {
        let failed = self.signature_record(id).await.map_or(true, |r| {
            r.is_some_and(|r| r.view.status == SignatureStatus::Failed)
        });
        if failed {
            return Err(ApiError::conflict(
                ErrorCode::LocalFileCorrupted,
                SIGNATURE_FAILED,
            ));
        }
        Ok(())
    }

    /// The signature part of `POST /v1/downloads/{id}/verify`. The state of the download follows
    /// the result.
    pub(super) async fn verify_signature(
        &self,
        detail: &DownloadDetail,
        file: &Path,
        blake3_hex: &str,
        req: &VerifyRequest,
    ) -> Result<SignatureView, ApiError> {
        let id = detail.summary.id.as_str();
        let earlier = self.signature_record(id).await.map_err(db_to_api_error)?;
        let was_completed = earlier.as_ref().is_some_and(|r| r.was_completed);
        let from = detail.summary.state;
        if from != DownloadState::Completed && !was_completed {
            // The file at this path does not belong to the download.
            return Err(ApiError::conflict(
                ErrorCode::Conflict,
                "only a completed download can be checked against a signature",
            ));
        }
        let Some(raw) = signature_text(req, file, earlier.as_ref().map(|r| r.text.as_str()))?
        else {
            return Ok(status_only(SignatureStatus::None));
        };
        let view = match Signature::parse(&raw) {
            Err(MinisignError::Unsupported) => status_only(SignatureStatus::Unsupported),
            Err(e) => return Err(ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string())),
            Ok(signature) => self
                .checked(signature, file.to_path_buf())
                .await
                .map_err(|e| unreadable(&e))?,
        };
        let failed = view.status == SignatureStatus::Failed;
        let restored = view.status == SignatureStatus::Verified
            && from == DownloadState::Failed
            && was_completed
            && detail
                .summary
                .computed_blake3
                .as_deref()
                .is_some_and(|known| known.eq_ignore_ascii_case(blake3_hex));
        // A weaker answer must not hide that the signature failed before.
        if was_completed && !failed && !restored {
            return Ok(view);
        }
        let record = SignatureRecord {
            view: view.clone(),
            text: String::from_utf8_lossy(&raw).into_owned(),
            was_completed: failed && (was_completed || from == DownloadState::Completed),
        };
        self.save_signature(id, &record)
            .await
            .map_err(db_to_api_error)?;
        if failed && from == DownloadState::Completed {
            self.stop_actions(id).await;
            self.fail_download(
                id,
                from,
                ErrorCode::LocalFileCorrupted,
                SIGNATURE_FAILED.to_owned(),
                false,
            )
            .await;
        } else if restored {
            self.store
                .update_state(id, DownloadState::Completed, false, None, None)
                .await
                .map_err(db_to_api_error)?;
            self.emit_state_change(id, from, DownloadState::Completed);
        }
        Ok(view)
    }

    pub(super) async fn signing_keys(&self) -> Result<SigningKeyListResponse, ApiError> {
        let rows = self
            .store
            .list_signing_keys()
            .await
            .map_err(db_to_api_error)?;
        Ok(SigningKeyListResponse {
            items: rows.into_iter().map(key_view).collect(),
        })
    }

    pub(super) async fn approve_signing_key(
        &self,
        req: SigningKeyCreateRequest,
    ) -> Result<SigningKeyView, ApiError> {
        let invalid = |why: String| ApiError::bad_request(ErrorCode::InvalidUrl, why);
        let name = req.name.trim();
        if !(1..=MAX_KEY_NAME_CHARS).contains(&name.chars().count()) || name.contains(is_deceptive)
        {
            return Err(invalid(
                "name must be 1 to 64 characters without control characters".to_owned(),
            ));
        }
        let key = PublicKey::parse(&req.public_key).map_err(|e| invalid(e.to_string()))?;
        let existing = self
            .store
            .list_signing_keys()
            .await
            .map_err(db_to_api_error)?;
        if existing.len() >= MAX_SIGNING_KEYS {
            return Err(ApiError::conflict(
                ErrorCode::Conflict,
                format!("at most {MAX_SIGNING_KEYS} keys can be approved"),
            ));
        }
        let row = SigningKeyRow {
            id: key.id(),
            name: name.to_owned(),
            public_key: key.to_base64(),
            created_at: now_epoch_ms(),
        };
        if !self
            .store
            .insert_signing_key(row.clone())
            .await
            .map_err(db_to_api_error)?
        {
            return Err(ApiError::conflict(
                ErrorCode::Conflict,
                "a key with this ID is already approved; remove it first",
            ));
        }
        Ok(key_view(row))
    }

    pub(super) async fn remove_signing_key(&self, id: &str) -> Result<(), ApiError> {
        if self
            .store
            .delete_signing_key(&id.to_ascii_uppercase())
            .await
            .map_err(db_to_api_error)?
        {
            Ok(())
        } else {
            Err(ApiError::not_found("no approved key has this ID"))
        }
    }

    // ----- receipts ---------------------------------------------------------------------------

    /// The signed receipt of a completed download. Its values are those recorded when the
    /// download completed, so it also shows a change made before the export.
    pub(super) async fn receipt(&self, id: &str) -> Result<Receipt, ApiError> {
        let detail = self.store.get_download(id).await.map_err(db_to_api_error)?;
        let summary = detail.summary;
        let (Some(blake3), Some(total_bytes), DownloadState::Completed) =
            (summary.computed_blake3, summary.total_bytes, summary.state)
        else {
            return Err(ApiError::conflict(
                ErrorCode::Conflict,
                "only a completed download has a receipt",
            ));
        };
        let signature = self.signature_record(id).await.map_err(db_to_api_error)?;
        let receipt = Receipt {
            schema: RECEIPT_SCHEMA.to_owned(),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            issued_at: now_epoch_ms(),
            completed_at: summary.completed_at,
            filename: summary.filename,
            total_bytes,
            blake3,
            sha256: detail.computed_sha256,
            signature_status: signature
                .as_ref()
                .map_or(SignatureStatus::None, |r| r.view.status),
            signature_key_id: signature.and_then(|r| r.view.key_id),
            source_url: plain_address(&summary.original_url),
            signer_pubkey_b64: String::new(),
            ed25519_signature_b64: String::new(),
        };
        let _unit = self.receipt_key_lock.lock().await;
        let data_dir = self.data_dir.clone();
        tokio::task::spawn_blocking(move || ReceiptSigner::open(&data_dir)?.sign(receipt))
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?
            .map_err(|e| ApiError::internal(e.to_string()))
    }

    // ----- post-download actions --------------------------------------------------------------

    /// The settings for the actions of one download, with what the user planned for it.
    fn action_settings(&self, id: &str, plan: Option<&Plan>) -> PostProcSettings {
        let mut settings = self.postproc.current_settings_runtime();
        if let Some(plan) = plan {
            settings.auto_extract = plan.extract;
            settings.delete_archive_after_extract = plan.delete_archive;
        } else {
            settings.auto_extract = self.plans.wants(id, settings.auto_extract);
        }
        settings
    }

    /// Whether anything follows when `file` is complete.
    pub(super) fn has_actions(&self, id: &str, file: &Path) -> bool {
        self.action_settings(id, None).applies_to(file)
    }

    /// Records that actions will follow, before the row says `Completed`.
    pub(super) async fn announce_actions(&self, id: &str, file: &Path) {
        if self.has_actions(id, file) {
            self.save_actions(id, "running", None).await;
        }
    }

    pub(super) async fn save_actions(&self, id: &str, status: &str, message: Option<String>) {
        // Before the event, so that who reads the row because of it sees that it still waits.
        self.plans.note_status(id, status, &self.store).await;
        let key = format!("{POSTPROC_KEY}:{id}");
        self.emit(DownloadEvent::ActionsChanged {
            id: id.to_owned(),
            status: status.to_owned(),
            message: message.clone(),
        });
        let stored = match message {
            Some(text) => self.store.set_setting(&key, text).await,
            None => self.store.delete_setting(&key).await,
        };
        let updated = self
            .store
            .update_postproc_result(id, Some(status.to_owned()), None, None, None)
            .await;
        if let Err(err) = stored.and(updated) {
            warn!(download_id = %id, error = %err, "failed storing the post-download result");
        }
    }

    /// Runs the checks and actions the user switched on, on a task of their own.
    pub(super) fn start_actions(
        self: &Arc<Self>,
        id: &str,
        config: &EphemeralJobConfig,
        file: CompletedFile,
    ) {
        let cancel = self.shutdown_token.child_token();
        let ctx = CompletedDownloadCtx {
            download_id: id.to_owned(),
            filename: file
                .path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
            final_url: file.final_url,
            file_path: file.path,
            total_bytes: Some(file.total_bytes),
            sha256_hex: file.sha256_hex,
            blake3_hex: Some(file.blake3_hex),
            archive_password: None,
            saved_passwords: Vec::new(),
            sibling: self.sibling_access(config),
            allow_private_for_test: self
                .postproc
                .webhooks_reach_private_for_test
                .load(Ordering::Relaxed),
            vt_base_url_override_for_test: None,
        };
        let mgr = Arc::clone(self);
        let (task_id, task_cancel) = (id.to_owned(), cancel.clone());
        // Held across the spawn, so that the task cannot remove its entry before it exists.
        let Ok(mut tasks) = self.actions.lock() else {
            return;
        };
        let handle = tokio::spawn(async move {
            Box::pin(mgr.run_actions(&task_id, ctx, task_cancel)).await;
            if let Ok(mut tasks) = mgr.actions.lock() {
                tasks.remove(&task_id);
            }
            mgr.offer_power_action(0);
        });
        let task = ActionTask {
            cancel,
            handle,
            asked_for: false,
        };
        tasks.insert(id.to_owned(), task);
    }

    async fn run_actions(&self, id: &str, ctx: CompletedDownloadCtx, cancel: CancellationToken) {
        let turn = tokio::select! {
            turn = self.action_turns.acquire() => turn,
            () = cancel.cancelled() => {
                self.save_actions(id, "interrupted", None).await;
                return;
            }
        };
        if turn.is_err() {
            return;
        }
        let plan = self.plans.take(id, &self.store).await;
        let mut settings = self.action_settings(id, plan.as_ref());
        let mut ctx = ctx;
        let mut others = Vec::new();
        if settings.auto_extract && ArchiveFormat::detect(&ctx.file_path).is_some() {
            others = self.missing_parts(id, &ctx.file_path).await;
            settings.auto_extract = others.is_empty();
            if let Some(plan) = plan.as_ref().filter(|_| !others.is_empty()) {
                self.leave_to_other_parts(&others, plan).await;
            }
            ctx.archive_password = plan.and_then(|plan| plan.password);
            let service = Arc::clone(&self.postproc);
            ctx.saved_passwords = tokio::task::spawn_blocking(move || {
                let saved = service.saved_archive_passwords();
                saved.into_iter().map(dm_protocol::Redacted::new).collect()
            })
            .await
            .unwrap_or_default();
            if settings.auto_extract {
                self.save_actions(id, "running", Some("Extracting".to_owned()))
                    .await;
            }
        }
        let report = self.postproc.processor.run(&settings, &ctx, cancel).await;
        let status = if report.needs_password {
            "needs_password"
        } else {
            &report.status
        };
        let waits = (!others.is_empty() && report.blocked_by.is_none())
            .then(|| "Extracted when the other parts are complete".to_owned());
        self.save_actions(id, status, report.message().or(waits))
            .await;
        let _ = self
            .store
            .update_postproc_result(
                id,
                None,
                report
                    .av_verdict
                    .as_ref()
                    .map(dm_postproc::av::AvVerdict::as_db_label),
                report
                    .vt_result
                    .as_ref()
                    .and_then(|v| serde_json::to_string(v).ok()),
                report
                    .extracted_to
                    .map(|p| p.to_string_lossy().into_owned()),
            )
            .await;
    }

    /// Runs work on a complete file that the user asked for. `doing` says what it is, and `work`
    /// returns the status and the text for the user. There is one piece of work for each download
    /// at a time.
    pub(super) async fn start_work<W, F>(
        self: &Arc<Self>,
        id: &str,
        doing: String,
        work: W,
    ) -> Result<(), ApiError>
    where
        W: FnOnce(Arc<Self>, CancellationToken) -> F + Send + 'static,
        F: Future<Output = (&'static str, String)> + Send + 'static,
    {
        let cancel = self.shutdown_token.child_token();
        let (mgr, own_id, stop) = (Arc::clone(self), id.to_owned(), cancel.clone());
        // The task waits until its entry exists and the download says what is done with it.
        let (go, ready) = tokio::sync::oneshot::channel::<()>();
        {
            let mut tasks = self
                .actions
                .lock()
                .map_err(|_| ApiError::internal("lock poisoned"))?;
            if tasks.contains_key(id) {
                return Err(ApiError::conflict(
                    ErrorCode::Conflict,
                    "other work on this file is not done yet",
                ));
            }
            let handle = tokio::spawn(async move {
                let _ = ready.await;
                let (status, message) = work(Arc::clone(&mgr), stop).await;
                mgr.save_actions(&own_id, status, Some(message)).await;
                if let Ok(mut tasks) = mgr.actions.lock() {
                    tasks.remove(&own_id);
                }
                mgr.offer_power_action(0);
            });
            let task = ActionTask {
                cancel,
                handle,
                asked_for: true,
            };
            tasks.insert(id.to_owned(), task);
        }
        self.save_actions(id, "running", Some(doing)).await;
        let _ = go.send(());
        Ok(())
    }

    /// Stops the work that the user asked for. Checks go on.
    pub(super) async fn stop_work(&self, id: &str) {
        let runs = self
            .actions
            .lock()
            .is_ok_and(|tasks| tasks.get(id).is_some_and(|task| task.asked_for));
        if runs {
            self.stop_actions(id).await;
        }
    }

    /// Stops the actions of a download and waits for them.
    pub(super) async fn stop_actions(&self, id: &str) {
        let task = self.actions.lock().ok().and_then(|mut t| t.remove(id));
        if let Some(task) = task {
            task.cancel.cancel();
            let _ = tokio::time::timeout(STOP_TIMEOUT, task.handle).await;
        }
    }

    /// The tasks to wait for at shutdown; all of them have been told to stop.
    pub(super) fn stop_all_actions(&self) -> Vec<JoinHandle<()>> {
        self.actions
            .lock()
            .map(|mut tasks| {
                tasks
                    .drain()
                    .map(|(_, task)| {
                        task.cancel.cancel();
                        task.handle
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Starts the countdown of an armed sleep or shutdown when nothing is left to do. `own` is the
    /// number of running entries that belong to the caller.
    pub(super) fn offer_power_action(&self, own: usize) {
        let idle = self.running.lock().is_ok_and(|r| r.len() <= own)
            && self.pending_queue.lock().is_ok_and(|q| q.is_empty())
            && self.actions.lock().is_ok_and(|t| t.is_empty());
        if idle
            && !self.shutdown_token.is_cancelled()
            && let Some(event) = self.postproc.take_armed_power_event()
        {
            self.emit(event);
        }
    }

    /// Fills the parts of a detail that come from the checks and actions after a download.
    pub(super) async fn add_after_download(&self, detail: &mut DownloadDetail) {
        let id = detail.summary.id.as_str();
        detail.postproc_message = self
            .store
            .get_setting(&format!("{POSTPROC_KEY}:{id}"))
            .await
            .ok()
            .flatten();
        detail.signature = match self.signature_record(id).await {
            Ok(record) => record.map(|r| r.view),
            Err(_) => Some(status_only(SignatureStatus::Failed)),
        };
    }

    // ----- overflow folder --------------------------------------------------------------------

    /// The overflow folder that the current caller's new download may use, to be stored with it.
    /// `None` for local callers, who follow the setting.
    pub(super) fn caller_overflow(&self) -> Option<String> {
        dm_ipc::caller::is_remote().then(|| self.overflow_for_caller().unwrap_or_default())
    }

    /// The overflow folder, unless it lies outside what the current caller may use.
    pub(super) fn overflow_for_caller(&self) -> Option<String> {
        let dir = self.current_settings().overflow_dir?;
        dm_ipc::caller::jail_required_path(&dir).ok()
    }

    /// Decides where a new download of `size` bytes goes. `Ok(None)`: it fits where it is.
    /// `Err`: it fits nowhere, and the error has the sizes of the normal destination.
    pub(super) async fn overflow_for_job(
        &self,
        id: &str,
        destination: &Path,
        size: u64,
    ) -> Result<Option<PathBuf>, StorageError> {
        let folder = match self
            .store
            .get_setting(&format!("{OVERFLOW_KEY}:{id}"))
            .await
        {
            Ok(Some(own)) => Some(own),
            Ok(None) => self.current_settings().overflow_dir,
            Err(e) => return Err(StorageError::Io(e.to_string())),
        };
        self.choose_folder(destination, folder.as_deref(), |volume| {
            self.storage.check_volume(volume, size)
        })
    }

    /// The overflow folder when `fits` refuses the volume of `destination` and accepts the one of
    /// the overflow folder. Creates nothing.
    pub(super) fn choose_folder(
        &self,
        destination: &Path,
        overflow: Option<&str>,
        fits: impl Fn(&dm_platform::VolumeInfo) -> Result<(), StorageError>,
    ) -> Result<Option<PathBuf>, StorageError> {
        // A volume that cannot be asked is left to the write itself.
        let Ok(volume) = self.storage.nearest_volume(destination) else {
            return Ok(None);
        };
        let Err(refused) = fits(&volume) else {
            return Ok(None);
        };
        let other = overflow
            .map(Path::new)
            .filter(|dir| dir.is_absolute() && !super::same_folder(dir, destination))
            // Also false when the drive is not connected.
            .filter(|dir| dm_platform::folder_is_writable(dir))
            .filter(|dir| {
                self.storage
                    .nearest_volume(dir)
                    .is_ok_and(|volume| fits(&volume).is_ok())
            });
        other.map(|dir| Some(dir.to_path_buf())).ok_or(refused)
    }

    /// Pins the job to `folder`, so that no later run chooses again.
    pub(super) async fn move_to_overflow(
        &self,
        id: &str,
        folder: &Path,
        planned: &SafeDestPath,
    ) -> Result<SafeDestPath, (ErrorCode, String)> {
        let name = planned
            .final_path()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dest =
            resolve_safe_dest(folder, &name).map_err(|e| (e.to_error_code(), e.to_string()))?;
        self.pin_folder(id, folder).await?;
        Ok(dest)
    }

    /// Later runs of the job use `folder`, also after a restart of the daemon.
    pub(super) async fn pin_folder(
        &self,
        id: &str,
        folder: &Path,
    ) -> Result<(), (ErrorCode, String)> {
        self.store
            .set_setting(
                &format!("{FOLDER_KEY}:{id}"),
                folder.to_string_lossy().into_owned(),
            )
            .await
            .map_err(|e| (e.to_error_code(), e.to_string()))?;
        self.remember_folder(id, folder);
        Ok(())
    }

    pub(super) fn remember_folder(&self, id: &str, folder: &Path) {
        if let Ok(mut map) = self.ephemeral.lock()
            && let Some(config) = map.get_mut(id)
        {
            config.explicit_dest_dir = Some(folder.to_path_buf());
        }
    }

    pub(super) fn tell_overflow(&self, id: &str, category: &str, folder: &Path) {
        self.emit(DownloadEvent::RuleApplied {
            id: id.to_owned(),
            rule_id: None,
            rule_name: Some(OVERFLOW_RULE.to_owned()),
            category: category.to_owned(),
            dest_dir: folder.to_string_lossy().into_owned(),
        });
    }
}

/// The `.minisig` text for a verify request: the named file, else the one beside the download,
/// else the one found beside its address.
fn signature_text(
    req: &VerifyRequest,
    file: &Path,
    earlier: Option<&str>,
) -> Result<Option<Vec<u8>>, ApiError> {
    let read = |path: &Path| {
        use std::io::Read as _;
        let mut raw = Vec::new();
        std::fs::File::open(path)?
            .take(minisign::MAX_SIGNATURE_BYTES as u64 + 1)
            .read_to_end(&mut raw)?;
        Ok::<_, std::io::Error>(raw)
    };
    if let Some(path) = &req.signature_path {
        let path = dm_ipc::caller::jail_required_path(path)?;
        // One answer for every reason, so that it says nothing about other files.
        return read(Path::new(&path)).map(Some).map_err(|_| {
            ApiError::bad_request(ErrorCode::InvalidUrl, "the signature file cannot be read")
        });
    }
    let mut beside = file.as_os_str().to_owned();
    beside.push(".minisig");
    let beside = PathBuf::from(beside);
    if beside.is_file() && dm_ipc::caller::jail_stored_path(&beside).is_ok() {
        return read(&beside).map(Some).map_err(|e| unreadable(&e));
    }
    Ok(earlier.map(|text| text.as_bytes().to_vec()))
}

fn key_view(row: SigningKeyRow) -> SigningKeyView {
    SigningKeyView {
        id: row.id,
        name: row.name,
        public_key: row.public_key,
        created_at: row.created_at,
    }
}

/// The address without user information, query and fragment.
fn plain_address(raw: &str) -> String {
    let Ok(mut url) = url::Url::parse(raw) else {
        return String::new();
    };
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    url.into()
}

#[cfg(test)]
mod tests {
    use super::plain_address;

    #[test]
    fn the_address_in_a_receipt_has_no_credentials_and_no_query() {
        assert_eq!(
            plain_address("https://user:secret@files.example/a%20b.zip?token=1#part"),
            "https://files.example/a%20b.zip"
        );
        assert_eq!(plain_address("not an address"), "");
    }
}
