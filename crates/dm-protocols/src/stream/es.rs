//! The per-segment sample representation every demuxer produces, and `H.264` / `HEVC` access
//! units rebuilt from an Annex B elementary stream.

use shiguredo_mp4::bitstream::h264::LengthSize;
use shiguredo_mp4::bitstream::h264::{H264SampleEntryConfig, build_avc1_box};
use shiguredo_mp4::bitstream::h265::{
    H265ConstantFrameRate, H265SampleEntryConfig, build_hev1_box,
};
use shiguredo_mp4::boxes::SampleEntry;

use super::{StreamError, limits};

/// One video frame or audio frame. `data` indexes [`SegmentMedia::data`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// Decode time in the track's timescale, unwrapped.
    pub time: i64,
    /// Declared duration, when the container has one.
    pub duration: Option<u32>,
    /// Presentation time minus decode time.
    pub cts: i32,
    pub keyframe: bool,
    pub offset: u32,
    pub size: u32,
}

/// The frames of one track in one segment.
#[derive(Debug, Clone, Default)]
pub struct Elementary {
    pub timescale: u32,
    /// Codec configuration, when this segment carries it.
    pub entry: Option<SampleEntry>,
    pub frames: Vec<Frame>,
}

/// Everything taken from one segment.
#[derive(Debug, Clone, Default)]
pub struct SegmentMedia {
    pub data: Vec<u8>,
    pub video: Option<Elementary>,
    pub audio: Option<Elementary>,
}

impl SegmentMedia {
    pub fn frames(&self) -> usize {
        self.video
            .iter()
            .chain(&self.audio)
            .map(|e| e.frames.len())
            .sum()
    }

    pub fn sample(&self, frame: &Frame) -> Option<&[u8]> {
        let start = frame.offset as usize;
        self.data
            .get(start..start.checked_add(frame.size as usize)?)
    }
}

/// Which video coding the elementary stream uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
}

/// What a NAL unit means for splitting the stream into access units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Nal {
    /// A slice; `first` is set on the first slice of a picture.
    Slice {
        first: bool,
        key: bool,
    },
    /// May only appear before the slices of a picture.
    Prefix,
    Delimiter,
    Sps,
    Pps,
    Vps,
    Other,
}

fn classify(codec: VideoCodec, nal: &[u8]) -> Nal {
    match codec {
        VideoCodec::H264 => {
            let kind = nal.first().map_or(0, |b| b & 0x1F);
            match kind {
                // `first_mb_in_slice` is Exp-Golomb coded: a leading 1 bit means zero.
                1..=5 => Nal::Slice {
                    first: nal.get(1).is_some_and(|b| b & 0x80 != 0),
                    key: kind == 5,
                },
                6 | 14..=18 => Nal::Prefix,
                7 => Nal::Sps,
                8 => Nal::Pps,
                9 => Nal::Delimiter,
                _ => Nal::Other,
            }
        }
        VideoCodec::Hevc => {
            let kind = nal.first().map_or(0, |b| (b >> 1) & 0x3F);
            match kind {
                // `first_slice_segment_in_pic_flag`; types 16..=23 are random access points.
                0..=31 => Nal::Slice {
                    first: nal.get(2).is_some_and(|b| b & 0x80 != 0),
                    key: (16..=23).contains(&kind),
                },
                32 => Nal::Vps,
                33 => Nal::Sps,
                34 => Nal::Pps,
                35 => Nal::Delimiter,
                39 => Nal::Prefix,
                _ => Nal::Other,
            }
        }
    }
}

/// `(start_code_position, nal_body)` for every NAL unit of an Annex B stream.
fn nal_units(stream: &[u8]) -> Vec<(usize, &[u8])> {
    let mut starts = Vec::new();
    let mut i = 0;
    while let Some(window) = stream.get(i..i + 3) {
        if window == [0, 0, 1] {
            starts.push(i);
            i += 3;
        } else {
            // Skips ahead as far as the third byte allows.
            i += if window[2] > 1 { 3 } else { 1 };
        }
    }
    starts
        .iter()
        .enumerate()
        .filter_map(|(n, &at)| {
            let end = starts.get(n + 1).copied().unwrap_or(stream.len());
            let mut body = stream.get(at + 3..end)?;
            // Zero bytes before the next start code belong to it, not to this unit.
            while let [rest @ .., 0] = body {
                body = rest;
            }
            let lead = usize::from(at > 0 && stream[at - 1] == 0);
            (!body.is_empty()).then_some((at - lead, body))
        })
        .collect()
}

/// One access unit: its NAL units and where it starts in the elementary stream.
#[derive(Debug)]
pub struct AccessUnit<'a> {
    pub start: usize,
    pub nals: Vec<&'a [u8]>,
    pub keyframe: bool,
}

/// Splits an elementary stream into access units (`H.264` 7.4.1.2.3, `HEVC` 7.4.2.4.4). This works
/// with and without access unit delimiters, and never assumes one packet holds one picture.
pub fn access_units(codec: VideoCodec, stream: &[u8]) -> Result<Vec<AccessUnit<'_>>, StreamError> {
    let mut units: Vec<AccessUnit<'_>> = Vec::new();
    let mut current: Option<AccessUnit<'_>> = None;
    let mut has_slice = false;
    for (start, body) in nal_units(stream) {
        let nal = classify(codec, body);
        let boundary = has_slice
            && match nal {
                Nal::Slice { first, .. } => first,
                Nal::Delimiter | Nal::Prefix | Nal::Sps | Nal::Pps | Nal::Vps => true,
                Nal::Other => false,
            };
        if boundary {
            units.extend(current.take());
            has_slice = false;
        }
        let unit = current.get_or_insert_with(|| AccessUnit {
            start,
            nals: Vec::new(),
            keyframe: false,
        });
        if let Nal::Slice { key, .. } = nal {
            has_slice = true;
            unit.keyframe |= key;
        }
        if nal != Nal::Delimiter {
            unit.nals.push(body);
        }
        if units.len() as u64 > limits::MAX_SAMPLES_PER_SEGMENT {
            return Err(StreamError::Limit("more than 65,536 samples in a segment"));
        }
    }
    if has_slice {
        units.extend(current);
    }
    Ok(units)
}

/// Appends `unit` to `out` with 4-byte length prefixes.
pub fn write_length_prefixed(unit: &AccessUnit<'_>, out: &mut Vec<u8>) -> Result<(), StreamError> {
    for nal in &unit.nals {
        let length =
            u32::try_from(nal.len()).map_err(|_| StreamError::Media("NAL unit too long"))?;
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(nal);
    }
    Ok(())
}

/// Builds the sample entry from the parameter sets of the first access unit that has them.
pub fn video_entry(
    codec: VideoCodec,
    units: &[AccessUnit<'_>],
) -> Result<Option<SampleEntry>, StreamError> {
    let Some(unit) = units
        .iter()
        .find(|u| u.nals.iter().any(|n| classify(codec, n) == Nal::Sps))
    else {
        return Ok(None);
    };
    let collect = |wanted: Nal| {
        let mut sets: Vec<Vec<u8>> = Vec::new();
        for nal in unit.nals.iter().filter(|n| classify(codec, n) == wanted) {
            if !sets.iter().any(|s| s == nal) && sets.len() < 16 {
                sets.push(nal.to_vec());
            }
        }
        sets
    };
    let invalid = |_| StreamError::Media("unreadable video parameter sets");
    let entry = match codec {
        VideoCodec::H264 => SampleEntry::Avc1(
            build_avc1_box(
                &collect(Nal::Sps),
                &collect(Nal::Pps),
                &H264SampleEntryConfig {
                    length_size: LengthSize::FourBytes,
                },
            )
            .map_err(invalid)?,
        ),
        VideoCodec::Hevc => SampleEntry::Hev1(
            build_hev1_box(
                &collect(Nal::Vps),
                &collect(Nal::Sps),
                &collect(Nal::Pps),
                &H265SampleEntryConfig {
                    length_size: LengthSize::FourBytes,
                    avg_frame_rate: H265SampleEntryConfig::AVG_FRAME_RATE_UNSPECIFIED,
                    constant_frame_rate: H265ConstantFrameRate::Unknown,
                },
            )
            .map_err(invalid)?,
        ),
    };
    Ok(Some(entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starts(codec: VideoCodec, stream: &[u8]) -> Vec<(usize, usize, bool)> {
        access_units(codec, stream)
            .unwrap_or_default()
            .iter()
            .map(|u| (u.start, u.nals.len(), u.keyframe))
            .collect()
    }

    #[test]
    fn delimiters_are_not_needed_to_find_pictures() {
        // SPS, PPS, IDR (two slices), then two non-IDR pictures without any delimiter.
        let stream = [
            0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 0x88, 0, 0, 1, 0x65, 0x04, 0, 0,
            0, 1, 0x41, 0x9a, 0, 0, 1, 0x41, 0x9b,
        ];
        assert_eq!(
            starts(VideoCodec::H264, &stream),
            [(0, 4, true), (21, 1, false), (27, 1, false)]
        );
    }

    #[test]
    fn delimiters_split_and_are_dropped_from_samples() {
        let stream = [
            0, 0, 1, 0x09, 0xf0, 0, 0, 1, 0x65, 0x88, 0, 0, 1, 0x09, 0xf0, 0, 0, 1, 0x41, 0x9a,
        ];
        assert_eq!(
            starts(VideoCodec::H264, &stream),
            [(0, 1, true), (10, 1, false)]
        );
    }

    #[test]
    fn hevc_random_access_points_are_keyframes() {
        // VPS, IDR_W_RADL (19), TRAIL_R (1), each first slice.
        let stream = [
            0, 0, 1, 0x40, 0x01, 0, 0, 1, 0x26, 0x01, 0x80, 0, 0, 1, 0x02, 0x01, 0x80,
        ];
        assert_eq!(
            starts(VideoCodec::Hevc, &stream),
            [(0, 2, true), (11, 1, false)]
        );
    }

    #[test]
    fn samples_are_length_prefixed() {
        let stream = [0, 0, 1, 0x65, 0x88, 0x11, 0, 0, 0];
        let units = access_units(VideoCodec::H264, &stream).unwrap_or_default();
        let mut out = Vec::new();
        assert!(write_length_prefixed(&units[0], &mut out).is_ok());
        assert_eq!(out, [0, 0, 0, 3, 0x65, 0x88, 0x11]);
        assert!(video_entry(VideoCodec::H264, &units).is_ok_and(|e| e.is_none()));
    }
}
