//! Fragmented MP4 (`CMAF`) input through `shiguredo_mp4`, behind [`guard`].

use shiguredo_mp4::bitstream::h264::parse_sps;
use shiguredo_mp4::boxes::SampleEntry;
use shiguredo_mp4::demux::Fmp4SegmentDemuxer;
use shiguredo_mp4::{TrackKind, Uint};

use super::es::{Elementary, Frame, SegmentMedia};
use super::guard::{self, InitTrack};
use super::{StreamError, limits};

/// Reads the segments that share one init section.
pub struct Reader {
    demuxer: Fmp4SegmentDemuxer,
    tracks: Vec<InitTrack>,
    media_ids: Vec<u32>,
}

impl Reader {
    pub fn new(init: &[u8]) -> Result<Self, StreamError> {
        let tracks = guard::check_init(init)?;
        let media_ids = tracks
            .iter()
            .filter(|t| t.media)
            .map(|t| t.track_id)
            .collect();
        let mut demuxer = Fmp4SegmentDemuxer::new();
        demuxer
            .handle_init_segment(init)
            .map_err(|_| StreamError::Media("unreadable init section"))?;
        Ok(Self {
            demuxer,
            tracks,
            media_ids,
        })
    }

    /// Demultiplexes one media segment; the samples keep pointing into it.
    pub fn demux(&mut self, mut segment: Vec<u8>) -> Result<SegmentMedia, StreamError> {
        let fragments = guard::split_segment(&segment)?;
        let mut video = Elementary::default();
        let mut audio = Elementary::default();
        // The first track of each kind is kept.
        let (mut video_id, mut audio_id) = (None, None);
        for range in fragments.ranges {
            let base = range.start;
            let fragment = segment
                .get_mut(range)
                .ok_or(StreamError::Media("fragment outside the segment"))?;
            if !guard::keep_tracks(fragment, &self.media_ids)? {
                continue;
            }
            let samples = self
                .demuxer
                .handle_media_segment(fragment)
                .map_err(|_| StreamError::Media("unreadable media fragment"))?;
            for sample in samples {
                let id = sample.track.track_id;
                let (track, chosen) = match sample.track.kind {
                    TrackKind::Video => (&mut video, &mut video_id),
                    TrackKind::Audio => (&mut audio, &mut audio_id),
                    TrackKind::Subtitle => continue,
                };
                if *chosen.get_or_insert(id) != id {
                    continue;
                }
                track.timescale = sample.track.timescale.get();
                if let Some(entry) = sample.sample_entry {
                    accept_entry(entry)?;
                    let entry = complete_entry(entry);
                    if track.entry.as_ref().is_some_and(|known| *known != entry) {
                        return Err(StreamError::Unsupported(
                            "codec configuration changes inside the stream".to_owned(),
                        ));
                    }
                    track.entry = Some(entry);
                }
                let shift = self
                    .tracks
                    .iter()
                    .find(|e| e.track_id == id)
                    .map_or(0, |e| e.shift_us);
                let time = i128::from(sample.timestamp)
                    - i128::from(shift) * i128::from(track.timescale) / 1_000_000;
                let data_offset = usize::try_from(sample.data_offset)
                    .ok()
                    .and_then(|o| o.checked_add(base))
                    .filter(|o| {
                        o.checked_add(sample.data_size)
                            .is_some_and(|end| end <= segment.len())
                    })
                    .ok_or(StreamError::Media("sample data outside the segment"))?;
                track.frames.push(Frame {
                    time: i64::try_from(time)
                        .map_err(|_| StreamError::Media("timestamp out of range"))?,
                    duration: Some(sample.duration),
                    cts: i32::try_from(sample.composition_time_offset.unwrap_or(0))
                        .map_err(|_| StreamError::Media("composition offset out of range"))?,
                    keyframe: sample.keyframe,
                    offset: u32::try_from(data_offset)
                        .map_err(|_| StreamError::Limit("segment larger than 256 MiB"))?,
                    size: u32::try_from(sample.data_size)
                        .map_err(|_| StreamError::Limit("segment larger than 256 MiB"))?,
                });
                if (video.frames.len() + audio.frames.len()) as u64
                    > limits::MAX_SAMPLES_PER_SEGMENT
                {
                    return Err(StreamError::Limit("more than 65,536 samples in a segment"));
                }
            }
        }
        let keep = |e: Elementary| (!e.frames.is_empty()).then_some(e);
        let media = SegmentMedia {
            video: keep(video),
            audio: keep(audio),
            data: segment,
        };
        if media.video.is_none() && media.audio.is_none() {
            return Err(StreamError::Media("segment without audio or video samples"));
        }
        Ok(media)
    }
}

/// Packagers often leave the High-profile fields out of `avcC`; writing it needs them.
fn complete_entry(entry: &SampleEntry) -> SampleEntry {
    let mut entry = entry.clone();
    if let SampleEntry::Avc1(avc1) = &mut entry {
        let config = &mut avc1.avcc_box;
        if !matches!(config.avc_profile_indication, 66 | 77 | 88) {
            let sps = config.sps_list.first().and_then(|s| parse_sps(s).ok());
            // 4:2:0 at 8 bits is what the specification infers when a field is absent.
            let (chroma, luma, depth) = sps.map_or((1, 0, 0), |s| {
                (
                    s.chroma_format_idc,
                    s.bit_depth_luma_minus8,
                    s.bit_depth_chroma_minus8,
                )
            });
            config.chroma_format.get_or_insert(Uint::new(chroma));
            config.bit_depth_luma_minus8.get_or_insert(Uint::new(luma));
            config
                .bit_depth_chroma_minus8
                .get_or_insert(Uint::new(depth));
        }
    }
    entry
}

/// Only codecs a browser can play from MP4. Encrypted and unknown entries arrive as `Unknown`.
fn accept_entry(entry: &SampleEntry) -> Result<(), StreamError> {
    match entry {
        SampleEntry::Avc1(_)
        | SampleEntry::Hev1(_)
        | SampleEntry::Hvc1(_)
        | SampleEntry::Vp08(_)
        | SampleEntry::Vp09(_)
        | SampleEntry::Av01(_)
        | SampleEntry::Opus(_)
        | SampleEntry::Mp4a(_)
        | SampleEntry::Flac(_) => Ok(()),
        _ => Err(StreamError::Unsupported(
            "a codec that cannot be copied into MP4".to_owned(),
        )),
    }
}
