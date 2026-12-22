//! Checks every MP4 structure **before** `shiguredo_mp4` reads it: box sizes, declared sample
//! counts (a 112-byte segment can otherwise make the demuxer allocate 1.5 GiB), DRM boxes, and
//! the layout the demuxer expects (one `moof` + `mdat` pair per call).
//!
//! Only box headers and a few fixed fields are read; nothing is allocated from a declared count.

use std::ops::Range;

use super::plan::ByteRange;
use super::{StreamError, drm, limits};

/// One box: `data[start..end]`, payload from `payload`.
#[derive(Debug, Clone, Copy)]
pub struct BoxRef {
    pub kind: [u8; 4],
    pub start: usize,
    pub payload: usize,
    pub end: usize,
}

impl BoxRef {
    fn body<'a>(&self, data: &'a [u8]) -> &'a [u8] {
        data.get(self.payload..self.end).unwrap_or_default()
    }
}

/// Iterates the sibling boxes of `data[range]`.
fn boxes(data: &[u8], range: Range<usize>) -> impl Iterator<Item = Result<BoxRef, StreamError>> {
    let mut offset = range.start;
    let end = range.end.min(data.len());
    std::iter::from_fn(move || {
        if offset >= end {
            return None;
        }
        let parsed = read_box(data, offset, end);
        offset = parsed.as_ref().map_or(end, |b| b.end);
        Some(parsed)
    })
}

fn read_box(data: &[u8], start: usize, limit: usize) -> Result<BoxRef, StreamError> {
    let truncated = StreamError::Media("truncated box");
    let (Some(size), Some(kind)) = (be32(data, start), array::<4>(data, start + 4)) else {
        return Err(truncated);
    };
    let (size, header) = match size {
        0 => ((limit - start) as u64, 8),
        1 => match be64(data, start + 8) {
            Some(large) => (large, 16),
            None => return Err(truncated),
        },
        n => (u64::from(n), 8),
    };
    let size = usize::try_from(size).ok().filter(|s| *s >= header);
    let end = size
        .and_then(|s| start.checked_add(s))
        .filter(|e| *e <= limit);
    match end {
        Some(end) => Ok(BoxRef {
            kind,
            start,
            payload: start + header,
            end,
        }),
        None => Err(StreamError::Media("box size outside its parent")),
    }
}

fn array<const N: usize>(data: &[u8], offset: usize) -> Option<[u8; N]> {
    data.get(offset..offset.checked_add(N)?)?.try_into().ok()
}

fn be32(data: &[u8], offset: usize) -> Option<u32> {
    array::<4>(data, offset).map(u32::from_be_bytes)
}

fn be64(data: &[u8], offset: usize) -> Option<u64> {
    array::<8>(data, offset).map(u64::from_be_bytes)
}

/// Reads a field whose width depends on the full-box version (`0`: 32 bits, `1`: 64 bits).
fn versioned(body: &[u8], offset: usize, version: u8) -> Option<u64> {
    if version == 1 {
        be64(body, offset)
    } else {
        be32(body, offset).map(u64::from)
    }
}

/// One track of an init section.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InitTrack {
    pub track_id: u32,
    /// Microseconds to subtract from the track's decode times (from `elst`).
    pub shift_us: i64,
    /// Video or audio; captions, subtitles and timed metadata are not copied.
    pub media: bool,
}

/// Validates an init section and describes its tracks.
pub fn check_init(data: &[u8]) -> Result<Vec<InitTrack>, StreamError> {
    if data.len() > limits::MAX_INIT_BYTES {
        return Err(StreamError::Limit("init section larger than 1 MiB"));
    }
    let mut movie_timescale = 1;
    let mut edits = Vec::new();
    let mut found_moov = false;
    for top in boxes(data, 0..data.len()) {
        let top = top?;
        drm::check_box_type(top.kind)?;
        if &top.kind != b"moov" {
            continue;
        }
        found_moov = true;
        for child in boxes(data, top.payload..top.end) {
            let child = child?;
            drm::check_box_type(child.kind)?;
            match &child.kind {
                b"mvhd" => movie_timescale = header_timescale(child.body(data))?,
                b"trak" => {
                    if edits.len() >= 16 {
                        return Err(StreamError::Limit("more than 16 tracks"));
                    }
                    edits.push(check_trak(data, child)?);
                }
                _ => {}
            }
        }
    }
    if !found_moov {
        return Err(StreamError::Media("init section without moov"));
    }
    Ok(edits
        .into_iter()
        .map(|t| InitTrack {
            track_id: t.track_id,
            shift_us: micros(t.media_time, t.timescale) - micros(t.delay, movie_timescale),
            media: t.media,
        })
        .collect())
}

fn micros(value: u64, timescale: u32) -> i64 {
    let value = u128::from(value) * 1_000_000 / u128::from(timescale.max(1));
    // Clamped so that later arithmetic on timestamps cannot overflow.
    i64::try_from(value.min(1 << 62)).unwrap_or(0)
}

fn header_timescale(body: &[u8]) -> Result<u32, StreamError> {
    let version = body.first().copied().unwrap_or(0);
    let offset = if version == 1 { 20 } else { 12 };
    be32(body, offset)
        .filter(|t| *t > 0)
        .ok_or(StreamError::Media("missing timescale"))
}

#[derive(Default)]
struct TrackHeader {
    track_id: u32,
    timescale: u32,
    media_time: u64,
    delay: u64,
    media: bool,
}

/// Walks one `trak`, refusing DRM boxes and encrypted sample entries at every level.
fn check_trak(data: &[u8], trak: BoxRef) -> Result<TrackHeader, StreamError> {
    let mut header = TrackHeader::default();
    for child in boxes(data, trak.payload..trak.end) {
        let child = child?;
        drm::check_box_type(child.kind)?;
        match &child.kind {
            b"tkhd" => {
                let body = child.body(data);
                let offset = if body.first() == Some(&1) { 20 } else { 12 };
                header.track_id = be32(body, offset).ok_or(StreamError::Media("short tkhd"))?;
            }
            b"edts" => {
                for elst in boxes(data, child.payload..child.end) {
                    let elst = elst?;
                    if &elst.kind == b"elst" {
                        read_edits(elst.body(data), &mut header);
                    }
                }
            }
            b"mdia" => check_media(data, child, &mut header)?,
            _ => {}
        }
    }
    Ok(header)
}

fn check_media(data: &[u8], mdia: BoxRef, header: &mut TrackHeader) -> Result<(), StreamError> {
    for child in boxes(data, mdia.payload..mdia.end) {
        let child = child?;
        drm::check_box_type(child.kind)?;
        match &child.kind {
            b"mdhd" => header.timescale = header_timescale(child.body(data))?,
            b"hdlr" => {
                let handler = array::<4>(child.body(data), 8);
                header.media = matches!(handler.as_ref(), Some(b"vide" | b"soun"));
            }
            b"minf" => {
                for stbl in boxes(data, child.payload..child.end) {
                    let stbl = stbl?;
                    if &stbl.kind != b"stbl" {
                        continue;
                    }
                    for stsd in boxes(data, stbl.payload..stbl.end) {
                        let stsd = stsd?;
                        drm::check_box_type(stsd.kind)?;
                        if &stsd.kind == b"stsd" {
                            // Version/flags and entry count precede the sample entries.
                            for entry in boxes(data, stsd.payload.saturating_add(8)..stsd.end) {
                                drm::check_box_type(entry?.kind)?;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Takes the leading empty edit as a delay and the first real edit's media time.
fn read_edits(body: &[u8], header: &mut TrackHeader) {
    let version = body.first().copied().unwrap_or(0);
    // Each entry: segment duration, media time (both `width` bytes) and a 4-byte rate.
    let width = if version == 1 { 8 } else { 4 };
    let count = be32(body, 4).unwrap_or(0).min(8);
    for i in 0..count as usize {
        let at = 8 + i * (2 * width + 4);
        let (Some(duration), Some(time)) = (
            versioned(body, at, version),
            versioned(body, at + width, version),
        ) else {
            return;
        };
        let empty = if version == 1 {
            time == u64::MAX
        } else {
            time == u64::from(u32::MAX)
        };
        if empty {
            header.delay = duration;
        } else {
            header.media_time = time;
            return;
        }
    }
}

/// The parts of one media segment that are handed to the demuxer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Fragments {
    /// Each range is exactly one `moof` immediately followed by its `mdat`.
    pub ranges: Vec<Range<usize>>,
    /// Samples declared by all `trun` boxes of the segment.
    pub samples: u64,
}

/// Splits a media segment, skipping `styp`, `sidx`, `prft`, `emsg`, `free` and other boxes, and
/// refuses it when the declared sample counts are too large.
pub fn split_segment(data: &[u8]) -> Result<Fragments, StreamError> {
    if data.len() as u64 > limits::MAX_SEGMENT_BYTES {
        return Err(StreamError::Limit("segment larger than 256 MiB"));
    }
    let mut out = Fragments::default();
    let mut moof: Option<BoxRef> = None;
    for top in boxes(data, 0..data.len()) {
        let top = top?;
        drm::check_box_type(top.kind)?;
        match (&top.kind, moof.take()) {
            (b"mdat", Some(m)) => out.ranges.push(m.start..top.end),
            (_, Some(_)) => return Err(StreamError::Media("moof without a following mdat")),
            (b"moof", None) => {
                count_samples(data, top, &mut out.samples)?;
                moof = Some(top);
            }
            _ => {}
        }
    }
    if moof.is_some() || out.ranges.is_empty() {
        return Err(StreamError::Media("no complete moof and mdat pair"));
    }
    Ok(out)
}

fn count_samples(data: &[u8], moof: BoxRef, total: &mut u64) -> Result<(), StreamError> {
    for traf in boxes(data, moof.payload..moof.end) {
        let traf = traf?;
        drm::check_box_type(traf.kind)?;
        if &traf.kind != b"traf" {
            continue;
        }
        for child in boxes(data, traf.payload..traf.end) {
            let child = child?;
            drm::check_box_type(child.kind)?;
            if &child.kind == b"trun" {
                let count = be32(child.body(data), 4).ok_or(StreamError::Media("short trun"))?;
                *total += u64::from(count);
                if *total > limits::MAX_SAMPLES_PER_SEGMENT {
                    return Err(StreamError::Limit("more than 65,536 samples in a segment"));
                }
            }
        }
    }
    Ok(())
}

/// Turns every `traf` of a track outside `keep` into a `free` box of the same size, so the data
/// offsets of the others stay valid. `false` when the fragment has nothing left to read.
pub fn keep_tracks(fragment: &mut [u8], keep: &[u32]) -> Result<bool, StreamError> {
    let mut unwanted = Vec::new();
    let mut kept = false;
    for top in boxes(fragment, 0..fragment.len()) {
        let top = top?;
        if &top.kind != b"moof" {
            continue;
        }
        for traf in boxes(fragment, top.payload..top.end) {
            let traf = traf?;
            if &traf.kind != b"traf" {
                continue;
            }
            let mut header = None;
            for child in boxes(fragment, traf.payload..traf.end) {
                let child = child?;
                if &child.kind == b"tfhd" {
                    let body = child.body(fragment);
                    header = be32(body, 0).zip(be32(body, 4));
                }
            }
            let (flags, id) = header.ok_or(StreamError::Media("traf without tfhd"))?;
            if !keep.contains(&id) {
                unwanted.push(traf.start + 4);
                continue;
            }
            kept = true;
            // Without its own base (`default-base-is-moof` or `base-data-offset`), a track's
            // data starts where the previous one ends.
            if !unwanted.is_empty() && flags & 0x02_0001 == 0 {
                return Err(StreamError::Unsupported(
                    "data offsets that depend on a track that is not copied".to_owned(),
                ));
            }
        }
    }
    for at in unwanted {
        if let Some(kind) = fragment.get_mut(at..at + 4) {
            kind.copy_from_slice(b"free");
        }
    }
    Ok(kept)
}

/// Reads a `sidx` box that was fetched from `index_range` of a media file and returns the byte
/// range and duration of each subsegment.
pub fn parse_sidx(
    data: &[u8],
    index_range: ByteRange,
) -> Result<Vec<(ByteRange, u64)>, StreamError> {
    let short = || StreamError::Media("short sidx");
    let mut found = None;
    for top in boxes(data, 0..data.len()) {
        let top = top?;
        if &top.kind == b"sidx" {
            found = Some(top);
            break;
        }
    }
    let sidx = found.ok_or(StreamError::Media("index range holds no sidx"))?;
    let body = sidx.body(data);
    let version = *body.first().ok_or_else(short)?;
    let width = if version == 1 { 8 } else { 4 };
    let timescale = be32(body, 8).filter(|t| *t > 0).ok_or_else(short)?;
    let first_offset = versioned(body, 12 + width, version).ok_or_else(short)?;
    let count_at = 12 + 2 * width + 2;
    let count = usize::from(u16::from_be_bytes(array(body, count_at).ok_or_else(short)?));
    if count > limits::MAX_SEGMENTS_PER_TRACK {
        return Err(StreamError::Limit("more than 20,000 segments"));
    }
    let overflow = || StreamError::Media("sidx offset overflow");
    // Offsets are relative to the first byte after the sidx box.
    let mut offset = index_range
        .start
        .checked_add(sidx.end as u64)
        .and_then(|o| o.checked_add(first_offset))
        .ok_or_else(overflow)?;
    let mut out = Vec::with_capacity(count.min(body.len() / 12));
    for i in 0..count {
        let at = count_at + 2 + i * 12;
        let reference = be32(body, at).ok_or_else(short)?;
        if reference >> 31 != 0 {
            return Err(StreamError::Unsupported("hierarchical sidx".to_owned()));
        }
        let duration = be32(body, at + 4).ok_or_else(short)?;
        let size = u64::from(reference);
        if size > limits::MAX_SEGMENT_BYTES {
            return Err(StreamError::Limit("segment larger than 256 MiB"));
        }
        let range = ByteRange::new(offset, size).map_err(|_| overflow())?;
        out.push((range, u64::from(duration) * 1000 / u64::from(timescale)));
        offset = offset.checked_add(size).ok_or_else(overflow)?;
    }
    if out.is_empty() {
        return Err(StreamError::Media("sidx lists no subsegment"));
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests;
