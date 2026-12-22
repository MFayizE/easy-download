//! `MPEG-TS` demultiplexer for `HLS` / `DASH` segments: `H.264` or `HEVC` video and `AAC` audio.
//!
//! Video frames are rebuilt from the concatenated elementary stream (one packet is **not** one
//! frame), `33`-bit timestamps are unwrapped across segments, unknown stream types are ignored,
//! and every buffer is bounded by the size of the segment.

use super::adts::AdtsWriter;
use super::es::{self, AccessUnit, Elementary, Frame, SegmentMedia, VideoCodec};
use super::{StreamError, drm, limits};

const PACKET: usize = 188;
const SYNC: u8 = 0x47;
const MAX_SECTION: usize = 4096;
/// Frame duration assumed when a stream carries a single timestamp: 1/30 s at 90 kHz.
const DEFAULT_STEP: i64 = 3000;

/// State carried from one segment of a track to the next.
#[derive(Debug, Default, Clone)]
pub struct TsState {
    /// Last unwrapped 90 kHz timestamp.
    pub clock: Option<i64>,
    /// An audio frame cut in two by a segment boundary.
    audio_tail: Vec<u8>,
}

impl TsState {
    /// Forgets the timeline, at a discontinuity.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Extends a 33-bit timestamp so that it stays close to the previous one.
pub fn unwrap_timestamp(clock: &mut Option<i64>, raw: i64) -> i64 {
    const MODULUS: i64 = 1 << 33;
    let value = match *clock {
        None => raw,
        Some(last) => {
            let mut delta = (raw - last.rem_euclid(MODULUS)).rem_euclid(MODULUS);
            if delta >= MODULUS / 2 {
                delta -= MODULUS;
            }
            last.saturating_add(delta)
        }
    };
    *clock = Some(value);
    value
}

/// `(offset in the elementary stream, pts, dts)` of one packetized elementary stream packet.
type Mark = (usize, i64, i64);

#[derive(Default)]
struct Stream {
    pid: u16,
    buffer: Vec<u8>,
    marks: Vec<Mark>,
    /// A packet header has been seen, so continuation packets are meaningful.
    started: bool,
    continuity: Option<u8>,
}

#[derive(Default)]
struct Demuxer {
    pmt_pid: Option<u16>,
    pat: Vec<u8>,
    pmt: Vec<u8>,
    video: Option<(Stream, VideoCodec)>,
    audio: Option<Stream>,
    has_pmt: bool,
}

/// Demultiplexes one whole segment.
pub fn demux(data: &[u8], state: &mut TsState) -> Result<SegmentMedia, StreamError> {
    if data.is_empty() || !data.len().is_multiple_of(PACKET) {
        return Err(StreamError::Media("truncated transport stream"));
    }
    let mut demuxer = Demuxer::default();
    for packet in data.as_chunks::<PACKET>().0 {
        demuxer.packet(packet, state)?;
    }
    if !demuxer.has_pmt {
        return Err(StreamError::Media(
            "transport stream without a program table",
        ));
    }
    demuxer.finish(state)
}

/// `true` when `data` starts like a transport stream.
pub fn looks_like_ts(data: &[u8]) -> bool {
    data.first() == Some(&SYNC) && data.get(PACKET).is_none_or(|b| *b == SYNC)
}

impl Demuxer {
    fn packet(&mut self, packet: &[u8], state: &mut TsState) -> Result<(), StreamError> {
        if packet[0] != SYNC {
            return Err(StreamError::Media("transport stream lost synchronisation"));
        }
        if packet[1] & 0x80 != 0 {
            return Err(StreamError::Media("damaged transport packet"));
        }
        if packet[3] & 0xC0 != 0 {
            return Err(StreamError::Drm("scrambled transport stream"));
        }
        let start = packet[1] & 0x40 != 0;
        let pid = u16::from_be_bytes([packet[1] & 0x1F, packet[2]]);
        if packet[3] & 0x10 == 0 {
            return Ok(());
        }
        let offset = if packet[3] & 0x20 != 0 {
            5 + usize::from(packet[4])
        } else {
            4
        };
        let payload = packet
            .get(offset..)
            .ok_or(StreamError::Media("invalid adaptation field"))?;

        if pid == 0 {
            if let Some(section) = section(&mut self.pat, payload, start)? {
                self.pmt_pid = program_map_pid(&section);
            }
            return Ok(());
        }
        if Some(pid) == self.pmt_pid {
            if !self.has_pmt
                && let Some(section) = section(&mut self.pmt, payload, start)?
            {
                self.program_map(&section)?;
            }
            return Ok(());
        }
        let continuity = packet[3] & 0x0F;
        let stream = match (&mut self.video, &mut self.audio) {
            (Some((v, _)), _) if v.pid == pid => v,
            (_, Some(a)) if a.pid == pid => a,
            _ => return Ok(()),
        };
        // A repeated counter is a duplicated packet.
        if stream.continuity.replace(continuity) == Some(continuity) && !start {
            return Ok(());
        }
        if start {
            let (pts, dts, body) = pes_header(payload)?;
            if let Some(pts) = pts {
                let dts = unwrap_timestamp(&mut state.clock, dts.unwrap_or(pts));
                let pts = unwrap_timestamp(&mut state.clock, pts);
                stream.marks.push((stream.buffer.len(), pts, dts));
            }
            stream.started = true;
            stream.buffer.extend_from_slice(body);
        } else if stream.started {
            stream.buffer.extend_from_slice(payload);
        }
        Ok(())
    }

    fn program_map(&mut self, section: &[u8]) -> Result<(), StreamError> {
        if section.first() != Some(&2) || section.len() < 12 {
            return Err(StreamError::Media("invalid program map"));
        }
        self.has_pmt = true;
        let info = usize::from(u16::from_be_bytes([section[10] & 0x0F, section[11]]));
        let mut entries = section.get(12 + info..).unwrap_or_default();
        let mut unsupported_audio = false;
        while let [kind, a, b, c, d, ..] = *entries {
            drm::check_ts_stream_type(kind)?;
            let pid = u16::from_be_bytes([a & 0x1F, b]);
            let stream = Stream {
                pid,
                ..Stream::default()
            };
            match kind {
                0x1B if self.video.is_none() => self.video = Some((stream, VideoCodec::H264)),
                0x24 if self.video.is_none() => self.video = Some((stream, VideoCodec::Hevc)),
                0x0F if self.audio.is_none() => self.audio = Some(stream),
                // MPEG-1/2 audio, LATM AAC, AC-3, E-AC-3.
                0x03 | 0x04 | 0x11 | 0x81 | 0x87 => unsupported_audio = true,
                // MPEG-2 and MPEG-4 part 2 video.
                0x01 | 0x02 | 0x10 => {
                    return Err(StreamError::Unsupported("MPEG video".to_owned()));
                }
                _ => {}
            }
            let length = usize::from(u16::from_be_bytes([c & 0x0F, d]));
            entries = entries.get(5 + length..).unwrap_or_default();
        }
        if unsupported_audio && self.audio.is_none() {
            return Err(StreamError::Unsupported("audio is not AAC".to_owned()));
        }
        Ok(())
    }

    fn finish(self, state: &mut TsState) -> Result<SegmentMedia, StreamError> {
        let mut out = SegmentMedia::default();
        if let Some((stream, codec)) = self.video {
            out.video = video_track(&stream, codec, &mut out.data)?;
        }
        if let Some(stream) = self.audio {
            out.audio = audio_track(&stream, state, &mut out.data)?;
        }
        if out.video.is_none() && out.audio.is_none() {
            return Err(StreamError::Media(
                "transport stream without audio or video",
            ));
        }
        Ok(out)
    }
}

/// Collects a program table section that may span packets.
fn section(
    buffer: &mut Vec<u8>,
    payload: &[u8],
    start: bool,
) -> Result<Option<Vec<u8>>, StreamError> {
    if start {
        let pointer = usize::from(payload.first().copied().unwrap_or(0));
        buffer.clear();
        buffer.extend_from_slice(payload.get(1 + pointer..).unwrap_or_default());
    } else if buffer.is_empty() {
        return Ok(None);
    } else {
        buffer.extend_from_slice(payload);
    }
    if buffer.len() > MAX_SECTION {
        return Err(StreamError::Limit("program table larger than 4 KiB"));
    }
    let [_, high, low, ..] = **buffer else {
        return Ok(None);
    };
    let length = usize::from(u16::from_be_bytes([high & 0x0F, low]));
    // The section ends with a 4-byte CRC that is not needed here.
    let Some(end) = (3 + length).checked_sub(4) else {
        return Err(StreamError::Media("invalid program table"));
    };
    if buffer.len() < 3 + length {
        return Ok(None);
    }
    let out = buffer.get(..end).unwrap_or_default().to_vec();
    buffer.clear();
    Ok(Some(out))
}

fn program_map_pid(pat: &[u8]) -> Option<u16> {
    pat.get(8..)?
        .as_chunks::<4>()
        .0
        .iter()
        .find(|e| u16::from_be_bytes([e[0], e[1]]) != 0)
        .map(|e| u16::from_be_bytes([e[2] & 0x1F, e[3]]))
}

/// `(pts, dts, elementary bytes)` of one packet.
type PesParts<'a> = (Option<i64>, Option<i64>, &'a [u8]);

fn pes_header(payload: &[u8]) -> Result<PesParts<'_>, StreamError> {
    let invalid = || StreamError::Media("invalid packet header");
    if payload.get(..3) != Some(&[0, 0, 1]) {
        return Err(invalid());
    }
    let flags = *payload.get(7).ok_or_else(invalid)?;
    let header = usize::from(*payload.get(8).ok_or_else(invalid)?);
    let body = payload.get(9 + header..).ok_or_else(invalid)?;
    let stamp = |at: usize| -> Result<i64, StreamError> {
        let b = payload.get(at..at + 5).ok_or_else(invalid)?;
        Ok((i64::from(b[0] >> 1 & 7) << 30)
            | (i64::from(b[1]) << 22)
            | (i64::from(b[2] >> 1) << 15)
            | (i64::from(b[3]) << 7)
            | i64::from(b[4] >> 1))
    };
    let pts = (flags & 0x80 != 0).then(|| stamp(9)).transpose()?;
    let dts = (flags & 0xC0 == 0xC0).then(|| stamp(14)).transpose()?;
    Ok((pts, dts, body))
}

/// Gives every access unit a decode time: a packet's timestamp belongs to the first unit that
/// starts inside that packet; other units continue at the same pace.
fn timestamps(units: &[AccessUnit<'_>], marks: &[Mark]) -> Result<Vec<(i64, i64)>, StreamError> {
    let mut found: Vec<Option<(i64, i64)>> = Vec::with_capacity(units.len());
    let mut next = 0;
    for unit in units {
        let mut mark = None;
        while let Some(&(offset, pts, dts)) = marks.get(next)
            && offset <= unit.start
        {
            mark = Some((pts, dts));
            next += 1;
        }
        found.push(mark);
    }
    let mut known = found
        .iter()
        .enumerate()
        .filter_map(|(i, m)| Some((i, (*m)?)));
    let first = known
        .next()
        .ok_or(StreamError::Media("video without timestamps"))?;
    // Pace from the first two timed units.
    let step = known.next().map_or(DEFAULT_STEP, |second| {
        let units = i64::try_from(second.0 - first.0).unwrap_or(1).max(1);
        ((second.1.1 - first.1.1) / units).clamp(1, 90_000)
    });
    let lead = i64::try_from(first.0).unwrap_or(0);
    let offset = first.1.0 - first.1.1;
    let mut last = first.1.1 - step * (lead + 1);
    Ok(found
        .into_iter()
        .map(|mark| {
            let (pts, dts) = mark.unwrap_or_else(|| (last + step + offset, last + step));
            last = dts;
            (pts, dts)
        })
        .collect())
}

fn video_track(
    stream: &Stream,
    codec: VideoCodec,
    data: &mut Vec<u8>,
) -> Result<Option<Elementary>, StreamError> {
    let units = es::access_units(codec, &stream.buffer)?;
    if units.is_empty() {
        return Ok(None);
    }
    let times = timestamps(&units, &stream.marks)?;
    let mut frames = Vec::with_capacity(units.len());
    for (unit, (pts, dts)) in units.iter().zip(times) {
        let offset = data.len();
        es::write_length_prefixed(unit, data)?;
        frames.push(Frame {
            time: dts,
            duration: None,
            cts: i32::try_from(pts - dts)
                .map_err(|_| StreamError::Media("presentation time out of range"))?,
            keyframe: unit.keyframe,
            offset: u32::try_from(offset)
                .map_err(|_| StreamError::Limit("segment larger than 256 MiB"))?,
            size: u32::try_from(data.len() - offset)
                .map_err(|_| StreamError::Limit("segment larger than 256 MiB"))?,
        });
    }
    Ok(Some(Elementary {
        timescale: 90_000,
        entry: es::video_entry(codec, &units)?,
        frames,
    }))
}

fn audio_track(
    stream: &Stream,
    state: &mut TsState,
    data: &mut Vec<u8>,
) -> Result<Option<Elementary>, StreamError> {
    let carried = state.audio_tail.len();
    let mut buffer = std::mem::take(&mut state.audio_tail);
    buffer.extend_from_slice(&stream.buffer);
    let mut writer = AdtsWriter::new();
    let mut at = 0;
    let mut next = 0;
    while let Some(header) = buffer.get(at..at + 7) {
        let length = (usize::from(header[3] & 0x3) << 11)
            | (usize::from(header[4]) << 3)
            | usize::from(header[5] >> 5);
        if header[0] != 0xFF || header[1] & 0xF0 != 0xF0 || length < 7 {
            return Err(StreamError::Media("audio stream lost synchronisation"));
        }
        let Some(frame) = buffer.get(at..at + length) else {
            break;
        };
        // A frame takes the timestamp of the packet it starts in, if it is the first one there.
        let mut pts = None;
        while let Some(&(offset, mark_pts, _)) = stream.marks.get(next)
            && offset + carried <= at
        {
            pts = Some(mark_pts);
            next += 1;
        }
        writer.push(frame, pts, data)?;
        at += length;
    }
    buffer.drain(..at.min(buffer.len()));
    state.audio_tail = buffer;
    let track = writer.finish();
    if let Some(t) = &track
        && t.frames.len() as u64 > limits::MAX_SAMPLES_PER_SEGMENT
    {
        return Err(StreamError::Limit("more than 65,536 samples in a segment"));
    }
    Ok(track)
}

#[cfg(test)]
pub(crate) mod tests;
