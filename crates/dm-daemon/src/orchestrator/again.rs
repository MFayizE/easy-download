//! "Download again": a complete or cancelled download starts once more, as a new one.
//!
//! A complete file stays where it is, and the new one gets a number. A cancelled download has no
//! file, so the new one takes its row. Headers and cookies are not stored, so a link that needs
//! them may ask for a new link.

use std::path::PathBuf;
use std::sync::Arc;

use dm_core::error::DbError;
use dm_ipc::{ApiError, DaemonService as _, FileRemoval};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    DownloadDetail, DownloadState, DownloadSummary, EnqueueRequest, EnqueueResponse,
    MediaEnqueueRequest, MetalinkEnqueueRequest, StreamEnqueueRequest,
};

use super::{DaemonServiceAdapter, DownloadManager, MEDIA_DB_KEY, db_to_api_error, streams};
use crate::protocols_api::{NewTorrent, TorrentChoice};
use crate::resume::{self, ResumeKind};

/// Settings key prefix of the request behind a download from a server that the row does not name
/// completely, such as `s3://` or a user name of SFTP (JSON).
pub(super) const REQUEST_KEY: &str = "dl_request";

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredRequest {
    /// Its address names no user, as everywhere in the database.
    request: EnqueueRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    username: Option<String>,
}

impl StoredRequest {
    fn into_request(self) -> Option<EnqueueRequest> {
        let mut request = self.request;
        if let Some(name) = self.username {
            let mut url = url::Url::parse(&request.url).ok()?;
            url.set_username(&name).ok()?;
            request.url = url.into();
        }
        Some(request)
    }
}

fn cannot(message: &str) -> ApiError {
    ApiError::conflict(ErrorCode::Conflict, message)
}

/// The request without headers, proxy and everything else that must not be stored. `None` when the
/// address itself may hold a secret.
pub(super) fn storable(req: &EnqueueRequest) -> Option<String> {
    let mut url = url::Url::parse(req.url.trim()).ok()?;
    if url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let mut request = req.clone();
    request.headers.clear();
    request.proxy = None;
    request.idempotency_key = None;
    request.start_paused = false;
    let username = Some(url.username().to_owned()).filter(|name| !name.is_empty());
    if username.is_some() {
        url.set_username("").ok()?;
        request.url = url.into();
    }
    serde_json::to_string(&StoredRequest { request, username }).ok()
}

impl DownloadManager {
    pub(super) async fn keep_request(
        &self,
        id: &str,
        request: Option<String>,
    ) -> Result<(), ApiError> {
        let Some(request) = request else {
            return Ok(());
        };
        self.store
            .set_setting(&format!("{REQUEST_KEY}:{id}"), request)
            .await
            .map_err(db_to_api_error)
    }

    async fn stored<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
        id: &str,
    ) -> Result<Option<T>, DbError> {
        let stored = self.store.get_setting(&format!("{key}:{id}")).await?;
        Ok(stored.and_then(|json| serde_json::from_str(&json).ok()))
    }
}

/// The tags that the new download keeps. The app asks where to save what comes from a browser, but
/// this one has its folder.
fn kept_tags(detail: &DownloadDetail, added: &str) -> Vec<String> {
    let mut tags = detail.tags.clone();
    tags.retain(|tag| tag != added && !tag.starts_with("browser:"));
    tags
}

impl DownloadManager {
    async fn torrent_again(
        self: &Arc<Self>,
        old: &DownloadSummary,
    ) -> Result<EnqueueResponse, ApiError> {
        let loaded = resume::load(&self.store, self.protocols.resume_dir(), &old.id).await;
        let Ok((desc, Some(payload))) = loaded else {
            return Err(cannot("add this torrent once more instead"));
        };
        let choice = TorrentChoice {
            dest_dir: PathBuf::from(&old.dest_dir),
            selected_files: desc.selected_files,
            allow_lan_peers: desc.allow_lan_peers,
            allow_private_network: desc.allow_private_network,
        };
        let torrent = NewTorrent::from_payload(payload, desc.is_magnet)?;
        let new = self
            .protocols
            .add_torrent(&self.store, torrent, choice, |folder| {
                self.is_watched(folder)
            })
            .await?;
        self.set_own_limit(&new.id, old.max_bps).await?;
        self.spawn_download_runner(new.id.clone(), false);
        Ok(new)
    }
}

impl DaemonServiceAdapter {
    pub(super) async fn download_again(&self, mut old: DownloadDetail) -> Result<(), ApiError> {
        self.0.add_reasons(std::slice::from_mut(&mut old.summary));
        let id = old.summary.id.clone();
        let queue = old.summary.queue.clone();
        let replaces = old.summary.state == DownloadState::Cancelled;
        let new = self.start_again(old).await?;
        if let Some(queue) = queue {
            self.0.move_to_queue(&new.id, &queue).await?;
        }
        if replaces {
            self.0.remove_download(&id, FileRemoval::Keep).await?;
        }
        Ok(())
    }

    async fn start_again(&self, old: DownloadDetail) -> Result<EnqueueResponse, ApiError> {
        let mgr = &self.0;
        let id = old.summary.id.as_str();
        let dest_dir = Some(old.summary.dest_dir.clone());
        if let Some(mut video) = mgr
            .stored::<MediaEnqueueRequest>(MEDIA_DB_KEY, id)
            .await
            .map_err(db_to_api_error)?
        {
            video.dest_dir = dest_dir;
            video.tags = kept_tags(&old, "media");
            return self.enqueue_media(video).await;
        }
        let request = mgr.stored::<StoredRequest>(REQUEST_KEY, id).await;
        let request = request.map_err(db_to_api_error)?;
        if let Some(mut request) = request.and_then(StoredRequest::into_request) {
            request.dest_dir = dest_dir;
            request.max_bps = old.summary.max_bps;
            request.tags = kept_tags(&old, "");
            return self.enqueue(request).await;
        }
        if mgr.has_mark(super::handoff::VAULT_JOB_KEY, id).await? {
            return Err(cannot("add the address of this download once more instead"));
        }
        let scheme = mgr
            .store
            .get_download_scheme(id)
            .await
            .map_err(db_to_api_error)?
            .unwrap_or_default();
        let url = old.summary.original_url.clone();
        let (detail, config) = mgr.job_snapshot(id).await.map_err(db_to_api_error)?;
        if scheme == streams::STREAM_SCHEME {
            let (variant_id, audio_id, private) = mgr.stream_choice(id).await?;
            let request = StreamEnqueueRequest {
                url,
                referrer_url: detail.referrer_url.clone(),
                headers: config.headers,
                proxy: config.proxy,
                allow_private_network: private,
                variant_id,
                audio_id,
                dest_dir,
                filename: Some(old.summary.filename.clone()),
                source_title: detail.source_title.clone(),
                start_paused: false,
                tags: kept_tags(&old, "stream"),
            };
            return self.enqueue_stream(request).await;
        }
        match ResumeKind::from_scheme(&scheme) {
            None => {}
            Some(ResumeKind::Metalink) if url.starts_with("http") => {
                let request = MetalinkEnqueueRequest {
                    xml_or_url: url,
                    dest_dir,
                    allow_private_network: config.allow_private_network,
                };
                return self.enqueue_metalink(request).await;
            }
            Some(ResumeKind::Metalink) => {
                return Err(cannot("open the file of this download once more instead"));
            }
            Some(ResumeKind::Torrent) => return mgr.torrent_again(&old.summary).await,
            Some(ResumeKind::Sftp | ResumeKind::Ftps | ResumeKind::Ftp) => {
                return Err(cannot("add the address of this download once more instead"));
            }
        }
        let request = EnqueueRequest {
            url,
            referrer_url: detail.referrer_url.clone(),
            source_title: detail.source_title.clone(),
            headers: config.headers,
            dest_dir,
            filename: config.explicit_filename,
            priority_mode: detail.summary.priority_mode,
            expected_checksum: detail.expected_checksum.clone(),
            proxy: config.proxy,
            max_conns: config.max_conns,
            max_bps: old.summary.max_bps,
            allow_private_network: config.allow_private_network,
            start_paused: false,
            tags: kept_tags(&old, ""),
            notes: Some(detail.notes.clone()).filter(|notes| !notes.is_empty()),
            allowed_hosts: config.allowed_hosts.map(|hosts| hosts.as_slice().to_vec()),
            idempotency_key: None,
            scheme: dm_protocol::v1::SchemeOptions::default(),
        };
        self.enqueue(request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(url: &str) -> EnqueueRequest {
        let request = serde_json::json!({ "url": url, "headers": { "Cookie": "id=1" } });
        serde_json::from_value(request).expect("request")
    }

    #[test]
    fn a_stored_request_keeps_the_user_name_apart_from_the_address() {
        let typed = request("sftp://some%20one@files.example/a.bin");
        let stored = storable(&typed).expect("it holds no secret");
        assert!(stored.contains("\"sftp://files.example/a.bin\""));
        assert!(!stored.contains("Cookie"));
        let stored: StoredRequest = serde_json::from_str(&stored).expect("stored");
        let again = stored.into_request().expect("address");
        assert_eq!(again.url, typed.url);
        assert_eq!(again.headers.len(), 0);
    }

    #[test]
    fn an_address_that_may_hold_a_secret_is_not_stored() {
        for url in [
            "sftp://some:one@files.example/a.bin",
            "s3://files/a.bin?token=1",
            "s3://files/a.bin#1",
        ] {
            assert_eq!(storable(&request(url)), None, "{url}");
        }
    }
}
