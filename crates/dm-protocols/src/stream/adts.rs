//! `AAC` in `ADTS` framing, as found inside transport streams and as packed `.aac` segments with
//! an `ID3` timestamp.

use shiguredo_mp4::bitstream::aac::{
    AdtsHeader, AudioSpecificConfig, Mp4aSampleEntryConfig, SamplingFrequency, build_mp4a_box,
    parse_adts_frame,
};
use shiguredo_mp4::boxes::SampleEntry;

use super::es::{Elementary, Frame, SegmentMedia};
use super::{StreamError, limits};

/// Samples in one `AAC-LC` frame.
pub const SAMPLES_PER_FRAME: i64 = 1024;
const RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];
const TIMESTAMP_OWNER: &[u8] = b"com.apple.streaming.transportStreamTimestamp\0";

/// Appends `ADTS` frames to a track, keeping times in samples.
pub struct AdtsWriter {
    track: Elementary,
    /// Time of the next frame in the track timescale.
    next: Option<i64>,
}

impl Default for AdtsWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl AdtsWriter {
    pub fn new() -> Self {
        Self {
            track: Elementary::default(),
            next: None,
        }
    }

    /// Adds every frame of `stream`. `pts_90k` is the timestamp of the first frame; frames after
    /// it follow each other without gaps unless a later timestamp says otherwise.
    pub fn push(
        &mut self,
        stream: &[u8],
        pts_90k: Option<i64>,
        data: &mut Vec<u8>,
    ) -> Result<(), StreamError> {
        let mut rest = stream;
        let mut first = true;
        while !rest.is_empty() {
            let (header, payload) = parse_adts_frame(rest)
                .map_err(|_| StreamError::Unsupported("audio is not ADTS AAC-LC".to_owned()))?;
            self.configure(&header)?;
            if first {
                first = false;
                self.anchor(pts_90k);
            }
            let time = self.next.unwrap_or(0);
            if self.track.frames.len() as u64 >= limits::MAX_SAMPLES_PER_SEGMENT {
                return Err(StreamError::Limit("more than 65,536 samples in a segment"));
            }
            let offset = u32::try_from(data.len())
                .map_err(|_| StreamError::Limit("segment larger than 256 MiB"))?;
            data.extend_from_slice(payload);
            self.track.frames.push(Frame {
                time,
                duration: Some(1024),
                cts: 0,
                keyframe: true,
                offset,
                size: u32::try_from(payload.len()).unwrap_or(u32::MAX),
            });
            self.next = Some(time + SAMPLES_PER_FRAME);
            rest = rest
                .get(usize::from(header.frame_length)..)
                .unwrap_or_default();
        }
        Ok(())
    }

    /// Re-anchors on a timestamp only when it disagrees by more than one frame, so that rounding
    /// between the 90 kHz clock and the sample rate never adds jitter.
    fn anchor(&mut self, pts_90k: Option<i64>) {
        let Some(pts) = pts_90k else {
            return;
        };
        let rate = i128::from(self.track.timescale);
        let units = i64::try_from((i128::from(pts) * rate + 45_000) / 90_000).unwrap_or(0);
        match self.next {
            Some(next) if (units - next).abs() <= SAMPLES_PER_FRAME => {}
            _ => self.next = Some(units),
        }
    }

    fn configure(&mut self, header: &AdtsHeader) -> Result<(), StreamError> {
        let unsupported = || StreamError::Unsupported("unsupported AAC configuration".to_owned());
        let rate = *RATES
            .get(usize::from(header.sampling_frequency_index))
            .ok_or_else(unsupported)?;
        let asc = AudioSpecificConfig {
            audio_object_type: header.audio_object_type,
            sampling_frequency: SamplingFrequency::from_hz(rate).map_err(|_| unsupported())?,
            channel_configuration: header.channel_configuration,
        };
        let entry = SampleEntry::Mp4a(
            build_mp4a_box(
                &asc,
                &Mp4aSampleEntryConfig {
                    es_id: 1,
                    buffer_size_db: 0,
                    max_bitrate: 0,
                    avg_bitrate: 0,
                },
            )
            .map_err(|_| unsupported())?,
        );
        match &self.track.entry {
            None => {
                self.track.entry = Some(entry);
                self.track.timescale = rate;
                Ok(())
            }
            Some(known) if *known == entry => Ok(()),
            Some(_) => Err(StreamError::Unsupported(
                "audio configuration changes inside the stream".to_owned(),
            )),
        }
    }

    pub fn finish(self) -> Option<Elementary> {
        (!self.track.frames.is_empty()).then_some(self.track)
    }
}

/// Reads a leading `ID3v2` tag: returns its total length and the transport-stream timestamp.
pub fn id3_tag(data: &[u8]) -> Option<(usize, Option<i64>)> {
    let header = data.get(..10)?;
    if &header[..3] != b"ID3" {
        return None;
    }
    let version = header[3];
    let size = syncsafe(&header[6..10])?;
    let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
    let total = 10usize.checked_add(size)?.checked_add(footer)?;
    let mut frames = data.get(10..10 + size)?;
    let mut timestamp = None;
    while frames.len() >= 10 {
        let length = if version >= 4 {
            syncsafe(&frames[4..8])?
        } else {
            u32::from_be_bytes(frames[4..8].try_into().ok()?) as usize
        };
        let body = frames.get(10..10usize.checked_add(length)?)?;
        if &frames[..4] == b"PRIV"
            && let Some(value) = body.strip_prefix(TIMESTAMP_OWNER)
            && let Ok(bytes) = <[u8; 8]>::try_from(value)
        {
            timestamp = i64::try_from(u64::from_be_bytes(bytes) & 0x1_FFFF_FFFF).ok();
        }
        frames = frames.get(10 + length..)?;
        // Padding after the last frame is zero.
        if frames.first() == Some(&0) {
            break;
        }
    }
    Some((total, timestamp))
}

fn syncsafe(bytes: &[u8]) -> Option<usize> {
    bytes.iter().try_fold(0usize, |acc, b| {
        (b & 0x80 == 0).then(|| (acc << 7) | usize::from(*b))
    })
}

/// Demuxes a packed audio segment. `clock` carries the unwrapped 90 kHz time between segments.
pub fn demux_packed(data: &[u8], clock: &mut Option<i64>) -> Result<SegmentMedia, StreamError> {
    let mut rest = data;
    let mut timestamp = None;
    while let Some((length, found)) = id3_tag(rest) {
        timestamp = found.or(timestamp);
        rest = rest
            .get(length..)
            .ok_or(StreamError::Media("truncated ID3 tag"))?;
    }
    let pts = timestamp.map(|t| super::ts::unwrap_timestamp(clock, t));
    let mut out = SegmentMedia::default();
    let mut writer = AdtsWriter::new();
    writer.push(rest, pts, &mut out.data)?;
    out.audio = writer.finish();
    if out.audio.is_none() {
        return Err(StreamError::Media("audio segment without frames"));
    }
    Ok(out)
}

/// An `ADTS` frame around `payload` (`48 kHz` stereo `AAC-LC`), for tests.
#[cfg(test)]
pub(crate) fn test_frame(payload: &[u8]) -> Vec<u8> {
    let length = payload.len() + 7;
    let mut out = vec![0xFF, 0xF1, 0x4C, 0x80, 0, 0x1F, 0xFC];
    out[3] |= u8::try_from((length >> 11) & 0x3).unwrap_or(0);
    out[4] = u8::try_from((length >> 3) & 0xFF).unwrap_or(0);
    out[5] |= u8::try_from((length & 0x7) << 5).unwrap_or(0);
    out.extend_from_slice(payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id3(timestamp: u64) -> Vec<u8> {
        let mut body = TIMESTAMP_OWNER.to_vec();
        body.extend(timestamp.to_be_bytes());
        let mut frame = b"PRIV".to_vec();
        frame.extend([0, 0, 0, u8::try_from(body.len()).unwrap_or(0), 0, 0]);
        frame.extend(body);
        let mut tag = b"ID3\x04\0\0\0\0\0".to_vec();
        tag.push(u8::try_from(frame.len()).unwrap_or(0));
        tag.extend(frame);
        tag
    }

    #[test]
    fn packed_audio_uses_the_id3_timestamp_without_jitter() {
        let mut clock = None;
        let mut first = id3(900_000);
        first.extend(test_frame(&[1, 2, 3]));
        first.extend(test_frame(&[4]));
        let media = demux_packed(&first, &mut clock).unwrap_or_else(|e| unreachable!("{e}"));
        let audio = media.audio.as_ref().unwrap_or_else(|| unreachable!());
        assert_eq!(audio.timescale, 48_000);
        let times: Vec<i64> = audio.frames.iter().map(|f| f.time).collect();
        assert_eq!(times, [480_000, 481_024]);
        assert_eq!(media.sample(&audio.frames[0]), Some(&[1u8, 2, 3][..]));
    }

    #[test]
    fn truncated_and_foreign_data_are_refused() {
        let frame = test_frame(&[1, 2, 3]);
        for bad in [&frame[..5], &frame[..9], b"not audio at all", &[][..]] {
            assert!(demux_packed(bad, &mut None).is_err(), "{bad:?}");
        }
        assert_eq!(id3_tag(b"ID3\x04\0\0\xFF\xFF\xFF\xFF"), None);
    }
}
