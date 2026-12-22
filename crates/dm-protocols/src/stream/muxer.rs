//! Assembles segment files into one faststart `.mp4`, copying every sample without re-encoding.
//!
//! Two passes: the first reads every segment and keeps only sample metadata, from which the exact
//! `moov` size follows; the second writes the file front to back, so a caller can hash it while it
//! is written. Memory holds the metadata and a few segments, never the whole output.
//!
//! The work is blocking: run it on a blocking thread.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use shiguredo_mp4::TrackKind;
use shiguredo_mp4::boxes::SampleEntry;
use shiguredo_mp4::mux::{Mp4FileMuxer, Mp4FileMuxerOptions, Sample};
use tokio_util::sync::CancellationToken;

use super::es::{Elementary, SegmentMedia};
use super::plan::Role;
use super::ts::TsState;
use super::{StreamError, adts, fmp4, limits, ts};

/// Samples of one track stay together for about this long.
const CHUNK_US: i64 = 500_000;
const WRITE_BUFFER: usize = 1024 * 1024;
/// A larger step between neighbouring samples is a broken timeline, not a gap.
const MAX_GAP_SECONDS: i64 = 10;
const VIDEO: usize = 0;
const AUDIO: usize = 1;

/// One downloaded (and decrypted) segment.
#[derive(Debug, Clone)]
pub struct SegmentInput {
    pub path: PathBuf,
    pub init: Option<PathBuf>,
    pub discontinuity: bool,
}

/// The segments of one plan track, in order.
#[derive(Debug, Clone)]
pub struct TrackInput {
    pub role: Role,
    pub time_offset_us: u64,
    pub segments: Vec<SegmentInput>,
}

/// Demultiplexes one track's segments in order, keeping the ones still needed.
struct Source<'a> {
    input: &'a TrackInput,
    ts: TsState,
    packed_clock: Option<i64>,
    reader: Option<(PathBuf, fmp4::Reader)>,
    next: usize,
    group: u32,
    cache: VecDeque<(usize, u32, Rc<SegmentMedia>)>,
}

impl<'a> Source<'a> {
    fn new(input: &'a TrackInput) -> Self {
        Self {
            input,
            ts: TsState::default(),
            packed_clock: None,
            reader: None,
            next: 0,
            group: 0,
            cache: VecDeque::new(),
        }
    }

    /// Segment `index` and its discontinuity group, or `None` past the end.
    fn get(
        &mut self,
        index: usize,
        cancel: &CancellationToken,
    ) -> Result<Option<(u32, Rc<SegmentMedia>)>, StreamError> {
        while self.next <= index {
            let Some(segment) = self.input.segments.get(self.next) else {
                return Ok(None);
            };
            if cancel.is_cancelled() {
                return Err(StreamError::Cancelled);
            }
            if segment.discontinuity && self.next > 0 {
                self.group += 1;
                self.ts.reset();
                self.packed_clock = None;
            }
            let media = Rc::new(self.demux(segment)?);
            self.cache.push_back((self.next, self.group, media));
            self.next += 1;
        }
        Ok(self
            .cache
            .iter()
            .find(|(i, ..)| *i == index)
            .map(|(_, group, media)| (*group, Rc::clone(media))))
    }

    fn release_before(&mut self, index: usize) {
        while self.cache.front().is_some_and(|(i, ..)| *i < index) {
            self.cache.pop_front();
        }
    }

    fn demux(&mut self, segment: &SegmentInput) -> Result<SegmentMedia, StreamError> {
        let data = read_bounded(&segment.path, limits::MAX_SEGMENT_BYTES)?;
        if ts::looks_like_ts(&data) {
            return ts::demux(&data, &mut self.ts);
        }
        if data.starts_with(b"ID3")
            || matches!(data.as_slice(), [0xFF, second, ..] if second & 0xF6 == 0xF0)
        {
            return adts::demux_packed(&data, &mut self.packed_clock);
        }
        let init = segment.init.as_ref().ok_or_else(|| {
            StreamError::Unsupported("segment format without an init section".to_owned())
        })?;
        if self.reader.as_ref().is_none_or(|(path, _)| path != init) {
            let bytes = read_bounded(init, limits::MAX_INIT_BYTES as u64)?;
            self.reader = Some((init.clone(), fmp4::Reader::new(&bytes)?));
        }
        match &mut self.reader {
            Some((_, reader)) => reader.demux(data),
            None => Err(StreamError::Media("segment without a reader")),
        }
    }
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, StreamError> {
    let file = std::fs::File::open(path)?;
    let mut data =
        Vec::with_capacity(usize::try_from(file.metadata()?.len().min(limit)).unwrap_or_default());
    file.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(StreamError::Limit("segment or init section too large"));
    }
    Ok(data)
}

fn elementary(media: &SegmentMedia, kind: usize) -> Option<&Elementary> {
    if kind == VIDEO {
        media.video.as_ref()
    } else {
        media.audio.as_ref()
    }
}

#[derive(Debug, Clone, Copy)]
struct Meta {
    /// Source time until the timeline is built, then output time; track timescale.
    time: i64,
    duration: u32,
    cts: i32,
    size: u32,
    group: u32,
    keyframe: bool,
}

#[derive(Default)]
struct OutTrack {
    source: Option<usize>,
    timescale: u32,
    entry: Option<SampleEntry>,
    samples: Vec<Meta>,
}

/// The result of the first pass.
pub struct Layout {
    tracks: [OutTrack; 2],
    /// `(track, samples)` runs in file order.
    runs: Vec<(usize, usize)>,
}

impl Layout {
    pub fn samples(&self, video: bool) -> usize {
        self.tracks[if video { VIDEO } else { AUDIO }].samples.len()
    }

    /// Bytes of sample data.
    pub fn media_bytes(&self) -> u64 {
        self.tracks
            .iter()
            .flat_map(|t| &t.samples)
            .map(|m| u64::from(m.size))
            .sum()
    }
}

/// First pass: collects sample metadata and builds the output timeline.
pub fn plan_layout(
    inputs: &[TrackInput],
    cancel: &CancellationToken,
) -> Result<Layout, StreamError> {
    let mut tracks = [OutTrack::default(), OutTrack::default()];
    tracks[VIDEO].source = inputs.iter().position(|i| i.role.keeps_video());
    tracks[AUDIO].source = inputs.iter().position(|i| i.role.keeps_audio());
    let mut total: u64 = 0;
    for (index, input) in inputs.iter().enumerate() {
        let mut source = Source::new(input);
        let mut at = 0;
        while let Some((group, media)) = source.get(at, cancel)? {
            for (kind, out) in tracks.iter_mut().enumerate() {
                if out.source != Some(index) {
                    continue;
                }
                let Some(part) = elementary(&media, kind) else {
                    continue;
                };
                total += part.frames.len() as u64;
                if total > limits::MAX_SAMPLES_PER_JOB {
                    return Err(StreamError::Limit("more than 2,000,000 samples"));
                }
                collect(out, part, group, input.time_offset_us)?;
            }
            source.release_before(at + 1);
            at += 1;
        }
    }
    for (kind, out) in tracks.iter().enumerate() {
        let separate = out
            .source
            .is_some_and(|i| inputs.get(i).is_some_and(|t| t.role != Role::Muxed));
        if separate && out.samples.is_empty() {
            let name = if kind == VIDEO { "video" } else { "audio" };
            return Err(StreamError::Unsupported(format!(
                "the {name} rendition holds no {name}"
            )));
        }
        if !out.samples.is_empty() && out.entry.is_none() {
            return Err(StreamError::Media("no codec configuration in the stream"));
        }
    }
    if total == 0 {
        return Err(StreamError::Media("the stream holds no samples"));
    }
    build_timeline(&mut tracks);
    let runs = interleave(&tracks);
    Ok(Layout { tracks, runs })
}

fn collect(
    out: &mut OutTrack,
    part: &Elementary,
    group: u32,
    time_offset_us: u64,
) -> Result<(), StreamError> {
    let changed = || StreamError::Unsupported("codec configuration changes".to_owned());
    if let Some(entry) = &part.entry {
        match &out.entry {
            None => out.entry = Some(entry.clone()),
            Some(known) if known != entry => return Err(changed()),
            Some(_) => {}
        }
    }
    if part.timescale == 0 || (out.timescale != 0 && out.timescale != part.timescale) {
        return Err(changed());
    }
    out.timescale = part.timescale;
    let shift = to_units(i64::try_from(time_offset_us).unwrap_or(0), part.timescale);
    out.samples.extend(part.frames.iter().map(|f| Meta {
        time: f.time.saturating_sub(shift),
        duration: f.duration.unwrap_or(0),
        cts: f.cts,
        size: f.size,
        group,
        keyframe: f.keyframe,
    }));
    Ok(())
}

/// `value * numerator / denominator` to the nearest integer, so that conversions do not drift.
fn scale(value: i64, numerator: u32, denominator: u32) -> i64 {
    let denominator = i128::from(denominator.max(1));
    let v = (i128::from(value) * i128::from(numerator) + denominator / 2).div_euclid(denominator);
    i64::try_from(v).unwrap_or(0)
}

fn to_units(us: i64, timescale: u32) -> i64 {
    scale(us, timescale, 1_000_000)
}

fn to_us(units: i64, timescale: u32) -> i64 {
    scale(units, 1_000_000, timescale)
}

/// Turns source times into output times that keep the tracks' relative offsets, then sets every
/// sample's duration from its neighbour. Groups (discontinuities) are placed one after another.
fn build_timeline(tracks: &mut [OutTrack; 2]) {
    let groups = tracks
        .iter()
        .filter_map(|t| t.samples.last().map(|m| m.group))
        .max()
        .unwrap_or(0);
    let mut at = [0usize; 2];
    let mut base_us = 0i64;
    for group in 0..=groups {
        let range: Vec<std::ops::Range<usize>> = tracks
            .iter()
            .enumerate()
            .map(|(k, t)| {
                let length = t.samples[at[k]..]
                    .iter()
                    .take_while(|m| m.group == group)
                    .count();
                at[k]..at[k] + length
            })
            .collect();
        align_wrap(tracks, &range);
        let start_us = tracks
            .iter()
            .enumerate()
            .filter(|(k, _)| !range[*k].is_empty())
            .map(|(k, t)| to_us(t.samples[range[k].start].time, t.timescale))
            .min()
            .unwrap_or(0);
        let mut end_us = base_us;
        for (k, track) in tracks.iter_mut().enumerate() {
            let scale = track.timescale;
            let offset = to_units(base_us, scale) - to_units(start_us, scale);
            let part = &mut track.samples[range[k].clone()];
            for m in part.iter_mut() {
                m.time = m.time.saturating_add(offset);
            }
            if let Some(last) = part.last() {
                let step = if last.duration > 0 {
                    i64::from(last.duration)
                } else {
                    let previous = part.len().checked_sub(2).and_then(|i| part.get(i));
                    previous.map_or(0, |p| (last.time - p.time).max(0))
                };
                end_us = end_us.max(to_us(last.time + step, scale));
            }
            at[k] = range[k].end;
        }
        base_us = end_us;
    }
    for track in tracks.iter_mut() {
        set_durations(track);
    }
}

/// Renditions are demultiplexed separately, so one may have started just before the 33-bit
/// timestamp wrap and the other just after it. Puts both on the same side.
fn align_wrap(tracks: &mut [OutTrack; 2], range: &[std::ops::Range<usize>]) {
    const WRAP_US: i64 = (1i64 << 33) * 1_000_000 / 90_000;
    let start = |k: usize| {
        let track = &tracks[k];
        (!range[k].is_empty()).then(|| to_us(track.samples[range[k].start].time, track.timescale))
    };
    let (Some(video), Some(audio)) = (start(VIDEO), start(AUDIO)) else {
        return;
    };
    if video.abs_diff(audio) < WRAP_US.unsigned_abs() / 2 {
        return;
    }
    let early = if video < audio { VIDEO } else { AUDIO };
    let shift = to_units(WRAP_US, tracks[early].timescale);
    // Later groups unwrap from the same clock, so they move too.
    for m in &mut tracks[early].samples[range[early].start..] {
        m.time = m.time.saturating_add(shift);
    }
}

fn set_durations(track: &mut OutTrack) {
    let limit = i64::from(track.timescale) * MAX_GAP_SECONDS;
    let mut previous = 0u32;
    let count = track.samples.len();
    for i in 0..count {
        let next = track.samples.get(i + 1).map(|m| m.time);
        let m = &mut track.samples[i];
        let step = next.map(|n| n - m.time).filter(|d| *d > 0 && *d <= limit);
        let duration = match step.and_then(|d| u32::try_from(d).ok()) {
            Some(d) => d,
            None if m.duration > 0 => m.duration,
            None => previous,
        };
        m.duration = duration;
        previous = duration;
    }
    let start = track.samples.first().map_or(0, |m| m.time);
    if start > limit {
        // The tracks use unrelated clocks, so no offset between them can be kept.
        for m in &mut track.samples {
            m.time -= start;
        }
    } else if let Some(first) = track.samples.first_mut() {
        // MP4 timelines start at zero: a track that starts later holds its first sample longer.
        let delay = u32::try_from(start.max(0)).unwrap_or(0);
        first.duration = first.duration.saturating_add(delay);
    }
}

/// Alternates the tracks in runs of about [`CHUNK_US`].
fn interleave(tracks: &[OutTrack; 2]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut at = [0usize; 2];
    loop {
        let start = |k: usize| {
            tracks[k]
                .samples
                .get(at[k])
                .map(|m| to_us(m.time, tracks[k].timescale))
        };
        let (kind, from) = match (start(VIDEO), start(AUDIO)) {
            (Some(v), Some(a)) if a < v => (AUDIO, a),
            (Some(v), _) => (VIDEO, v),
            (None, Some(a)) => (AUDIO, a),
            (None, None) => return runs,
        };
        let until = to_units(from.saturating_add(CHUNK_US), tracks[kind].timescale);
        let count = tracks[kind].samples[at[kind]..]
            .iter()
            .take_while(|m| m.time < until)
            .count()
            .max(1);
        runs.push((kind, count));
        at[kind] += count;
    }
}

/// A muxer holding the metadata of every sample, finalized.
fn muxer(layout: &Layout, reserved_moov_box_size: usize) -> Result<Mp4FileMuxer, StreamError> {
    let failed = |_| StreamError::Media("the samples cannot be written as MP4");
    let mut muxer = Mp4FileMuxer::with_options(Mp4FileMuxerOptions {
        reserved_moov_box_size,
        creation_timestamp: Duration::ZERO,
        ..Mp4FileMuxerOptions::default()
    })
    .map_err(failed)?;
    let mut position = muxer.initial_boxes_bytes().len() as u64;
    let mut at = [0usize; 2];
    for &(kind, count) in &layout.runs {
        let track = &layout.tracks[kind];
        let timescale = NonZeroU32::new(track.timescale)
            .ok_or(StreamError::Media("track without a timescale"))?;
        for m in track.samples.iter().skip(at[kind]).take(count) {
            muxer
                .append_sample(&Sample {
                    track_kind: if kind == VIDEO {
                        TrackKind::Video
                    } else {
                        TrackKind::Audio
                    },
                    sample_entry: if at[kind] == 0 {
                        track.entry.clone()
                    } else {
                        None
                    },
                    keyframe: m.keyframe,
                    timescale,
                    duration: m.duration,
                    composition_time_offset: (kind == VIDEO).then_some(i64::from(m.cts)),
                    data_offset: position,
                    data_size: m.size as usize,
                })
                .map_err(failed)?;
            position += u64::from(m.size);
            at[kind] += 1;
        }
    }
    muxer.finalize().map_err(failed)?;
    Ok(muxer)
}

/// The boxes in front of the sample data, with the index ahead of it (faststart).
fn head(layout: &Layout) -> Result<Vec<u8>, StreamError> {
    let failed = || StreamError::Media("the MP4 index could not be laid out");
    let mut reserve = 0;
    for _ in 0..4 {
        let built = muxer(layout, reserve)?;
        let data_start = built.initial_boxes_bytes().len() as u64;
        let boxes = built.finalized_boxes().ok_or_else(failed)?;
        if boxes.is_faststart_enabled() {
            let mut head = Vec::new();
            for (offset, bytes) in boxes.offset_and_bytes_pairs() {
                if offset != head.len() as u64 {
                    return Err(failed());
                }
                head.extend_from_slice(bytes);
            }
            if head.len() as u64 != data_start {
                return Err(failed());
            }
            return Ok(head);
        }
        reserve = boxes.moov_box_size();
    }
    Err(failed())
}

/// Second pass: writes the file. `progress` receives `(written, total)` sample bytes.
pub fn write_layout(
    inputs: &[TrackInput],
    layout: &Layout,
    out: &mut dyn Write,
    progress: &mut dyn FnMut(u64, u64),
    cancel: &CancellationToken,
) -> Result<u64, StreamError> {
    let head = head(layout)?;
    // Samples are small; one system call for each would dominate the assembly.
    let mut out = std::io::BufWriter::with_capacity(WRITE_BUFFER, out);
    out.write_all(&head)?;
    let total = layout.media_bytes();
    let mut written = 0u64;

    let mut sources: Vec<Source<'_>> = inputs.iter().map(Source::new).collect();
    // For each output track: segment index and sample index inside it.
    let mut cursor = [(0usize, 0usize); 2];
    let mut at = [0usize; 2];
    let changed = || StreamError::Media("a segment changed while the file was written");
    for &(kind, count) in &layout.runs {
        let index = layout.tracks[kind].source.ok_or_else(changed)?;
        for _ in 0..count {
            let (media, frame) = loop {
                let (segment, sample) = cursor[kind];
                let (_, media) = sources[index].get(segment, cancel)?.ok_or_else(changed)?;
                if let Some(frame) =
                    elementary(&media, kind).and_then(|e| e.frames.get(sample).copied())
                {
                    cursor[kind].1 += 1;
                    break (media, frame);
                }
                cursor[kind] = (segment + 1, 0);
                // Keep what the other output track still has to read from the same source.
                let needed = (0..2)
                    .filter(|&k| layout.tracks[k].source == Some(index))
                    .filter(|&k| at[k] < layout.tracks[k].samples.len())
                    .map(|k| cursor[k].0)
                    .min()
                    .unwrap_or(segment + 1);
                sources[index].release_before(needed);
            };
            let bytes = media.sample(&frame).ok_or_else(changed)?;
            if layout.tracks[kind]
                .samples
                .get(at[kind])
                .is_none_or(|m| m.size != frame.size)
            {
                return Err(changed());
            }
            out.write_all(bytes)?;
            written += u64::from(frame.size);
            at[kind] += 1;
        }
        progress(written, total);
    }
    out.flush()?;
    Ok(head.len() as u64 + written)
}

#[cfg(test)]
pub(crate) mod tests;
