//! `POST /v1/media/inspect`: what a stream or a video page offers.

use std::time::Duration;

use dm_core::error::NetError;
use dm_ipc::ApiError;
use dm_net::GuardProxy;
use dm_postproc::media::manifest::{
    DrmVerdict, MAX_MANIFEST_BYTES, ManifestInspection, ManifestKind, inspect_manifest,
};
use dm_postproc::media::probe::{MediaProbeResult, probe_ytdlp_formats};
use dm_postproc::media::runner::RunnerError;
use dm_protocol::ErrorCode;
use dm_protocol::v1::{MediaInspectRequest, MediaInspectResponse, MediaVariantDto};
use tokio_util::sync::CancellationToken;

use super::DaemonPostProc;

/// `yt-dlp` runs that only look at a page. Each one can take 100 MB of memory.
pub(super) const PARALLEL_PROBES: usize = 2;
/// Those that load a video. The others wait.
pub(super) const PARALLEL_JOBS: usize = 4;
/// The browser extension gives up after 30 s.
const INSPECT_TIMEOUT: Duration = Duration::from_secs(28);

impl DaemonPostProc {
    /// Reads `req.url` itself when it is an HLS or DASH manifest, and asks `yt-dlp` otherwise.
    pub async fn inspect_media(
        &self,
        req: MediaInspectRequest,
        cancel: CancellationToken,
    ) -> Result<MediaInspectResponse, ApiError> {
        let work = async {
            let url = req.url.clone();
            let guard = self.guard(req.allow_private_network).await?;
            if let Some(manifest) = self.fetch_manifest(req, cancel.clone()).await? {
                return Ok(manifest_reply(manifest));
            }
            let _turn = self.probes.acquire().await;
            let proxy = guard.as_ref().map(GuardProxy::url);
            probe_ytdlp_formats(&self.processor.sidecars, &url, proxy, cancel)
                .await
                .map(page_reply)
                .map_err(|error| probe_error(&error))
        };
        tokio::time::timeout(INSPECT_TIMEOUT, work)
            .await
            .unwrap_or_else(|_| {
                Err(ApiError::bad_request(
                    ErrorCode::InternalError,
                    "The site took too long to answer. Try again",
                ))
            })
    }

    /// Keeps `yt-dlp` away from private addresses while it lives, unless they are allowed. A page
    /// decides where `yt-dlp` goes.
    pub(crate) async fn guard(
        &self,
        allow_private_network: bool,
    ) -> Result<Option<GuardProxy>, ApiError> {
        if allow_private_network {
            return Ok(None);
        }
        GuardProxy::start(self.processor.transport.clone())
            .await
            .map(Some)
            .map_err(|e| ApiError::internal(e.to_string()))
    }

    /// `None` for everything but a manifest. The answer of a page does not matter then: a site may
    /// refuse a plain request, or send a page of many megabytes, and still work with `yt-dlp`. The
    /// address and all its redirects have been checked in any case.
    async fn fetch_manifest(
        &self,
        req: MediaInspectRequest,
        cancel: CancellationToken,
    ) -> Result<Option<ManifestInspection>, ApiError> {
        let answer = self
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
            .await;
        let refused = |e: NetError| ApiError::bad_request(e.to_error_code(), e.to_string());
        let must_be_manifest = names_manifest(&req.url);
        let answer = match answer {
            Ok(answer) if answer.status < 400 => answer,
            Ok(answer) if must_be_manifest => {
                let status = answer.status;
                return Err(refused(NetError::HttpStatus { status }));
            }
            Ok(_) => return Ok(None),
            Err(NetError::BodyTooLarge { .. }) if !must_be_manifest => return Ok(None),
            Err(error) => return Err(refused(error)),
        };
        let found = inspect_manifest(&answer.body, Some(&answer.final_url))
            .map_err(|e| ApiError::bad_request(ErrorCode::Conflict, e.to_string()))?;
        Ok(Some(found).filter(|m| !matches!(m.kind, ManifestKind::Unknown)))
    }
}

/// Whether the address ends like that of a manifest.
fn names_manifest(raw_url: &str) -> bool {
    let Ok(url) = url::Url::parse(raw_url) else {
        return false;
    };
    let path = url.path().to_ascii_lowercase();
    [".m3u8", ".mpd"].iter().any(|ext| path.ends_with(ext))
}

fn manifest_reply(found: ManifestInspection) -> MediaInspectResponse {
    let kind = match found.kind {
        ManifestKind::Hls => "hls",
        ManifestKind::Dash => "dash",
        ManifestKind::Unknown => "unknown",
    };
    let (drm_status, drm_systems) = match found.drm {
        DrmVerdict::Clear => ("clear", Vec::new()),
        DrmVerdict::ClearKeyAes128 => ("clear_key_aes128", Vec::new()),
        DrmVerdict::DrmUnsupported { systems } => ("drm_unsupported", systems),
    };
    MediaInspectResponse {
        kind: kind.to_owned(),
        is_live: found.is_live,
        drm_status: drm_status.to_owned(),
        drm_systems,
        variants: found
            .variants
            .into_iter()
            .map(|v| MediaVariantDto {
                url: v.url,
                bandwidth: v.bandwidth,
                resolution: v.resolution,
                codecs: v.codecs,
                mime_type: v.mime_type,
                ..MediaVariantDto::default()
            })
            .collect(),
        title: None,
        duration_ms: None,
        needs_ffmpeg: false,
    }
}

fn page_reply(found: MediaProbeResult) -> MediaInspectResponse {
    let drm_status = if found.drm_protected {
        "drm_unsupported"
    } else {
        "clear"
    };
    MediaInspectResponse {
        kind: "media".to_owned(),
        is_live: found.is_live,
        drm_status: drm_status.to_owned(),
        drm_systems: Vec::new(),
        variants: found
            .formats
            .into_iter()
            .map(|f| MediaVariantDto {
                bandwidth: f.bandwidth,
                resolution: f.resolution,
                format_selector: Some(f.format_selector),
                label: Some(f.label),
                ext: Some(f.ext),
                estimated_bytes: f.estimated_bytes,
                audio_only: f.audio_only,
                ..MediaVariantDto::default()
            })
            .collect(),
        title: found.title,
        duration_ms: found.duration_ms,
        needs_ffmpeg: found.needs_ffmpeg,
    }
}

fn probe_error(error: &RunnerError) -> ApiError {
    let message = error.to_string();
    match error {
        RunnerError::Sidecar(_) => ApiError::conflict(ErrorCode::Conflict, message),
        RunnerError::InvalidUrl(_) => ApiError::bad_request(ErrorCode::InvalidUrl, message),
        _ => ApiError::bad_request(ErrorCode::InternalError, message),
    }
}

#[cfg(test)]
mod tests {
    use super::names_manifest;

    #[test]
    fn only_the_path_tells_a_manifest() {
        for url in [
            "https://e.test/live/Index.M3U8?token=1",
            "https://e.test/a.mpd#t=1",
        ] {
            assert!(names_manifest(url), "{url}");
        }
        for url in ["https://e.test/watch?v=a.m3u8", "https://e.test/", "x"] {
            assert!(!names_manifest(url), "{url}");
        }
    }
}
