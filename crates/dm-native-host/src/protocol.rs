//! Closed, typed Native Messaging protocol v1 (Phase 3 design §3.4.1).
//!
//! Rules enforced here and by a source-scanning test at the bottom of this file:
//! * every request type is `#[serde(deny_unknown_fields)]`;
//! * no request (or response) type uses the dynamic-JSON value type, untagged enums, or
//!   flattened structs — the typed decode is the only decode;
//! * duplicate object keys are rejected *before* typed decoding ([`crate::frame::reject_duplicate_keys`]);
//! * error frames carry a closed code and a **fixed English message** (never echoed input).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::frame::{self, FrameError};
use crate::sanitize::{self, ConsentFlags, SanitizeError};

/// `native_protocol_version` spoken by this host.
pub const NATIVE_PROTOCOL_VERSION: u32 = 1;
/// Maximum `enqueue` batch size.
pub const MAX_ITEMS: usize = 500;

// ---------------------------------------------------------------------------------------------
// Requests (extension -> host)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    Chrome,
    Firefox,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientInfo {
    pub kind: ClientKind,
    pub ext_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Intercept,
    ContextMenu,
    Linkgrabber,
    StreamSniffer,
}

/// Maximum page-title length in bytes.
pub const MAX_TITLE_BYTES: usize = 512;

/// Maximum `enqueue` batch size for `source: "stream_sniffer"`.
pub const MAX_STREAM_SNIFFER_ITEMS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Consent {
    pub cookies: bool,
    pub authorization: bool,
}

impl From<Consent> for ConsentFlags {
    fn from(c: Consent) -> Self {
        Self {
            cookies: c.cookies,
            authorization: c.authorization,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub url: String,
    pub referrer: Option<String>,
    pub title: Option<String>,
    pub filename_hint: Option<String>,
    pub size_hint: Option<u64>,
    pub mime_hint: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub consent: Consent,
}

/// What `enqueue_media` asks for (page URL handed to the daemon's `yt-dlp` sidecar).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaItem {
    pub url: String,
    pub filename: Option<String>,
    pub source_title: Option<String>,
    pub dest_dir: Option<String>,
    pub format_selector: Option<String>,
    pub allow_playlist: bool,
    pub embed: Embed,
}

/// What `yt-dlp` puts into the file of a video, where the site has it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Embed {
    pub subtitles: bool,
    pub chapters: bool,
    pub thumbnail: bool,
}

/// What `enqueue_stream` asks for. `Request` lists the same fields itself because flattened
/// types are not allowed here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamItem {
    pub url: String,
    pub referrer: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub consent: Consent,
    pub variant_id: Option<u32>,
    pub audio_id: Option<u32>,
    pub filename: Option<String>,
    pub dest_dir: Option<String>,
    pub source_title: Option<String>,
}

/// A decoded request. Every variant carries the protocol version `v` and correlation id `rid`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Hello {
        v: u32,
        rid: u32,
        client: ClientInfo,
    },
    Status {
        v: u32,
        rid: u32,
    },
    Enqueue {
        v: u32,
        rid: u32,
        source: Source,
        start_paused: Option<bool>,
        items: Vec<Item>,
    },
    Confirm {
        v: u32,
        rid: u32,
        id: String,
        commit: Option<bool>,
    },
    AbortHandoff {
        v: u32,
        rid: u32,
        id: String,
    },
    ListAttention {
        v: u32,
        rid: u32,
        cursor: Option<String>,
    },
    Refresh {
        v: u32,
        rid: u32,
        id: String,
        new_url: String,
        referrer: Option<String>,
        headers: Option<BTreeMap<String, String>>,
        consent: Consent,
    },
    PauseAll {
        v: u32,
        rid: u32,
    },
    ResumeAll {
        v: u32,
        rid: u32,
    },
    Subscribe {
        v: u32,
        rid: u32,
    },
    Unsubscribe {
        v: u32,
        rid: u32,
    },
    StartDaemon {
        v: u32,
        rid: u32,
    },
    InspectStream {
        v: u32,
        rid: u32,
        url: String,
        referrer: Option<String>,
        headers: Option<BTreeMap<String, String>>,
        consent: Consent,
    },
    EnqueueStream {
        v: u32,
        rid: u32,
        url: String,
        referrer: Option<String>,
        headers: Option<BTreeMap<String, String>>,
        consent: Consent,
        variant_id: Option<u32>,
        audio_id: Option<u32>,
        filename: Option<String>,
        dest_dir: Option<String>,
        source_title: Option<String>,
    },
    InspectMedia {
        v: u32,
        rid: u32,
        url: String,
    },
    EnqueueMedia {
        v: u32,
        rid: u32,
        url: String,
        filename: Option<String>,
        source_title: Option<String>,
        dest_dir: Option<String>,
        format_selector: Option<String>,
        #[serde(default)]
        allow_playlist: bool,
        #[serde(default)]
        embed_subtitles: bool,
        #[serde(default)]
        embed_chapters: bool,
        #[serde(default)]
        embed_thumbnail: bool,
    },
}

impl Request {
    /// The correlation id of any request.
    #[must_use]
    pub const fn rid(&self) -> u32 {
        match self {
            Self::Hello { rid, .. }
            | Self::Status { rid, .. }
            | Self::Enqueue { rid, .. }
            | Self::Confirm { rid, .. }
            | Self::AbortHandoff { rid, .. }
            | Self::ListAttention { rid, .. }
            | Self::Refresh { rid, .. }
            | Self::PauseAll { rid, .. }
            | Self::ResumeAll { rid, .. }
            | Self::Subscribe { rid, .. }
            | Self::Unsubscribe { rid, .. }
            | Self::StartDaemon { rid, .. }
            | Self::InspectStream { rid, .. }
            | Self::EnqueueStream { rid, .. }
            | Self::InspectMedia { rid, .. }
            | Self::EnqueueMedia { rid, .. } => *rid,
        }
    }

    /// Field-level semantic limits that serde cannot express. Does not touch the network.
    pub fn validate_limits(&self) -> Result<(), ErrorCode> {
        match self {
            Self::Hello { client, .. } => {
                if client.ext_version.is_empty()
                    || client.ext_version.len() > 32
                    || client.ext_version.chars().any(char::is_control)
                {
                    return Err(ErrorCode::InvalidRequest);
                }
            }
            Self::Enqueue {
                source,
                start_paused,
                items,
                ..
            } => {
                if items.is_empty() {
                    return Err(ErrorCode::InvalidRequest);
                }
                if items.len() > MAX_ITEMS {
                    return Err(ErrorCode::TooManyItems);
                }
                if *source == Source::Intercept && (*start_paused == Some(true) || items.len() != 1)
                {
                    return Err(ErrorCode::InvalidRequest);
                }
                if *source == Source::StreamSniffer && items.len() > MAX_STREAM_SNIFFER_ITEMS {
                    return Err(ErrorCode::TooManyItems);
                }
            }
            Self::Confirm { id, .. } | Self::AbortHandoff { id, .. } | Self::Refresh { id, .. } => {
                sanitize::validate_download_id(id).map_err(ErrorCode::from_sanitize)?;
            }
            Self::ListAttention { cursor, .. } => {
                if cursor.as_ref().is_some_and(|c| {
                    c.is_empty() || c.len() > 128 || c.chars().any(char::is_control)
                }) {
                    return Err(ErrorCode::InvalidRequest);
                }
            }
            Self::Status { .. }
            | Self::PauseAll { .. }
            | Self::ResumeAll { .. }
            | Self::Subscribe { .. }
            | Self::Unsubscribe { .. }
            | Self::StartDaemon { .. }
            | Self::InspectStream { .. }
            | Self::EnqueueStream { .. }
            | Self::InspectMedia { .. }
            | Self::EnqueueMedia { .. } => {}
        }
        Ok(())
    }
}

impl Item {
    /// Applies URL/filename/header sanitization and the per-field length limits.
    pub fn validate(&self) -> Result<ValidatedItem, ErrorCode> {
        let url = sanitize::validate_url(&self.url).map_err(ErrorCode::from_sanitize)?;
        let referrer = self
            .referrer
            .as_deref()
            .map(sanitize::validate_url)
            .transpose()
            .map_err(ErrorCode::from_sanitize)?;
        let filename = self
            .filename_hint
            .as_deref()
            .map(sanitize::sanitize_filename_hint)
            .transpose()
            .map_err(ErrorCode::from_sanitize)?;
        if self
            .title
            .as_ref()
            .is_some_and(|t| t.len() > MAX_TITLE_BYTES || t.chars().any(char::is_control))
            || self
                .mime_hint
                .as_ref()
                .is_some_and(|m| m.len() > 127 || m.chars().any(char::is_control))
        {
            return Err(ErrorCode::InvalidRequest);
        }
        let headers = match &self.headers {
            Some(h) => sanitize::sanitize_headers(h, self.consent.into())
                .map_err(ErrorCode::from_sanitize)?,
            None => sanitize::SanitizedHeaders::default(),
        };
        Ok(ValidatedItem {
            url,
            referrer,
            title: self.title.clone(),
            filename,
            headers: headers.headers,
            dropped_headers: headers.dropped,
            expected: ExpectedFile {
                size: self.size_hint,
                mime: self.mime_hint.clone(),
            },
        })
    }
}

/// What the browser reported about the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExpectedFile {
    pub size: Option<u64>,
    pub mime: Option<String>,
}

impl ExpectedFile {
    /// The type decides only against a web page: browsers correct other types by themselves.
    #[must_use]
    pub fn compare(&self, size: Option<u64>, mime: Option<&str>) -> Match {
        match (self.size, size) {
            (Some(expected), Some(size)) if expected == size => Match::Yes,
            (Some(_), Some(_)) => Match::No,
            _ if mime.is_some_and(is_page) && !self.mime.as_deref().is_some_and(is_page) => {
                Match::No
            }
            _ => Match::Unknown,
        }
    }
}

fn is_page(mime: &str) -> bool {
    let kind = mime.split(';').next().unwrap_or_default().trim();
    kind.eq_ignore_ascii_case("text/html") || kind.eq_ignore_ascii_case("application/xhtml+xml")
}

/// Validated `refresh` parameters (produced by [`validate_refresh`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedRefresh {
    pub id: String,
    pub new_url: String,
    pub referrer: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub dropped_headers: u32,
}

/// Validates `refresh` arguments with the exact same URL/header/consent sanitizer rules as
/// [`Item::validate`].
pub fn validate_refresh(
    id: &str,
    new_url: &str,
    referrer: Option<&str>,
    headers: Option<&BTreeMap<String, String>>,
    consent: Consent,
) -> Result<ValidatedRefresh, ErrorCode> {
    let valid_id = sanitize::validate_download_id(id).map_err(ErrorCode::from_sanitize)?;
    let valid_url = sanitize::validate_url(new_url).map_err(ErrorCode::from_sanitize)?;
    let valid_ref = referrer
        .map(sanitize::validate_url)
        .transpose()
        .map_err(ErrorCode::from_sanitize)?;
    let sanitized = match headers {
        Some(h) => {
            sanitize::sanitize_headers(h, consent.into()).map_err(ErrorCode::from_sanitize)?
        }
        None => sanitize::SanitizedHeaders::default(),
    };
    Ok(ValidatedRefresh {
        id: valid_id.to_owned(),
        new_url: valid_url,
        referrer: valid_ref,
        headers: sanitized.headers,
        dropped_headers: sanitized.dropped,
    })
}

/// Sanitized `inspect_stream` request payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedInspectStream {
    pub url: String,
    pub referrer: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub dropped_headers: u32,
}

/// Validates `inspect_stream` arguments using the exact same URL/header/consent rules.
pub fn validate_inspect_stream(
    url: &str,
    referrer: Option<&str>,
    headers: Option<&BTreeMap<String, String>>,
    consent: Consent,
) -> Result<ValidatedInspectStream, ErrorCode> {
    let valid_url = sanitize::validate_url(url).map_err(ErrorCode::from_sanitize)?;
    let valid_ref = referrer
        .map(sanitize::validate_url)
        .transpose()
        .map_err(ErrorCode::from_sanitize)?;
    let sanitized = match headers {
        Some(h) => {
            sanitize::sanitize_headers(h, consent.into()).map_err(ErrorCode::from_sanitize)?
        }
        None => sanitize::SanitizedHeaders::default(),
    };
    Ok(ValidatedInspectStream {
        url: valid_url,
        referrer: valid_ref,
        headers: sanitized.headers,
        dropped_headers: sanitized.dropped,
    })
}

/// Sanitized `enqueue_media` request payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedMedia {
    pub url: String,
    pub filename: Option<String>,
    pub source_title: Option<String>,
    pub dest_dir: Option<PathBuf>,
    pub format_selector: Option<String>,
    pub allow_playlist: bool,
    pub embed: Embed,
}

fn check_title(title: Option<&str>) -> Result<(), ErrorCode> {
    match title {
        Some(t) if t.len() > MAX_TITLE_BYTES || t.chars().any(char::is_control) => {
            Err(ErrorCode::InvalidRequest)
        }
        _ => Ok(()),
    }
}

impl MediaItem {
    /// Applies URL, file-name, folder and format-selector sanitization.
    pub fn validate(&self) -> Result<ValidatedMedia, ErrorCode> {
        let url = sanitize::validate_url(&self.url).map_err(ErrorCode::from_sanitize)?;
        let filename = self
            .filename
            .as_deref()
            .map(sanitize::sanitize_filename_hint)
            .transpose()
            .map_err(ErrorCode::from_sanitize)?
            // `yt-dlp` would read these as a template and as a variable.
            .map(|name| name.replace(['%', '$'], "_"));
        check_title(self.source_title.as_deref())?;
        let dest_dir = self
            .dest_dir
            .as_deref()
            .map(sanitize::validate_folder)
            .transpose()
            .map_err(ErrorCode::from_sanitize)?;
        let format_selector = match self.format_selector.as_deref() {
            None | Some("") => None,
            Some(sel) => {
                if sel.len() > 256
                    || sel.starts_with('-')
                    || sel.bytes().any(|b| b <= 0x1F || b == 0x7F)
                {
                    return Err(ErrorCode::InvalidRequest);
                }
                Some(sel.to_owned())
            }
        };
        Ok(ValidatedMedia {
            url,
            filename,
            source_title: self.source_title.clone(),
            dest_dir,
            format_selector,
            allow_playlist: self.allow_playlist,
            embed: self.embed,
        })
    }
}

/// Sanitized `enqueue_stream` request payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedStream {
    pub source: ValidatedInspectStream,
    pub variant_id: Option<u32>,
    pub audio_id: Option<u32>,
    pub filename: Option<String>,
    pub dest_dir: Option<PathBuf>,
    pub source_title: Option<String>,
}

impl StreamItem {
    /// Applies the same URL, header, consent, file-name and title rules as [`Item::validate`],
    /// and accepts only a plain absolute folder.
    pub fn validate(&self) -> Result<ValidatedStream, ErrorCode> {
        let source = validate_inspect_stream(
            &self.url,
            self.referrer.as_deref(),
            self.headers.as_ref(),
            self.consent,
        )?;
        let filename = self
            .filename
            .as_deref()
            .map(sanitize::sanitize_filename_hint)
            .transpose()
            .map_err(ErrorCode::from_sanitize)?;
        check_title(self.source_title.as_deref())?;
        let dest_dir = self
            .dest_dir
            .as_deref()
            .map(sanitize::validate_folder)
            .transpose()
            .map_err(ErrorCode::from_sanitize)?;
        Ok(ValidatedStream {
            source,
            variant_id: self.variant_id,
            audio_id: self.audio_id,
            filename,
            dest_dir,
            source_title: self.source_title.clone(),
        })
    }
}

/// An [`Item`] after sanitization (what M3.2 will turn into an `EnqueueRequest`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedItem {
    pub url: String,
    pub referrer: Option<String>,
    pub title: Option<String>,
    pub filename: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub dropped_headers: u32,
    pub expected: ExpectedFile,
}

/// Why a request could not be decoded; carries the `rid` when it could be recovered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestError {
    pub rid: Option<u32>,
    pub code: ErrorCode,
}

#[derive(Deserialize)]
struct Peek {
    v: Option<u32>,
    rid: Option<u32>,
}

/// Decodes one request frame: duplicate-key rejection, version check, typed decode.
pub fn parse_request(bytes: &[u8]) -> Result<Request, RequestError> {
    let peek_rid = serde_json::from_slice::<Peek>(bytes).ok();
    let rid = peek_rid.as_ref().and_then(|p| p.rid);
    if frame::reject_duplicate_keys(bytes).is_err() {
        return Err(RequestError {
            rid,
            code: ErrorCode::InvalidRequest,
        });
    }
    if let Some(Peek { v: Some(v), .. }) = &peek_rid
        && *v != NATIVE_PROTOCOL_VERSION
    {
        return Err(RequestError {
            rid,
            code: ErrorCode::UnsupportedVersion,
        });
    }
    let request: Request = serde_json::from_slice(bytes).map_err(|_| RequestError {
        rid,
        code: ErrorCode::InvalidRequest,
    })?;
    request.validate_limits().map_err(|code| RequestError {
        rid: Some(request.rid()),
        code,
    })?;
    Ok(request)
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// Closed set of error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    InvalidUrl,
    UnsupportedScheme,
    TooManyItems,
    HeaderRejected,
    QueueFull,
    NotAbortable,
    DaemonOffline,
    DaemonError,
    FrameTooLarge,
    EmptyFrame,
    UnsupportedVersion,
    RateLimited,
    Internal,
}

impl ErrorCode {
    /// Fixed English message for the code — never derived from input.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::InvalidRequest => "The request is not valid.",
            Self::InvalidUrl => "The URL is not valid.",
            Self::UnsupportedScheme => "Only http and https URLs are supported.",
            Self::TooManyItems => "Too many items in one request.",
            Self::HeaderRejected => "A request header was rejected.",
            Self::QueueFull => "The download queue is full.",
            Self::NotAbortable => "That download cannot be aborted.",
            Self::DaemonOffline => "The download daemon is not running.",
            Self::DaemonError => "The download daemon reported an error.",
            Self::FrameTooLarge => "The message is too large.",
            Self::EmptyFrame => "The message is empty.",
            Self::UnsupportedVersion => "Unsupported native protocol version.",
            Self::RateLimited => "Too many requests.",
            Self::Internal => "Internal error.",
        }
    }

    #[must_use]
    pub const fn from_sanitize(err: SanitizeError) -> Self {
        match err {
            SanitizeError::InvalidUrl | SanitizeError::Empty | SanitizeError::TooLong => {
                Self::InvalidUrl
            }
            SanitizeError::UnsupportedScheme => Self::UnsupportedScheme,
            SanitizeError::HeaderRejected => Self::HeaderRejected,
            SanitizeError::ControlCharacters
            | SanitizeError::InvalidFilename
            | SanitizeError::InvalidFolder
            | SanitizeError::InvalidId => Self::InvalidRequest,
        }
    }

    /// Maps a fatal framing error to its wire code.
    #[must_use]
    pub const fn from_frame(err: &FrameError) -> Self {
        match err {
            FrameError::TooLarge | FrameError::OutTooLarge => Self::FrameTooLarge,
            FrameError::Empty => Self::EmptyFrame,
            _ => Self::InvalidRequest,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    pub message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supported: Option<[u32; 1]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ErrorFrame {
    pub v: u32,
    pub rid: Option<u32>,
    pub ok: bool,
    pub error: ErrorBody,
}

impl ErrorFrame {
    #[must_use]
    pub fn new(rid: Option<u32>, code: ErrorCode) -> Self {
        Self {
            v: NATIVE_PROTOCOL_VERSION,
            rid,
            ok: false,
            error: ErrorBody {
                code,
                message: code.message(),
                supported: (code == ErrorCode::UnsupportedVersion)
                    .then_some([NATIVE_PROTOCOL_VERSION]),
                http: None,
                daemon_code: None,
            },
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Success results (host -> extension)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DaemonState {
    Online,
    Offline,
}

#[derive(Debug, Serialize)]
pub struct DaemonInfo {
    pub state: DaemonState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub portable: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct HelloOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub host_version: &'static str,
    pub native_protocol_version: u32,
    pub api_version: u32,
    pub daemon: DaemonInfo,
}

#[derive(Debug, Serialize)]
pub struct StatusOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub active_downloads: u32,
    pub queued: u32,
    pub global_bps: u64,
    pub awaiting_refresh: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_concurrent: Option<u32>,
}

#[derive(Debug, Serialize)]
pub struct DedupInfo {
    pub existing_id: String,
    pub kind: String,
}

#[derive(Debug, Serialize)]
pub struct Accepted {
    pub index: u32,
    pub id: String,
    pub state: String,
    pub committable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dedup: Option<DedupInfo>,
}

#[derive(Debug, Serialize)]
pub struct Rejected {
    pub index: u32,
    pub code: ErrorCode,
}

#[derive(Debug, Serialize)]
pub struct EnqueueOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub accepted: Vec<Accepted>,
    pub rejected: Vec<Rejected>,
    pub dropped_headers: u32,
}

#[derive(Debug, Serialize)]
pub struct ConfirmOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub state: String,
    pub downloaded_bytes: u64,
    pub committable: bool,
    pub committed: bool,
    pub matches: Match,
}

/// Whether the daemon receives the file that the browser reported with the download. The browser
/// may have sent a form, a login or a one-time link, for which the same address gives another file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    Yes,
    No,
    /// One of the two does not know the size.
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct AbortOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub aborted: bool,
}

#[derive(Debug, Serialize)]
pub struct AttentionItem {
    pub id: String,
    pub filename: String,
    pub host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub referrer: Option<String>,
    pub age_secs: u64,
}

#[derive(Debug, Serialize)]
pub struct ListAttentionOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub items: Vec<AttentionItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifiedBy {
    Etag,
    Block0Blake3,
    RestartFromZero,
}

#[derive(Debug, Serialize)]
pub struct RefreshOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub verified_by: VerifiedBy,
    pub state: String,
}

#[derive(Debug, Serialize)]
pub struct AffectedOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub affected: u32,
}

/// Empty success (`subscribe` / `unsubscribe`).
#[derive(Debug, Serialize)]
pub struct EmptyOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
}

#[derive(Debug, Serialize)]
pub struct StartDaemonOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub state: DaemonState,
}

/// `drm_status` in [`InspectStreamOk`]. Extensions older than the native engine refuse to send a
/// stream only when they see `drm_unsupported`, so the field stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DrmStatus {
    Clear,
    DrmUnsupported,
}

#[derive(Debug, Serialize)]
pub struct StreamVariantOut {
    pub id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bandwidth: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codecs: Option<String>,
    pub supported: bool,
}

#[derive(Debug, Serialize)]
pub struct StreamAudioOut {
    pub id: u32,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub default: bool,
}

#[derive(Debug, Serialize)]
pub struct InspectStreamOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub supported: bool,
    /// Why the stream cannot be saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub kind: &'static str,
    pub drm_status: DrmStatus,
    pub variants: Vec<StreamVariantOut>,
    pub audio: Vec<StreamAudioOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct EnqueueStreamOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub id: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dedup: Option<DedupInfo>,
    pub dropped_headers: u32,
}

#[derive(Debug, Serialize)]
pub struct InspectMediaOptionOut {
    pub label: String,
    pub ext: String,
    pub format_selector: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    pub audio_only: bool,
}

#[derive(Debug, Serialize)]
pub struct InspectMediaOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub drm: bool,
    pub is_live: bool,
    /// `ffmpeg` when the page has better qualities that need it and it is not installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_tool: Option<&'static str>,
    pub options: Vec<InspectMediaOptionOut>,
}

#[derive(Debug, Serialize)]
pub struct EnqueueMediaOk {
    pub v: u32,
    pub rid: u32,
    pub ok: bool,
    pub id: String,
    pub state: String,
}

// ---------------------------------------------------------------------------------------------
// Events (host -> extension, unsolicited)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct DaemonStateEvent {
    pub v: u32,
    pub event: &'static str,
    pub state: DaemonState,
}

#[derive(Debug, Serialize)]
pub struct AttentionEvent {
    pub v: u32,
    pub event: &'static str,
    pub count: u32,
    pub items: Vec<AttentionItem>,
}

#[derive(Debug, Serialize)]
pub struct SummaryEvent {
    pub v: u32,
    pub event: &'static str,
    pub active: u32,
    pub global_bps: u64,
}

/// Serializes any response/event/error type to JSON bytes.
pub fn to_frame_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>, ErrorCode> {
    serde_json::to_vec(value).map_err(|_| ErrorCode::Internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<Request, RequestError> {
        parse_request(json.as_bytes())
    }

    const ID: &str = "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b";

    #[test]
    fn valid_requests_decode() {
        assert!(matches!(
            parse(
                r#"{"v":1,"rid":1,"op":"hello","client":{"kind":"chrome","ext_version":"0.1.0"}}"#
            ),
            Ok(Request::Hello { rid: 1, .. })
        ));
        assert!(matches!(
            parse(r#"{"v":1,"rid":2,"op":"status"}"#),
            Ok(Request::Status { rid: 2, .. })
        ));
        assert!(matches!(
            parse(&format!(
                r#"{{"v":1,"rid":3,"op":"confirm","id":"{ID}","commit":true}}"#
            )),
            Ok(Request::Confirm {
                commit: Some(true),
                ..
            })
        ));
        assert!(matches!(
            parse(&format!(
                r#"{{"v":1,"rid":4,"op":"abort_handoff","id":"{ID}"}}"#
            )),
            Ok(Request::AbortHandoff { .. })
        ));
        let enqueue = r#"{"v":1,"rid":5,"op":"enqueue","source":"intercept","items":[{"url":"https://cdn.example.com/a.iso","consent":{"cookies":false,"authorization":false}}]}"#;
        assert!(matches!(
            parse(enqueue),
            Ok(Request::Enqueue {
                source: Source::Intercept,
                ..
            })
        ));
        for op in [
            "pause_all",
            "resume_all",
            "subscribe",
            "unsubscribe",
            "start_daemon",
            "list_attention",
        ] {
            assert!(
                parse(&format!(r#"{{"v":1,"rid":9,"op":"{op}"}}"#)).is_ok(),
                "{op}"
            );
        }
    }

    #[test]
    fn duplicate_op_is_invalid_request_and_keeps_rid() {
        let err = parse(r#"{"v":1,"rid":7,"op":"status","op":"start_daemon"}"#).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest);
        assert_eq!(err.rid, Some(7));
    }

    #[test]
    fn unknown_version_op_and_fields_are_rejected() {
        assert_eq!(
            parse(r#"{"v":2,"rid":1,"op":"status"}"#).unwrap_err().code,
            ErrorCode::UnsupportedVersion
        );
        assert_eq!(
            parse(r#"{"v":1,"rid":1,"op":"nope"}"#).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            parse(r#"{"v":1,"rid":1,"op":"status","extra":1}"#)
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            parse(r#"{"rid":1,"op":"status"}"#).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            parse(r"not json").unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            parse(r#"{"v":1,"op":"status"}"#).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        // v as string / rid out of range
        assert_eq!(
            parse(r#"{"v":"1","rid":1,"op":"status"}"#)
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            parse(r#"{"v":1,"rid":4294967296,"op":"status"}"#)
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
    }

    #[test]
    fn privileged_enqueue_fields_cannot_be_smuggled() {
        for field in [
            r#""dest_dir":"C:/""#,
            r#""proxy":"x""#,
            r#""allow_private_network":true"#,
            r#""max_bps":1"#,
            r#""max_conns":9"#,
            r#""priority_mode":"Sequential""#,
            r#""expected_checksum":"x""#,
        ] {
            let json = format!(
                r#"{{"v":1,"rid":1,"op":"enqueue","source":"linkgrabber","items":[{{"url":"https://a.test/x",{field},"consent":{{"cookies":false,"authorization":false}}}}]}}"#
            );
            assert_eq!(
                parse(&json).unwrap_err().code,
                ErrorCode::InvalidRequest,
                "{field}"
            );
        }
    }

    #[test]
    fn enqueue_stream_is_closed() {
        let frame = |more: &str| {
            format!(
                r#"{{"v":1,"rid":5,"op":"enqueue_stream","url":"https://a.test/x.m3u8","consent":{{"cookies":false,"authorization":false}}{more}}}"#
            )
        };
        let all = r#","referrer":"https://a.test/","headers":{"Cookie":"a=1"},"variant_id":0,"audio_id":1,"filename":"x.mp4","dest_dir":"/dl","source_title":"T""#;
        for more in ["", all] {
            assert!(matches!(
                parse(&frame(more)),
                Ok(Request::EnqueueStream { rid: 5, .. })
            ));
        }
        for more in [
            r#","proxy":"http://p.test""#,
            r#","allow_private_network":true"#,
            r#","start_paused":true"#,
            r#","format_selector":"best""#,
            r#","source":"intercept""#,
            r#","variant_id":-1"#,
            r#","variant_id":"0""#,
            r#","variant_id":0,"variant_id":1"#,
            r#","url":"https://b.test/""#,
            r#","\u0075rl":"https://b.test/""#,
        ] {
            let err = parse(&frame(more)).unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidRequest, "{more}");
            assert_eq!(err.rid, Some(5), "{more}");
        }
    }

    #[test]
    fn enqueue_stream_fields_are_validated() {
        let good = StreamItem {
            url: "https://a.test/x.m3u8".to_owned(),
            referrer: None,
            headers: None,
            consent: Consent {
                cookies: false,
                authorization: false,
            },
            variant_id: None,
            audio_id: None,
            filename: None,
            dest_dir: None,
            source_title: None,
        };
        assert!(good.validate().is_ok());
        for bad in [
            StreamItem {
                filename: Some("../x.mp4".to_owned()),
                ..good.clone()
            },
            StreamItem {
                source_title: Some("t".repeat(MAX_TITLE_BYTES + 1)),
                ..good.clone()
            },
            StreamItem {
                source_title: Some("a\nb".to_owned()),
                ..good.clone()
            },
            StreamItem {
                dest_dir: Some("relative".to_owned()),
                ..good.clone()
            },
        ] {
            assert_eq!(bad.validate().unwrap_err(), ErrorCode::InvalidRequest);
        }
        let scheme = StreamItem {
            url: "file:///etc/passwd".to_owned(),
            ..good
        };
        assert_eq!(scheme.validate().unwrap_err(), ErrorCode::UnsupportedScheme);
    }

    #[test]
    fn start_paused_rules() {
        let mk = |source: &str, paused: &str| {
            format!(
                r#"{{"v":1,"rid":1,"op":"enqueue","source":"{source}","start_paused":{paused},"items":[{{"url":"https://a.test/x","consent":{{"cookies":false,"authorization":false}}}}]}}"#
            )
        };
        assert!(parse(&mk("linkgrabber", "true")).is_ok());
        assert!(parse(&mk("context_menu", "true")).is_ok());
        assert!(parse(&mk("intercept", "false")).is_ok());
        assert_eq!(
            parse(&mk("intercept", "true")).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        // Intercept batches MUST contain exactly 1 item (prevents bypassing queue_full check).
        let two_intercept = r#"{"v":1,"rid":1,"op":"enqueue","source":"intercept","items":[{"url":"https://a.test/1","consent":{"cookies":false,"authorization":false}},{"url":"https://a.test/2","consent":{"cookies":false,"authorization":false}}]}"#;
        assert_eq!(
            parse(two_intercept).unwrap_err().code,
            ErrorCode::InvalidRequest
        );
    }

    #[test]
    fn batch_limits() {
        let item =
            r#"{"url":"https://a.test/x","consent":{"cookies":false,"authorization":false}}"#;
        let many = |n: usize| {
            format!(
                r#"{{"v":1,"rid":1,"op":"enqueue","source":"linkgrabber","items":[{}]}}"#,
                vec![item; n].join(",")
            )
        };
        assert!(parse(&many(500)).is_ok());
        assert_eq!(parse(&many(501)).unwrap_err().code, ErrorCode::TooManyItems);
        assert_eq!(parse(&many(0)).unwrap_err().code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn id_and_cursor_validation() {
        assert_eq!(
            parse(r#"{"v":1,"rid":1,"op":"confirm","id":"mock"}"#)
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            parse(r#"{"v":1,"rid":1,"op":"abort_handoff","id":"../x"}"#)
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            parse(&format!(
                r#"{{"v":1,"rid":1,"op":"list_attention","cursor":"{}"}}"#,
                "c".repeat(129)
            ))
            .unwrap_err()
            .code,
            ErrorCode::InvalidRequest
        );
        // Control chars rejected in ext_version, cursor, title, mime_hint.
        assert_eq!(
            parse(
                r#"{"v":1,"rid":1,"op":"hello","client":{"kind":"chrome","ext_version":"0.1\n0"}}"#
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            parse(r#"{"v":1,"rid":1,"op":"list_attention","cursor":"abc\u0000def"}"#)
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
        let bad_title = Item {
            url: "https://cdn.example.com/a.iso".to_owned(),
            referrer: None,
            title: Some("bad\ttitle".to_owned()),
            filename_hint: None,
            size_hint: None,
            mime_hint: None,
            headers: None,
            consent: Consent {
                cookies: false,
                authorization: false,
            },
        };
        assert_eq!(bad_title.validate().unwrap_err(), ErrorCode::InvalidRequest);
        let bad_mime = Item {
            title: None,
            mime_hint: Some("application/octet-stream\r".to_owned()),
            ..bad_title
        };
        assert_eq!(bad_mime.validate().unwrap_err(), ErrorCode::InvalidRequest);
    }

    #[test]
    fn validate_refresh_enforces_url_referrer_header_and_consent_rules() {
        let mut headers = BTreeMap::new();
        headers.insert("Cookie".to_owned(), "sid=abc".to_owned());
        headers.insert("Authorization".to_owned(), "Bearer tok".to_owned());
        headers.insert("Host".to_owned(), "evil.example".to_owned());
        let ok = validate_refresh(
            ID,
            "https://cdn.example.com/new.iso",
            Some("https://example.com/page"),
            Some(&headers),
            Consent {
                cookies: true,
                authorization: false,
            },
        )
        .expect("valid refresh");
        assert!(ok.headers.contains_key("Cookie"));
        assert!(!ok.headers.contains_key("Authorization"));
        assert!(!ok.headers.contains_key("Host"));
        assert_eq!(ok.dropped_headers, 2);

        assert_eq!(
            validate_refresh(
                "not-a-uuid",
                "https://cdn.example.com/new.iso",
                None,
                None,
                Consent {
                    cookies: false,
                    authorization: false,
                },
            )
            .unwrap_err(),
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            validate_refresh(
                ID,
                "javascript:alert(1)",
                None,
                None,
                Consent {
                    cookies: false,
                    authorization: false,
                },
            )
            .unwrap_err(),
            ErrorCode::UnsupportedScheme
        );
        assert_eq!(
            validate_refresh(
                ID,
                "https://cdn.example.com/new.iso",
                Some("file:///etc/passwd"),
                None,
                Consent {
                    cookies: false,
                    authorization: false,
                },
            )
            .unwrap_err(),
            ErrorCode::UnsupportedScheme
        );
    }

    #[test]
    fn item_validation_sanitizes_and_counts_dropped_headers() {
        let item = Item {
            url: "https://cdn.example.com/a.iso".to_owned(),
            referrer: Some("https://example.com/get".to_owned()),
            title: Some("a.iso".to_owned()),
            filename_hint: Some("a.iso".to_owned()),
            size_hint: Some(1),
            mime_hint: None,
            headers: Some(
                [
                    ("Range".to_owned(), "bytes=0-1".to_owned()),
                    ("Accept".to_owned(), "*/*".to_owned()),
                ]
                .into_iter()
                .collect(),
            ),
            consent: Consent {
                cookies: false,
                authorization: false,
            },
        };
        let v = item.validate().unwrap();
        assert_eq!(v.dropped_headers, 1);
        assert_eq!(v.headers.len(), 1);
        let bad = Item {
            url: "file:///etc/passwd".to_owned(),
            ..item.clone()
        };
        assert_eq!(bad.validate().unwrap_err(), ErrorCode::UnsupportedScheme);
        let bad_ref = Item {
            referrer: Some("javascript:alert(1)".to_owned()),
            ..item.clone()
        };
        assert_eq!(
            bad_ref.validate().unwrap_err(),
            ErrorCode::UnsupportedScheme
        );
        let bad_name = Item {
            filename_hint: Some("../x".to_owned()),
            ..item
        };
        assert_eq!(bad_name.validate().unwrap_err(), ErrorCode::InvalidRequest);
    }

    #[test]
    fn error_frames_use_fixed_messages_and_supported_list() {
        let f = ErrorFrame::new(Some(3), ErrorCode::UnsupportedVersion);
        let json = serde_json::to_string(&f).unwrap();
        assert!(
            json.contains(r#""code":"unsupported_version""#) && json.contains(r#""supported":[1]"#),
            "{json}"
        );
        let all = [
            ErrorCode::InvalidRequest,
            ErrorCode::InvalidUrl,
            ErrorCode::UnsupportedScheme,
            ErrorCode::TooManyItems,
            ErrorCode::HeaderRejected,
            ErrorCode::QueueFull,
            ErrorCode::NotAbortable,
            ErrorCode::DaemonOffline,
            ErrorCode::DaemonError,
            ErrorCode::FrameTooLarge,
            ErrorCode::EmptyFrame,
            ErrorCode::UnsupportedVersion,
            ErrorCode::RateLimited,
            ErrorCode::Internal,
        ];
        let mut seen = std::collections::HashSet::new();
        for c in all {
            assert!(seen.insert(c.message()), "messages must be unique");
            assert!(c.message().is_ascii() && !c.message().contains('{'));
        }
    }

    #[test]
    fn request_types_never_use_dynamic_json_untagged_or_flatten() {
        // Scans this very source file (everything before the test module) for forbidden shapes.
        let src = include_str!("protocol.rs");
        let production = src.split("#[cfg(test)]").next().unwrap();
        let needles = [
            ["serde_json", "::Value"].concat(),
            ["untag", "ged"].concat(),
            ["flat", "ten"].concat(),
        ];
        for needle in &needles {
            // Allow the explanatory module doc comment to mention the rule in prose.
            let hits = production
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .filter(|l| l.contains(needle.as_str()))
                .count();
            assert_eq!(hits, 0, "protocol.rs must not use `{needle}`");
        }
    }
}
