//! Saved remote daemons and the hand-off of a download to one of them (`RF-3`).
//!
//! A remote is reached only through [`IpcClient::connect_remote`]: HTTPS, verified by the OS trust
//! store or by a pinned leaf certificate, without redirects. That client is separate from the
//! download transport, so a saved remote on a private address opens nothing for downloads. The API
//! key lives in the OS credential store and is read for each hand-off.

use std::sync::Arc;
use std::time::Duration;

use dm_db::SavedRemoteRow;
use dm_ipc::{ApiError, IpcClient, IpcError, LeafPin, TlsPolicy};
use dm_postproc::vault::{SecretKind, VaultError};
use dm_protocol::v1::{
    DownloadDetail, DownloadState, EnqueueRequest, EnqueueResponse, HandoffRequest,
    HandoffResponse, HandoffView, PriorityMode, SavedRemoteCreateRequest, SavedRemoteListResponse,
    SavedRemoteView, SchemeOptions,
};
use dm_protocol::{ErrorCode, Redacted};
use http::StatusCode;
use sha2::{Digest as _, Sha256};

use super::{DownloadManager, EphemeralJobConfig, MEDIA_DB_KEY, db_to_api_error, now_epoch_ms};

/// Settings key prefix of the [`HandoffView`] of a download.
pub(super) const HANDOFF_KEY: &str = "dl_handoff";
/// Settings key prefix that marks a download whose request was built with vault credentials.
pub(super) const VAULT_JOB_KEY: &str = "dl_vault";

const MAX_SAVED_REMOTES: usize = 32;
const MAX_LABEL_CHARS: usize = 64;
/// Longest accepted [`EnqueueRequest::idempotency_key`].
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;
/// Budget for both requests of a hand-off.
const HANDOFF_TIMEOUT: Duration = Duration::from_secs(45);
/// How much of a remote's own error text is shown.
const MAX_REMOTE_TEXT_CHARS: usize = 300;

/// Checks the shape of an idempotency key and that `url` may have one.
pub(super) fn check_idempotency_key(key: &str, url: &str) -> Result<(), ApiError> {
    let shape = (1..=MAX_IDEMPOTENCY_KEY_BYTES).contains(&key.len())
        && key.bytes().all(|b| b.is_ascii_graphic());
    if !shape {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "idempotency_key must be 1 to 128 visible ASCII characters",
        ));
    }
    if !is_http(url) {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "idempotency_key needs an http or https URL",
        ));
    }
    Ok(())
}

fn is_http(url: &str) -> bool {
    let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme);
    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
}

/// Characters that could make a label or a remote's message look like something else.
pub(super) fn is_deceptive(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{61c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{2069}'
                | '\u{feff}'
        )
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::bad_request(ErrorCode::InvalidUrl, message)
}

/// The reason without the prefix that suits a local connection.
fn reason(err: IpcError) -> String {
    match err {
        IpcError::Protocol(why) | IpcError::DaemonUnavailable(why) => why,
        other => other.to_string(),
    }
}

fn tls_policy(pin: Option<&str>) -> Result<TlsPolicy, ApiError> {
    pin.map_or(Ok(TlsPolicy::PlatformVerifier), |pin| {
        pin.parse::<LeafPin>()
            .map(TlsPolicy::PinnedLeaf)
            .map_err(|e| invalid(e.to_string()))
    })
}

fn vault_error(err: &VaultError) -> ApiError {
    ApiError::internal(format!("the credential store failed: {err}"))
}

fn view(row: SavedRemoteRow) -> SavedRemoteView {
    SavedRemoteView {
        id: row.id,
        label: row.label,
        url: row.url,
        pin_sha256: row.pin_sha256,
        created_at: row.created_at,
    }
}

/// What a remote says is shown to the user, so it is cleaned, shortened and freed of the key, which
/// a hostile server could send back.
fn remote_text(raw: &str, key: &Redacted<String>) -> String {
    raw.replace(key.expose_secret().as_str(), "[REDACTED]")
        .chars()
        .filter(|c| !is_deceptive(*c))
        .take(MAX_REMOTE_TEXT_CHARS)
        .collect()
}

/// A failed hand-off. Never `401`: the caller's own credential for this daemon is fine.
fn handoff_error(err: IpcError, key: &Redacted<String>) -> ApiError {
    let (code, message, retryable) = match err {
        IpcError::Unauthorized(_) => (
            ErrorCode::Unauthorized,
            "the remote daemon refused the API key".to_owned(),
            false,
        ),
        IpcError::Api {
            code,
            message,
            retryable,
            ..
        } => (
            code,
            format!(
                "the remote daemon refused the download: {}",
                remote_text(&message, key)
            ),
            retryable,
        ),
        other => (
            ErrorCode::InternalError,
            format!("the hand-off failed: {}", remote_text(&reason(other), key)),
            true,
        ),
    };
    ApiError::new(StatusCode::BAD_GATEWAY, code, message, retryable)
}

/// The same download with the same URL always has the same key, so a retry after a lost response
/// or a restart finds the job the remote already has. A refreshed URL is a new job.
fn handoff_key(id: &str, url: &str) -> String {
    use std::fmt::Write as _;
    let mut key = format!("handoff-{id}-");
    for byte in &Sha256::digest(url.as_bytes())[..16] {
        let _ = write!(key, "{byte:02x}");
    }
    key
}

/// Everything the remote is told about a download.
fn remote_request(
    detail: &DownloadDetail,
    config: &EphemeralJobConfig,
    send_headers: bool,
) -> EnqueueRequest {
    EnqueueRequest {
        url: detail.summary.original_url.clone(),
        referrer_url: None,
        source_title: None,
        headers: if send_headers {
            config.headers.clone()
        } else {
            std::collections::BTreeMap::new()
        },
        dest_dir: None,
        filename: Some(detail.summary.filename.clone()),
        priority_mode: PriorityMode::default(),
        expected_checksum: detail.expected_checksum.clone(),
        proxy: None,
        max_conns: None,
        max_bps: None,
        allow_private_network: false,
        start_paused: false,
        tags: Vec::new(),
        notes: None,
        allowed_hosts: None,
        idempotency_key: Some(handoff_key(
            &detail.summary.id,
            &detail.summary.original_url,
        )),
        scheme: SchemeOptions::default(),
    }
}

/// Sends the download. The key leaves this machine only after the TLS handshake has verified the
/// remote.
async fn send(client: &IpcClient, req: &EnqueueRequest) -> Result<EnqueueResponse, IpcError> {
    let health = client.health().await?;
    if !health.supports_allowed_hosts {
        // It would ignore the idempotency key, so a retry could create a second job.
        return Err(IpcError::Protocol(
            "the remote daemon is too old; update it and try again".to_owned(),
        ));
    }
    let accepted = client.enqueue(req).await?;
    let plain_id = (1..=64).contains(&accepted.id.len())
        && accepted
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !plain_id {
        return Err(IpcError::Protocol(
            "the remote daemon sent an unexpected answer".to_owned(),
        ));
    }
    // An earlier hand-off made this job, and it goes on only when somebody resumes it there.
    if matches!(
        accepted.state,
        DownloadState::Cancelled | DownloadState::Failed
    ) {
        return Err(IpcError::Protocol(
            "the remote daemon already has this download, but it was cancelled or failed there; \
             resume or remove it on the remote"
                .to_owned(),
        ));
    }
    Ok(accepted)
}

impl DownloadManager {
    pub(super) async fn list_remotes(&self) -> Result<SavedRemoteListResponse, ApiError> {
        let rows = self
            .store
            .list_saved_remotes()
            .await
            .map_err(db_to_api_error)?;
        Ok(SavedRemoteListResponse {
            items: rows.into_iter().map(view).collect(),
        })
    }

    pub(super) async fn add_remote(
        &self,
        req: SavedRemoteCreateRequest,
    ) -> Result<SavedRemoteView, ApiError> {
        let label = req.label.trim();
        if !(1..=MAX_LABEL_CHARS).contains(&label.chars().count()) || label.contains(is_deceptive) {
            return Err(invalid(
                "label must be 1 to 64 characters without control characters",
            ));
        }
        let policy = tls_policy(req.pin_sha256.as_deref())?;
        let pin_sha256 = match &policy {
            TlsPolicy::PinnedLeaf(pin) => Some(pin.to_hex()),
            TlsPolicy::PlatformVerifier => None,
        };
        // Checks the URL, the pin and the key without opening a connection.
        IpcClient::connect_remote(&req.url, req.api_key.clone(), policy)
            .map_err(|e| invalid(reason(e)))?;

        let _unit = self.remotes_lock.lock().await;
        let existing = self
            .store
            .list_saved_remotes()
            .await
            .map_err(db_to_api_error)?;
        if existing.len() >= MAX_SAVED_REMOTES {
            return Err(ApiError::conflict(
                ErrorCode::Conflict,
                format!("at most {MAX_SAVED_REMOTES} remotes can be saved"),
            ));
        }
        if existing
            .iter()
            .any(|r| r.label.to_lowercase() == label.to_lowercase())
        {
            return Err(ApiError::conflict(
                ErrorCode::Conflict,
                "a saved remote already has this label",
            ));
        }
        let row = SavedRemoteRow {
            id: uuid::Uuid::now_v7().to_string(),
            label: label.to_owned(),
            url: req.url.trim_end_matches('/').to_owned(),
            pin_sha256,
            created_at: now_epoch_ms(),
        };
        let kind = SecretKind::RemoteApiKey(row.id.clone());
        let api_key = req.api_key;
        self.with_vault(move |vault| vault.set(&kind, &api_key))
            .await?;
        if let Err(err) = self.store.insert_saved_remote(row.clone()).await {
            let kind = SecretKind::RemoteApiKey(row.id);
            let _ = self.with_vault(move |vault| vault.delete(&kind)).await;
            return Err(db_to_api_error(err));
        }
        Ok(view(row))
    }

    pub(super) async fn delete_remote(&self, id: String) -> Result<(), ApiError> {
        let _unit = self.remotes_lock.lock().await;
        self.saved_remote(&id).await?;
        // The key goes first: a remote without a key can be deleted again, a key without a remote
        // would be forgotten in the credential store.
        let kind = SecretKind::RemoteApiKey(id.clone());
        self.with_vault(move |vault| vault.delete(&kind)).await?;
        self.store
            .delete_saved_remote(&id)
            .await
            .map_err(db_to_api_error)?;
        Ok(())
    }

    /// Gives the download to the remote and records it there. The local job is not touched.
    pub(super) async fn send_handoff(
        &self,
        id: &str,
        req: HandoffRequest,
    ) -> Result<HandoffResponse, ApiError> {
        let (detail, config) = self.job_snapshot(id).await.map_err(db_to_api_error)?;
        self.check_transferable(id, &config).await?;
        let remote = self.saved_remote(&req.remote_id).await?;
        let kind = SecretKind::RemoteApiKey(remote.id.clone());
        let key = self
            .with_vault(move |vault| vault.get(&kind))
            .await?
            .ok_or_else(|| {
                ApiError::conflict(
                    ErrorCode::Conflict,
                    "the API key of this remote is not stored any more (portable mode keeps it \
                     only until the daemon stops); remove the remote and add it again",
                )
            })?;
        let client = IpcClient::connect_remote(
            &remote.url,
            key.clone(),
            tls_policy(remote.pin_sha256.as_deref())?,
        )
        .map_err(|e| invalid(reason(e)))?;

        let request = remote_request(&detail, &config, req.send_headers);
        let accepted = tokio::time::timeout(HANDOFF_TIMEOUT, Box::pin(send(&client, &request)))
            .await
            .unwrap_or_else(|_| {
                Err(IpcError::Protocol(
                    "the remote daemon did not answer in time".to_owned(),
                ))
            })
            .map_err(|e| handoff_error(e, &key))?;

        let handoff = HandoffView {
            remote_id: remote.id,
            remote_label: remote.label,
            remote_download_id: accepted.id,
            handed_off_at: now_epoch_ms(),
        };
        let stored =
            serde_json::to_string(&handoff).map_err(|e| ApiError::internal(e.to_string()))?;
        self.store
            .set_setting(&format!("{HANDOFF_KEY}:{id}"), stored)
            .await
            .map_err(db_to_api_error)?;
        Ok(HandoffResponse {
            handoff,
            withheld_headers: if req.send_headers {
                Vec::new()
            } else {
                config.headers.into_keys().collect()
            },
        })
    }

    /// Only a plain web download can be described completely by a URL, a name and a checksum.
    async fn check_transferable(
        &self,
        id: &str,
        config: &EphemeralJobConfig,
    ) -> Result<(), ApiError> {
        let refuse = |why: &str| Err(ApiError::conflict(ErrorCode::Conflict, why));
        let scheme = self
            .store
            .get_download_scheme(id)
            .await
            .map_err(db_to_api_error)?
            .unwrap_or_default();
        if self.has_mark(VAULT_JOB_KEY, id).await?
            || matches!(scheme.as_str(), "ftp" | "ftps" | "sftp")
        {
            return refuse(
                "this download uses credentials from the vault, which are never sent to a remote",
            );
        }
        if !matches!(scheme.as_str(), "http" | "https") || self.has_mark(MEDIA_DB_KEY, id).await? {
            return refuse("only http and https file downloads can be handed off");
        }
        if config.allowed_hosts.is_some() {
            return refuse(
                "this download is limited to certain hosts, and a hand-off would lose that limit",
            );
        }
        Ok(())
    }

    /// Whether `{prefix}:{id}` is stored.
    pub(super) async fn has_mark(&self, prefix: &str, id: &str) -> Result<bool, ApiError> {
        self.store
            .get_setting(&format!("{prefix}:{id}"))
            .await
            .map(|value| value.is_some())
            .map_err(db_to_api_error)
    }

    /// Fills the parts of a detail that only local callers see.
    pub(super) async fn add_local_details(&self, detail: &mut DownloadDetail) {
        let id = &detail.summary.id;
        detail.handoff = self
            .store
            .get_setting(&format!("{HANDOFF_KEY}:{id}"))
            .await
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str(&json).ok());
        detail.request_header_names = self
            .ephemeral
            .lock()
            .ok()
            .and_then(|map| map.get(id).map(|c| c.headers.keys().cloned().collect()))
            .unwrap_or_default();
    }

    async fn saved_remote(&self, id: &str) -> Result<SavedRemoteRow, ApiError> {
        self.store
            .list_saved_remotes()
            .await
            .map_err(db_to_api_error)?
            .into_iter()
            .find(|row| row.id == id)
            .ok_or_else(|| ApiError::not_found("saved remote not found"))
    }

    /// Runs a credential store call, which may block, away from the async threads.
    async fn with_vault<T: Send + 'static>(
        &self,
        call: impl FnOnce(&dyn dm_postproc::vault::SecretVault) -> Result<T, VaultError>
        + Send
        + 'static,
    ) -> Result<T, ApiError> {
        let vault = Arc::clone(&self.postproc.processor.vault);
        tokio::task::spawn_blocking(move || call(vault.as_ref()))
            .await
            .map_err(|_| ApiError::internal("the credential store call failed"))?
            .map_err(|e| vault_error(&e))
    }
}

/// Whether a handed-off download in this state would go on by itself.
pub(super) const fn continues_locally(state: DownloadState) -> bool {
    matches!(
        state,
        DownloadState::Queued
            | DownloadState::Probing
            | DownloadState::Running
            | DownloadState::Paused
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idempotency_keys_have_a_strict_shape_and_need_a_web_url() {
        let url = "https://example.com/f";
        assert!(check_idempotency_key("handoff-1", url).is_ok());
        assert!(check_idempotency_key(&"k".repeat(128), "HTTP://example.com").is_ok());
        for bad in ["", "a b", "a\nb", "schl\u{fc}ssel", &"k".repeat(129)] {
            assert!(check_idempotency_key(bad, url).is_err(), "{bad:?}");
        }
        for other in ["ftp://example.com/f", "s3://bucket/f", "example.com"] {
            assert!(check_idempotency_key("k", other).is_err(), "{other}");
        }
    }

    #[test]
    fn the_handoff_key_depends_on_the_download_and_its_url_only() {
        let key = handoff_key("0190-a", "https://example.com/f?token=secret");
        assert_eq!(
            key,
            handoff_key("0190-a", "https://example.com/f?token=secret")
        );
        assert_ne!(key, handoff_key("0190-a", "https://example.com/f"));
        assert_ne!(
            key,
            handoff_key("0190-b", "https://example.com/f?token=secret")
        );
        assert!(!key.contains("secret"));
        assert!(check_idempotency_key(&key, "https://example.com").is_ok());
    }

    #[test]
    fn what_a_remote_says_is_cleaned_and_never_repeats_the_key() {
        let key = Redacted::new("ddk_abcdefgh_secret".to_owned());
        let hostile = format!(
            "bad \u{1b}[31m\u{202e}key ddk_abcdefgh_secret {}",
            "x".repeat(9_000)
        );
        let err = handoff_error(
            IpcError::Api {
                status: 400,
                code: ErrorCode::InvalidUrl,
                message: hostile,
                retryable: false,
            },
            &key,
        );
        let text = err.envelope.error.message;
        assert!(!text.contains("ddk_abcdefgh_secret") && text.contains("[REDACTED]"));
        assert!(!text.contains(is_deceptive));
        assert!(text.chars().count() < 400);

        let err = handoff_error(IpcError::Unauthorized("no".to_owned()), &key);
        assert_eq!(err.status, StatusCode::BAD_GATEWAY);
    }
}
