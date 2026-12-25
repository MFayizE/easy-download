//! Extraction that the user asks for: of a complete archive now, of any other when it is complete.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dm_core::traits::MetadataStore as _;
use dm_db::SqliteStore;
use dm_ipc::ApiError;
use dm_postproc::archive::{
    ArchiveError, ArchiveFormat, ExtractRequest, extract_beside, split_part,
};
use dm_protocol::v1::{
    DownloadDetail, DownloadState, DownloadSummary, ExtractDownloadRequest,
    ExtractDownloadResponse, ListFilter,
};
use dm_protocol::{ErrorCode, Redacted};
use serde::{Deserialize, Serialize};
use tracing::warn;

use super::{DownloadManager, db_to_api_error};
use crate::postproc_api::matches_checksum;

/// Settings key: what to do with archives that are not complete yet (JSON object). Passwords are
/// never in it.
const PLANS_KEY: &str = "extract_plans_v1";
/// More downloads than this are not searched for the other parts of an archive.
const MAX_LOOKED_AT: u32 = 1000;

/// What happens to one archive when it is complete, whatever the settings say.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Plan {
    pub(super) extract: bool,
    #[serde(default)]
    pub(super) delete_archive: bool,
    /// Only in memory: after a restart the user is asked again.
    #[serde(skip)]
    pub(super) password: Option<Redacted<String>>,
}

#[derive(Default)]
pub(super) struct Plans {
    known: Mutex<BTreeMap<String, Plan>>,
    /// Orders the writes.
    saving: tokio::sync::Mutex<()>,
}

impl Plans {
    pub(super) async fn load(store: &SqliteStore) -> Self {
        let json = store.get_setting(PLANS_KEY).await.ok().flatten();
        let known = json.and_then(|json| serde_json::from_str(&json).ok());
        Self {
            known: Mutex::new(known.unwrap_or_default()),
            ..Self::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Plan>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a complete `file` is extracted: as planned for it, or `usual`.
    pub(super) fn wants(&self, id: &str, usual: bool) -> bool {
        self.lock().get(id).map_or(usual, |plan| plan.extract)
    }

    /// The plan, for the one that follows it now.
    pub(super) async fn take(&self, id: &str, store: &SqliteStore) -> Option<Plan> {
        let plan = self.lock().remove(id)?;
        if let Err(error) = self.save(store).await {
            warn!(error = %error.envelope.error.message, "could not save what to extract");
        }
        Some(plan)
    }

    /// Fills in what is planned for each row.
    pub(super) fn describe(&self, rows: &mut [DownloadSummary]) {
        let plans = self.lock();
        for row in rows.iter_mut() {
            row.extract = plans.get(&row.id).map(|plan| plan.extract);
        }
    }

    /// A complete archive that waits for its password stays planned, and the list says so, until
    /// work on the file ends in another way.
    pub(super) async fn note_status(&self, id: &str, status: &str, store: &SqliteStore) {
        match status {
            // Not decided yet.
            "running" | "interrupted" => return,
            "needs_password" => {}
            _ => {
                self.take(id, store).await;
                return;
            }
        }
        let waits = Plan {
            extract: true,
            ..Plan::default()
        };
        if let Err(error) = self.set(id, waits, store).await {
            warn!(error = %error.envelope.error.message, "could not save what to extract");
        }
    }

    async fn save(&self, store: &SqliteStore) -> Result<(), ApiError> {
        let _order = self.saving.lock().await;
        let json =
            serde_json::to_string(&*self.lock()).map_err(|e| ApiError::internal(e.to_string()))?;
        store
            .set_setting(PLANS_KEY, json)
            .await
            .map_err(db_to_api_error)
    }

    async fn set(&self, id: &str, plan: Plan, store: &SqliteStore) -> Result<(), ApiError> {
        self.lock().insert(id.to_owned(), plan);
        self.save(store).await
    }
}

/// How an extraction ended, as the status and the text for the user.
pub(super) fn outcome(result: &Result<(PathBuf, u64), ArchiveError>) -> (&'static str, String) {
    match result {
        Ok((folder, files)) => {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            let files = if *files == 1 {
                "1 file".to_owned()
            } else {
                format!("{files} files")
            };
            (
                "extracted",
                format!("Extracted {files} to the folder {name}"),
            )
        }
        Err(ArchiveError::InvalidPassword) => (
            "needs_password",
            "This archive needs a password, or the one given is wrong".to_owned(),
        ),
        Err(error) => ("not_extracted", format!("Not extracted: {error}")),
    }
}

impl DownloadManager {
    /// The complete file of a download, for work that the user asks for.
    pub(super) fn complete_file(detail: &DownloadDetail) -> Result<PathBuf, ApiError> {
        let refused = |why: &str| ApiError::conflict(ErrorCode::Conflict, why);
        if detail.summary.state != DownloadState::Completed {
            return Err(refused("the download is not complete yet"));
        }
        if detail.postproc_status.as_deref() == Some("blocked") {
            return Err(refused("a check failed for this file, so it is not opened"));
        }
        let file = detail.summary.final_path.as_deref().map(PathBuf::from);
        let file = file.ok_or_else(|| refused("the file is missing"))?;
        dm_ipc::caller::jail_stored_path(&file)?;
        if file.is_file() {
            Ok(file)
        } else {
            Err(refused("the file is missing"))
        }
    }

    /// Extracts a complete archive now, and any other when it is complete.
    pub(super) async fn extract_in_background(
        self: &Arc<Self>,
        id: &str,
        req: ExtractDownloadRequest,
    ) -> Result<ExtractDownloadResponse, ApiError> {
        let detail = self.store.get_download(id).await;
        let detail = detail.map_err(db_to_api_error)?;
        let answer = |format: &str| ExtractDownloadResponse {
            format: format.to_owned(),
            files_extracted: 0,
            bytes_written: 0,
            motw_applied: 0,
            unwrapped_root: None,
            archive_deleted: false,
        };
        let state = detail.summary.state;
        let plan = Plan {
            extract: true,
            delete_archive: req.delete_archive,
            password: req.password,
        };
        if state != DownloadState::Completed {
            dm_ipc::caller::jail_stored_path(Path::new(&detail.summary.dest_dir))?;
            if state == DownloadState::Cancelled {
                return Err(ApiError::conflict(
                    ErrorCode::Conflict,
                    "the download was cancelled",
                ));
            }
            self.plans.set(id, plan, &self.store).await?;
            // It may have become complete just before that, and then nobody took the plan.
            let now = self.store.get_download(id).await.map_err(db_to_api_error)?;
            if now.summary.state == DownloadState::Completed
                && let Some(plan) = self.plans.take(id, &self.store).await
            {
                self.start_extraction(id, &now, plan).await?;
            }
            return Ok(answer("later"));
        }
        self.start_extraction(id, &detail, plan).await?;
        Ok(answer("now"))
    }

    /// The user does not want an extraction, even when the settings ask for it.
    pub(super) async fn plan_no_extraction(&self, id: &str) -> Result<(), ApiError> {
        self.plans.set(id, Plan::default(), &self.store).await
    }

    async fn start_extraction(
        self: &Arc<Self>,
        id: &str,
        detail: &DownloadDetail,
        plan: Plan,
    ) -> Result<(), ApiError> {
        let file = Self::complete_file(detail)?;
        if ArchiveFormat::detect(&file).is_none() {
            return Err(ApiError::conflict(
                ErrorCode::Conflict,
                "this is not an archive that Downdeck can extract",
            ));
        }
        let detail = detail.clone();
        let task_id = id.to_owned();
        let doing = "Extracting".to_owned();
        self.start_work(id, doing, move |mgr, cancel| async move {
            let Some(Ok(_turn)) = cancel.run_until_cancelled(mgr.action_turns.acquire()).await
            else {
                return ("not_extracted", "Stopped".to_owned());
            };
            let mut req = ExtractRequest::new(&file, Path::new(""));
            req.password = plan
                .password
                .map(|secret| secret.expose_secret().to_owned());
            req.cancel = Some(cancel.clone());
            req.delete_archive_after_extract = plan.delete_archive;
            req.require_checksum_verified = detail.expected_checksum.is_some();
            req.checksum_verified =
                plan.delete_archive && matches_checksum(&detail, &file, Some(&mgr.verifier)).await;
            let service = Arc::clone(&mgr.postproc);
            let work = tokio::task::spawn_blocking(move || {
                extract_beside(&service.processor.sidecars, req, || {
                    service.saved_archive_passwords()
                })
            });
            let result = match work.await {
                Ok(result) => result.map(|(folder, report)| (folder, report.files_extracted)),
                Err(error) => Err(ArchiveError::Corrupt(error.to_string())),
            };
            if cancel.is_cancelled() {
                return ("not_extracted", "Stopped".to_owned());
            }
            if let Ok((folder, _)) = &result {
                let folder = Some(folder.to_string_lossy().into_owned());
                let _ = mgr
                    .store
                    .update_postproc_result(&task_id, None, None, None, folder)
                    .await;
            }
            outcome(&result)
        })
        .await
    }

    /// Other downloads that load more parts of the archive `file`, which belongs to `id`.
    pub(super) async fn missing_parts(&self, id: &str, file: &Path) -> Vec<String> {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let Some((set, _)) = split_part(&name) else {
            return Vec::new();
        };
        let folder = file.parent();
        let filter = ListFilter::default();
        let rows = self.store.list_downloads(&filter, MAX_LOOKED_AT, None);
        rows.await
            .unwrap_or_default()
            .into_iter()
            .filter(|row| {
                row.id != id
                    && !matches!(
                        row.state,
                        DownloadState::Completed | DownloadState::Cancelled | DownloadState::Failed
                    )
                    && Some(Path::new(&row.dest_dir)) == folder
                    && split_part(&row.filename).is_some_and(|(other, _)| other == set)
            })
            .map(|row| row.id)
            .collect()
    }

    /// The last part that becomes complete extracts the archive, in the same way as `plan`.
    pub(super) async fn leave_to_other_parts(&self, others: &[String], plan: &Plan) {
        for other in others {
            let known = self
                .plans
                .lock()
                .get(other)
                .is_some_and(|p| p.password.is_some());
            if !known && let Err(error) = self.plans.set(other, plan.clone(), &self.store).await {
                warn!(error = %error.envelope.error.message, "could not save what to extract");
            }
        }
    }
}
