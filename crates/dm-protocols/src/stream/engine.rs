//! Inspects a stream URL, turns a selection into a [`Plan`] and downloads that plan into a
//! staging folder.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dm_core::traits::BoxFuture;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use url::Url;

use super::aes::{Decryptor, Key};
use super::dash::{self, Representation};
use super::fetch::{Document, RequestContext};
use super::muxer::{SegmentInput, TrackInput};
use super::plan::{Encryption, Plan, Quality, Resource, Role, Segment, Track};
use super::{StreamError, guard, hls, limits};

/// Largest key response read; a key itself is 16 bytes.
const MAX_KEY_RESPONSE: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Hls,
    Dash,
}

/// One selectable video quality. `id` is what [`Selection::variant`] takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantInfo {
    pub id: usize,
    pub quality: Quality,
    pub supported: bool,
}

/// One selectable audio rendition. `id` is what [`Selection::audio`] takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioInfo {
    pub id: usize,
    pub name: String,
    pub language: Option<String>,
    pub default: bool,
}

/// What a stream offers. The duration and size describe the default selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspection {
    pub kind: Kind,
    pub variants: Vec<VariantInfo>,
    pub audio: Vec<AudioInfo>,
    pub duration_ms: u64,
    pub estimated_bytes: Option<u64>,
}

/// The wanted variant and audio; `None` takes the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Selection {
    pub variant: Option<usize>,
    pub audio: Option<usize>,
}

enum Source {
    Hls(hls::Playlist),
    Dash(dash::Manifest),
}

/// A playlist or manifest that has passed the caller's screen.
async fn screened(context: &RequestContext, url: &Url) -> Result<Document, StreamError> {
    let document = context
        .document(url, limits::MAX_PLAYLIST_BYTES + 1)
        .await?;
    if let Some(screen) = &context.screen {
        screen(&document.body, &document.url)?;
    }
    Ok(document)
}

async fn load(context: &RequestContext, url: &Url) -> Result<Source, StreamError> {
    let document = screened(context, url).await?;
    let body = document.body.strip_prefix(b"\xEF\xBB\xBF");
    let start = body.unwrap_or(&document.body).trim_ascii_start();
    if start.starts_with(b"#EXTM3U") {
        let playlist = hls::parse(&document.body, &document.url)?;
        Ok(Source::Hls(playlist))
    } else if start.starts_with(b"<") {
        Ok(Source::Dash(dash::parse(&document.body, &document.url)?))
    } else {
        Err(StreamError::Unsupported(
            "not an HLS playlist or DASH manifest".to_owned(),
        ))
    }
}

async fn media_playlist(context: &RequestContext, url: &Url) -> Result<hls::Media, StreamError> {
    let document = screened(context, url).await?;
    match hls::parse(&document.body, &document.url)? {
        hls::Playlist::Media(media) => Ok(media),
        hls::Playlist::Master(_) => Err(StreamError::Manifest(
            "a variant points at another master playlist".to_owned(),
        )),
    }
}

fn hls_track(media: hls::Media, role: Role, plan: &mut Plan) -> Result<(), StreamError> {
    let track = Track {
        role,
        inits: media.inits,
        segments: media.segments,
        index: None,
        time_offset_us: 0,
    };
    plan.push_track(track, &media.keys)
}

fn no_choice(what: &str) -> StreamError {
    StreamError::Unsupported(format!("no {what} of this stream can be saved"))
}

async fn plan_master(
    context: &RequestContext,
    master: &hls::Master,
    selection: Selection,
) -> Result<Plan, StreamError> {
    let variant = match selection.variant {
        Some(id) => master
            .variants
            .get(id)
            .filter(|v| v.quality.is_supported())
            .ok_or_else(|| no_choice("requested variant"))?,
        None => master
            .variants
            .iter()
            .filter(|v| v.quality.is_supported())
            .max_by_key(|v| v.quality.bandwidth)
            .ok_or_else(|| no_choice("variant"))?,
    };
    let group: Vec<(usize, &hls::Rendition)> = master
        .audio
        .iter()
        .enumerate()
        .filter(|(_, r)| variant.audio_group.as_deref() == Some(r.group.as_str()))
        .collect();
    let rendition = match selection.audio {
        Some(id) => Some(
            group
                .iter()
                .find(|(i, _)| *i == id)
                .ok_or_else(|| no_choice("requested audio rendition for this variant"))?,
        ),
        None => group
            .iter()
            .find(|(_, r)| r.default)
            .or_else(|| group.iter().find(|(_, r)| r.url.is_some()))
            .or_else(|| group.first()),
    };
    // A rendition without a URL is the audio inside the variant itself.
    let separate = rendition.and_then(|(_, r)| r.url.as_ref());
    let mut plan = Plan {
        bandwidth: variant.quality.bandwidth,
        ..Plan::default()
    };
    let video = media_playlist(context, &variant.url).await?;
    let role = if separate.is_some() {
        Role::VideoOnly
    } else {
        Role::Muxed
    };
    hls_track(video, role, &mut plan)?;
    if let Some(url) = separate {
        let audio = media_playlist(context, url).await?;
        hls_track(audio, Role::AudioOnly, &mut plan)?;
    }
    Ok(plan)
}

fn usable(rep: &Representation) -> bool {
    rep.readable && rep.quality.is_supported()
}

fn choose_video(
    list: &[Representation],
    wanted: Option<usize>,
) -> Result<Option<&Representation>, StreamError> {
    if let Some(id) = wanted {
        let rep = list.get(id).filter(|r| usable(r));
        return rep.map(Some).ok_or_else(|| no_choice("requested variant"));
    }
    let best = list
        .iter()
        .filter(|r| usable(r))
        .max_by_key(|r| r.quality.bandwidth);
    if best.is_none() && !list.is_empty() {
        return Err(no_choice("video representation"));
    }
    Ok(best)
}

fn choose_audio(
    list: &[Representation],
    wanted: Option<usize>,
) -> Result<Option<&Representation>, StreamError> {
    if let Some(id) = wanted {
        let rep = list.get(id).filter(|r| usable(r));
        return rep
            .map(Some)
            .ok_or_else(|| no_choice("requested audio representation"));
    }
    // The main adaptation set, else the first usable one; its highest bandwidth.
    let preferred = list
        .iter()
        .find(|r| r.main && usable(r))
        .or_else(|| list.iter().find(|r| usable(r)));
    let best = preferred.and_then(|first| {
        list.iter()
            .filter(|r| r.set == first.set && usable(r))
            .max_by_key(|r| r.quality.bandwidth)
    });
    if best.is_none() && !list.is_empty() {
        return Err(no_choice("audio representation"));
    }
    Ok(best)
}

/// Replaces a `SegmentBase` index with the segments its `sidx` lists.
async fn expand_index(context: &RequestContext, track: &mut Track) -> Result<(), StreamError> {
    let Some(reference) = track.index.take() else {
        return Ok(());
    };
    let range = reference
        .index
        .range
        .ok_or_else(|| StreamError::Manifest("index without a byte range".to_owned()))?;
    let data = context
        .bytes(&reference.index, limits::MAX_INIT_BYTES)
        .await?;
    let init = (!track.inits.is_empty()).then_some(0);
    track.segments = guard::parse_sidx(&data, range)?
        .into_iter()
        .map(|(range, duration_ms)| Segment {
            resource: Resource {
                url: reference.index.url.clone(),
                range: Some(range),
            },
            init,
            encryption: None,
            duration_ms,
            discontinuity: false,
        })
        .collect();
    Ok(())
}

async fn plan_dash(
    context: &RequestContext,
    manifest: &dash::Manifest,
    selection: Selection,
) -> Result<Plan, StreamError> {
    let video = choose_video(&manifest.video, selection.variant)?;
    let audio = choose_audio(&manifest.audio, selection.audio)?;
    let chosen: Vec<(&Representation, Role)> = match (video, audio) {
        (Some(v), Some(a)) => vec![(v, Role::VideoOnly), (a, Role::AudioOnly)],
        (Some(v), None) => vec![(v, Role::Muxed)],
        (None, Some(a)) => vec![(a, Role::AudioOnly)],
        (None, None) => return Err(no_choice("representation")),
    };
    let bandwidth = chosen
        .iter()
        .map(|(r, _)| r.quality.bandwidth)
        .try_fold(0u64, |sum, b| b.map(|b| sum.saturating_add(b)));
    let mut plan = Plan {
        bandwidth,
        ..Plan::default()
    };
    for (rep, role) in chosen {
        let mut track = manifest.track(rep, role)?;
        expand_index(context, &mut track).await?;
        plan.push_track(track, &[])?;
    }
    Ok(plan)
}

/// Refuses a plan that names an internal address, before anything of it is requested. A name that
/// leads to one is refused when it is resolved.
fn check_addresses(context: &RequestContext, plan: &Plan) -> Result<(), StreamError> {
    let media = plan.tracks.iter().flat_map(|track| {
        let inits = track.inits.iter().map(|init| &init.resource.url);
        inits.chain(track.segments.iter().map(|segment| &segment.resource.url))
    });
    let mut last = None;
    for url in plan.keys.iter().chain(media) {
        let host = url.host_str().unwrap_or_default();
        if last != Some(host) {
            dm_net::validate_target_host(host, context.allow_private_network)?;
            last = Some(host);
        }
    }
    Ok(())
}

async fn build(
    context: &RequestContext,
    source: &Source,
    selection: Selection,
) -> Result<Plan, StreamError> {
    let plan = plan_source(context, source, selection).await?;
    check_addresses(context, &plan)?;
    Ok(plan)
}

async fn plan_source(
    context: &RequestContext,
    source: &Source,
    selection: Selection,
) -> Result<Plan, StreamError> {
    match source {
        Source::Hls(hls::Playlist::Master(master)) => plan_master(context, master, selection).await,
        Source::Hls(hls::Playlist::Media(media)) => {
            if selection != Selection::default() {
                return Err(no_choice("requested variant"));
            }
            let mut plan = Plan::default();
            hls_track(media.clone(), Role::Muxed, &mut plan)?;
            Ok(plan)
        }
        Source::Dash(manifest) => plan_dash(context, manifest, selection).await,
    }
}

/// Lists what the stream offers. Fails with the reason when its default selection cannot be saved.
pub async fn inspect(context: &RequestContext, url: &Url) -> Result<Inspection, StreamError> {
    let source = load(context, url).await?;
    let plan = build(context, &source, Selection::default()).await?;
    let variant = |id, quality: &Quality, supported| VariantInfo {
        id,
        quality: quality.clone(),
        supported,
    };
    let (kind, variants, audio) = match &source {
        Source::Hls(hls::Playlist::Master(master)) => (
            Kind::Hls,
            master
                .variants
                .iter()
                .enumerate()
                .map(|(i, v)| variant(i, &v.quality, v.quality.is_supported()))
                .collect(),
            master
                .audio
                .iter()
                .enumerate()
                .map(|(id, r)| AudioInfo {
                    id,
                    name: r.name.clone(),
                    language: r.language.clone(),
                    default: r.default,
                })
                .collect(),
        ),
        Source::Hls(hls::Playlist::Media(_)) => (Kind::Hls, Vec::new(), Vec::new()),
        Source::Dash(manifest) => (
            Kind::Dash,
            manifest
                .video
                .iter()
                .enumerate()
                .map(|(i, r)| variant(i, &r.quality, usable(r)))
                .collect(),
            manifest
                .audio
                .iter()
                .enumerate()
                .map(|(id, r)| AudioInfo {
                    id,
                    name: r.id.clone(),
                    language: r.language.clone(),
                    default: r.main,
                })
                .collect(),
        ),
    };
    Ok(Inspection {
        kind,
        variants,
        audio,
        duration_ms: plan.duration_ms,
        estimated_bytes: plan.estimated_bytes(),
    })
}

/// Builds the plan for one selection.
pub async fn plan(
    context: &RequestContext,
    url: &Url,
    selection: Selection,
) -> Result<Plan, StreamError> {
    let source = load(context, url).await?;
    build(context, &source, selection).await
}

/// Identifies a plan across restarts. Query strings are left out, because signed URLs change.
pub fn fingerprint(plan: &Plan) -> String {
    let mut hash = Sha256::new();
    let resource = |hash: &mut Sha256, r: &Resource| {
        hash.update(r.url.path().as_bytes());
        if let Some(range) = r.range {
            hash.update(range.start.to_be_bytes());
            hash.update(range.length.to_be_bytes());
        }
        hash.update([0]);
    };
    for track in &plan.tracks {
        hash.update([1, track.role as u8]);
        for init in &track.inits {
            resource(&mut hash, &init.resource);
        }
        for segment in &track.segments {
            resource(&mut hash, &segment.resource);
            hash.update(segment.duration_ms.to_be_bytes());
            hash.update([u8::from(segment.discontinuity)]);
        }
    }
    hash.finalize().iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// Which segments are already durable. Implemented by the daemon on its database.
pub trait SegmentLedger: Send + Sync {
    /// `(track, segment)` pairs recorded earlier.
    fn completed(&self) -> BoxFuture<'_, Result<HashSet<(usize, usize)>, StreamError>>;
    /// Called only after the segment's bytes are on disk.
    fn record(
        &self,
        track: usize,
        segment: usize,
        bytes: u64,
    ) -> BoxFuture<'_, Result<(), StreamError>>;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub segments_done: usize,
    pub segments_total: usize,
    /// Bytes received in this run.
    pub bytes: u64,
}

fn segment_path(staging: &Path, track: usize, segment: usize) -> PathBuf {
    staging.join(format!("t{track}-{segment:05}.seg"))
}

fn init_path(staging: &Path, track: usize, init: usize) -> PathBuf {
    staging.join(format!("t{track}-init{init}.mp4"))
}

fn create_staging(staging: &Path) -> Result<(), StreamError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    Ok(builder.create(staging)?)
}

fn key_of(
    keys: &HashMap<usize, Key>,
    encryption: Option<Encryption>,
) -> Result<Option<(&Key, [u8; 16])>, StreamError> {
    encryption
        .map(|e| {
            let key = keys
                .get(&e.key)
                .ok_or(StreamError::Key("a key is missing"))?;
            Ok((key, e.iv))
        })
        .transpose()
}

async fn fetch_keys(
    context: &RequestContext,
    plan: &Plan,
    needed: HashSet<usize>,
) -> Result<HashMap<usize, Key>, StreamError> {
    let mut keys = HashMap::new();
    for index in needed {
        let url = plan
            .keys
            .get(index)
            .ok_or(StreamError::Key("a key is missing"))?;
        let response = context.document(url, MAX_KEY_RESPONSE).await?;
        keys.insert(index, Key::from_response(&response.body)?);
    }
    Ok(keys)
}

/// Fetches the init sections, checking each one before any media is requested.
async fn fetch_inits(
    context: &RequestContext,
    plan: &Plan,
    staging: &Path,
    keys: &HashMap<usize, Key>,
) -> Result<(), StreamError> {
    for (t, track) in plan.tracks.iter().enumerate() {
        for (n, init) in track.inits.iter().enumerate() {
            let mut data = context
                .bytes(&init.resource, limits::MAX_INIT_BYTES)
                .await?;
            if let Some((key, iv)) = key_of(keys, init.encryption)? {
                let mut decryptor = Decryptor::new(key, iv)?;
                let mut clear = decryptor.update(&data)?.to_vec();
                clear.extend(decryptor.finish()?);
                data = clear;
            }
            guard::check_init(&data)?;
            let mut file = File::create(init_path(staging, t, n))?;
            file.write_all(&data)?;
            file.sync_all()?;
        }
    }
    Ok(())
}

/// Downloads every segment that is not yet durable, `parallel` at a time, and returns the inputs
/// for assembly.
pub async fn download(
    context: &RequestContext,
    plan: &Plan,
    staging: &Path,
    parallel: usize,
    ledger: Arc<dyn SegmentLedger>,
    progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<Vec<TrackInput>, StreamError> {
    create_staging(staging)?;
    let done = ledger.completed().await?;
    let mut pending = Vec::new();
    let mut status = Progress::default();
    for (t, track) in plan.tracks.iter().enumerate() {
        for (i, segment) in track.segments.iter().enumerate() {
            status.segments_total += 1;
            if done.contains(&(t, i)) && segment_path(staging, t, i).is_file() {
                status.segments_done += 1;
            } else {
                pending.push((t, i, segment));
            }
        }
    }

    // Keys are fetched again after every restart; they are never written anywhere.
    let needed: HashSet<usize> = plan
        .tracks
        .iter()
        .flat_map(|t| &t.inits)
        .filter_map(|i| i.encryption)
        .chain(pending.iter().filter_map(|(.., s)| s.encryption))
        .map(|e| e.key)
        .collect();
    let keys = fetch_keys(context, plan, needed).await?;
    fetch_inits(context, plan, staging, &keys).await?;
    progress(status);

    // One failed segment stops the others.
    let mut context = context.clone();
    context.cancel = context.cancel.child_token();
    let parallel = parallel.max(1);
    // `parallel` connections, and as many finished segments still being synced and recorded.
    let slots = Arc::new(Semaphore::new(parallel));
    let mut running = JoinSet::new();
    let mut queue = pending.into_iter().peekable();
    let mut failure = None;
    loop {
        let more = failure.is_none() && queue.peek().is_some();
        if !more && running.is_empty() {
            break;
        }
        let joined = tokio::select! {
            slot = Arc::clone(&slots).acquire_owned(), if more && running.len() < 2 * parallel => {
                let slot = slot.map_err(|_| StreamError::Cancelled)?;
                let Some((t, i, segment)) = queue.next() else {
                    continue;
                };
            let context = context.clone();
            let resource = segment.resource.clone();
            let encryption = key_of(&keys, segment.encryption)?.map(|(k, iv)| (k.clone(), iv));
            let path = segment_path(staging, t, i);
            let (slots, ledger) = (Arc::clone(&slots), Arc::clone(&ledger));
            running.spawn(async move {
                let encryption = encryption.as_ref().map(|(k, iv)| (k, *iv));
                let bytes = context
                    .store(&resource, encryption, &path, &slots, slot)
                    .await?;
                ledger.record(t, i, bytes).await?;
                Ok(bytes)
            });
                continue;
            }
            Some(joined) = running.join_next(), if !running.is_empty() => joined,
        };
        let outcome = match joined {
            Ok(outcome) => outcome,
            Err(_) => Err(StreamError::Media("a segment task stopped")),
        };
        match outcome {
            Ok(bytes) => {
                status.segments_done += 1;
                status.bytes += bytes;
                progress(status);
            }
            Err(error) => {
                context.cancel.cancel();
                // The first failure is the reason; the rest report the cancellation.
                failure.get_or_insert(error);
            }
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }

    Ok(plan
        .tracks
        .iter()
        .enumerate()
        .map(|(t, track)| TrackInput {
            role: track.role,
            time_offset_us: track.time_offset_us,
            segments: track
                .segments
                .iter()
                .enumerate()
                .map(|(i, segment)| SegmentInput {
                    path: segment_path(staging, t, i),
                    init: segment.init.map(|n| init_path(staging, t, n)),
                    discontinuity: segment.discontinuity,
                })
                .collect(),
        })
        .collect())
}

#[cfg(test)]
mod tests;
