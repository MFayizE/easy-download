use std::num::NonZeroU32;

use shiguredo_mp4::Uint;
use shiguredo_mp4::bitstream::h264::{H264SampleEntryConfig, LengthSize, build_avc1_box};
use shiguredo_mp4::demux::{Input, Mp4FileDemuxer};
use shiguredo_mp4::mux::Fmp4SegmentMuxer;

use super::*;
use crate::stream::adts::{demux_packed, test_frame};
use crate::stream::ts::tests::{PPS, SPS, sample_stream};

struct Files {
    dir: tempfile::TempDir,
    count: usize,
}

impl Files {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}")),
            count: 0,
        }
    }

    fn add(&mut self, data: &[u8]) -> PathBuf {
        self.count += 1;
        let path = self.dir.path().join(format!("{}.seg", self.count));
        std::fs::write(&path, data).unwrap_or_else(|e| unreachable!("{e}"));
        path
    }

    fn segment(&mut self, data: &[u8]) -> SegmentInput {
        SegmentInput {
            path: self.add(data),
            init: None,
            discontinuity: false,
        }
    }
}

fn track(role: Role, segments: Vec<SegmentInput>) -> TrackInput {
    TrackInput {
        role,
        time_offset_us: 0,
        segments,
    }
}

fn assemble(inputs: &[TrackInput]) -> Result<(Layout, Vec<u8>), StreamError> {
    let cancel = CancellationToken::new();
    let layout = plan_layout(inputs, &cancel)?;
    let mut out = Vec::new();
    let mut seen = Vec::new();
    let written = write_layout(
        inputs,
        &layout,
        &mut out,
        &mut |done, total| seen.push((done, total)),
        &cancel,
    )?;
    assert_eq!(written, out.len() as u64);
    assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0));
    assert_eq!(
        seen.last().copied(),
        Some((layout.media_bytes(), layout.media_bytes()))
    );
    Ok((layout, out))
}

pub(crate) struct Got {
    pub(crate) kind: TrackKind,
    pub(crate) timescale: u32,
    pub(crate) time: u64,
    pub(crate) duration: u32,
    pub(crate) data: Vec<u8>,
}

/// Reads the output back with the demuxer of the MP4 crate.
pub(crate) fn read_back(file: &[u8]) -> Vec<Got> {
    let mut demuxer = Mp4FileDemuxer::new();
    while let Some(wanted) = demuxer.required_input() {
        let start = usize::try_from(wanted.position)
            .unwrap_or(0)
            .min(file.len());
        let end = wanted
            .size
            .map_or(file.len(), |s| start.saturating_add(s).min(file.len()));
        demuxer.handle_input(Input {
            position: wanted.position,
            data: &file[start..end],
        });
    }
    let mut out = Vec::new();
    while let Some(sample) = demuxer
        .next_sample()
        .unwrap_or_else(|e| unreachable!("{e}"))
    {
        let start = usize::try_from(sample.data_offset).unwrap_or(0);
        out.push(Got {
            kind: sample.track.kind,
            timescale: sample.track.timescale.get(),
            time: sample.timestamp,
            duration: sample.duration,
            data: file[start..start + sample.data_size].to_vec(),
        });
    }
    out
}

fn of(samples: &[Got], kind: TrackKind) -> Vec<&Got> {
    samples.iter().filter(|s| s.kind == kind).collect()
}

fn top_level(file: &[u8]) -> Vec<[u8; 4]> {
    let mut kinds = Vec::new();
    let mut at = 0;
    while let Some(header) = file.get(at..at + 8) {
        let size = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        kinds.push([header[4], header[5], header[6], header[7]]);
        if size < 8 {
            break;
        }
        at += size;
    }
    kinds
}

fn id3(timestamp: i64) -> Vec<u8> {
    let mut body = b"com.apple.streaming.transportStreamTimestamp\0".to_vec();
    body.extend(u64::try_from(timestamp).unwrap_or(0).to_be_bytes());
    let mut frame = b"PRIV".to_vec();
    let length = u8::try_from(body.len()).unwrap_or(0);
    frame.extend([0, 0, 0, length, 0, 0]);
    frame.extend(body);
    let mut out = b"ID3\x04\x00\x00".to_vec();
    out.extend([0, 0, 0, u8::try_from(frame.len()).unwrap_or(0)]);
    out.extend(frame);
    out
}

pub(crate) fn packed_audio(timestamp: i64, frames: u8) -> Vec<u8> {
    let mut out = id3(timestamp);
    for i in 0..frames {
        out.extend(test_frame(&[i; 6]));
    }
    out
}

#[test]
fn transport_stream_segments_become_one_faststart_file() {
    let mut files = Files::new();
    let inputs = [track(
        Role::Muxed,
        vec![
            files.segment(&sample_stream(90_000, 10)),
            files.segment(&sample_stream(120_000, 10)),
        ],
    )];
    let (layout, out) = assemble(&inputs).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!((layout.samples(true), layout.samples(false)), (20, 4));

    let boxes = top_level(&out);
    let position = |kind: &[u8; 4]| boxes.iter().position(|b| b == kind);
    assert!(position(b"moov") < position(b"mdat"), "{boxes:?}");

    let samples = read_back(&out);
    let video = of(&samples, TrackKind::Video);
    assert_eq!(video.len(), 20);
    assert!(
        video
            .iter()
            .all(|s| s.timescale == 90_000 && s.duration == 3000)
    );
    assert_eq!(
        video.iter().map(|s| s.time).collect::<Vec<_>>(),
        (0..20).map(|i| 3000 * i).collect::<Vec<u64>>()
    );
    // The audio starts 66.7 ms after the video's first decode time and keeps that distance.
    let audio = of(&samples, TrackKind::Audio);
    assert_eq!(
        audio.iter().map(|s| s.time).collect::<Vec<_>>(),
        [0, 4224, 19_200, 20_224]
    );
    assert_eq!(audio[0].data, [9, 9]);
    assert_eq!(audio[3].data, [8]);

    // The same input gives the same bytes, so a repeated assembly has the same hash.
    assert_eq!(assemble(&inputs).ok().map(|(_, again)| again), Some(out));
}

#[test]
fn a_discontinuity_continues_the_timeline() {
    let mut files = Files::new();
    let first = files.segment(&sample_stream(90_000, 10));
    let mut second = files.segment(&sample_stream(90_000, 10));
    second.discontinuity = true;
    let (_, out) = assemble(&[track(Role::Muxed, vec![first, second])])
        .unwrap_or_else(|e| unreachable!("{e}"));
    let samples = read_back(&out);
    assert_eq!(
        of(&samples, TrackKind::Video)
            .iter()
            .map(|s| s.time)
            .collect::<Vec<_>>(),
        (0..20).map(|i| 3000 * i).collect::<Vec<u64>>()
    );
    // 333.3 ms of the first group plus the same 66.7 ms offset.
    assert_eq!(of(&samples, TrackKind::Audio)[2].time, 19_200);
}

#[test]
fn a_separate_audio_rendition_is_aligned_across_the_timestamp_wrap() {
    let mut files = Files::new();
    let video = files.segment(&sample_stream((1 << 33) - 9000, 10));
    let audio = files.segment(&packed_audio(3000, 8));
    let (layout, out) = assemble(&[
        track(Role::VideoOnly, vec![video]),
        track(Role::AudioOnly, vec![audio]),
    ])
    .unwrap_or_else(|e| unreachable!("{e}"));
    // The audio inside the video rendition is not copied.
    assert_eq!((layout.samples(true), layout.samples(false)), (10, 8));
    let samples = read_back(&out);
    let audio = of(&samples, TrackKind::Audio);
    // 12,000 ticks of 90 kHz after the video starts, which is 6,400 at 48 kHz.
    assert_eq!(audio[1].time, 6400 + 1024);
    assert_eq!(audio[0].data, [0; 6]);
    assert!(
        of(&samples, TrackKind::Video)
            .iter()
            .all(|s| s.duration == 3000)
    );
}

fn u32_at(data: &[u8], at: usize) -> usize {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize
}

fn fragmented_entry() -> SampleEntry {
    SampleEntry::Avc1(
        build_avc1_box(
            &[SPS.to_vec()],
            &[PPS.to_vec()],
            &H264SampleEntryConfig {
                length_size: LengthSize::FourBytes,
            },
        )
        .unwrap_or_else(|e| unreachable!("{e}")),
    )
}

/// Fragmented MP4 built by the MP4 crate: an init section and `count` media segments.
pub(crate) fn fragmented(count: u8) -> (Vec<u8>, Vec<Vec<u8>>) {
    let entry = fragmented_entry();
    let mut muxer = Fmp4SegmentMuxer::new().unwrap_or_else(|e| unreachable!("{e}"));
    let segments = (0..count)
        .map(|segment| {
            let payloads: Vec<Vec<u8>> = (0..3u8)
                .map(|i| vec![0, 0, 0, 2, 0x41, segment * 3 + i])
                .collect();
            let samples: Vec<Sample> = payloads
                .iter()
                .enumerate()
                .map(|(i, payload)| Sample {
                    track_kind: TrackKind::Video,
                    sample_entry: Some(entry.clone()),
                    keyframe: i == 0,
                    timescale: NonZeroU32::MIN.saturating_add(29_999),
                    duration: 1000,
                    composition_time_offset: Some(0),
                    data_offset: 6 * i as u64,
                    data_size: payload.len(),
                })
                .collect();
            let mut bytes = muxer
                .create_media_segment_metadata(&samples)
                .unwrap_or_else(|e| unreachable!("{e}"));
            bytes.extend(payloads.concat());
            bytes
        })
        .collect();
    let init = muxer
        .init_segment_bytes()
        .unwrap_or_else(|e| unreachable!("{e}"));
    (init, segments)
}

#[test]
fn fragmented_mp4_segments_are_copied_unchanged() {
    let mut files = Files::new();
    let (init, segments) = fragmented(3);
    let init = files.add(&init);
    let segments = segments
        .iter()
        .map(|data| SegmentInput {
            init: Some(init.clone()),
            ..files.segment(data)
        })
        .collect();
    let (_, out) =
        assemble(&[track(Role::Muxed, segments)]).unwrap_or_else(|e| unreachable!("{e}"));
    let samples = read_back(&out);
    assert_eq!(samples.len(), 9);
    for (i, sample) in samples.iter().enumerate() {
        assert_eq!(sample.data.last().copied(), u8::try_from(i).ok());
        assert_eq!((sample.time, sample.duration), (1000 * i as u64, 1000));
    }
}

/// A High-profile `avcC` without its trailing fields, as many packagers write it, and a
/// closed-caption track whose fragments the MP4 library does not know.
#[test]
fn packager_quirks_are_handled() {
    let video = match fragmented_entry() {
        SampleEntry::Avc1(mut avc1) => {
            avc1.avcc_box.avc_profile_indication = 100;
            avc1.avcc_box.chroma_format = Some(Uint::new(1));
            avc1.avcc_box.bit_depth_luma_minus8 = Some(Uint::new(0));
            avc1.avcc_box.bit_depth_chroma_minus8 = Some(Uint::new(0));
            SampleEntry::Avc1(avc1)
        }
        other => other,
    };
    let captions = demux_packed(&test_frame(&[0]), &mut None)
        .ok()
        .and_then(|m| m.audio?.entry)
        .unwrap_or_else(|| unreachable!());
    let mut muxer = Fmp4SegmentMuxer::new().unwrap_or_else(|e| unreachable!("{e}"));
    let sample = |track_kind, entry: &SampleEntry, data_offset| Sample {
        track_kind,
        sample_entry: Some(entry.clone()),
        keyframe: true,
        timescale: NonZeroU32::MIN.saturating_add(999),
        duration: 40,
        composition_time_offset: None,
        data_offset,
        data_size: 4,
    };
    let mut segment = muxer
        .create_media_segment_metadata(&[
            sample(TrackKind::Audio, &captions, 0),
            sample(TrackKind::Video, &video, 4),
        ])
        .unwrap_or_else(|e| unreachable!("{e}"));
    segment.extend([9, 9, 9, 9, 1, 2, 3, 4]);
    let mut init = muxer
        .init_segment_bytes()
        .unwrap_or_else(|e| unreachable!("{e}"));
    // Turn the audio track into captions, and cut the High-profile fields off `avcC`.
    let at = |data: &[u8], kind: &[u8]| {
        data.windows(4)
            .position(|w| w == kind)
            .unwrap_or_else(|| unreachable!())
    };
    let handler = at(&init, b"soun");
    init[handler..handler + 4].copy_from_slice(b"clcp");
    let config = at(&init, b"avcC") - 4;
    let size = u32_at(&init, config);
    init.drain(config + size - 4..config + size);
    for parent in [
        b"avcC", b"avc1", b"stsd", b"stbl", b"minf", b"mdia", b"trak", b"moov",
    ] {
        // The video track is written last, so take the last box of each kind.
        let start = init
            .windows(4)
            .rposition(|w| w == parent)
            .unwrap_or_else(|| unreachable!())
            - 4;
        let shorter = u32::try_from(u32_at(&init, start) - 4).unwrap_or(0);
        init[start..start + 4].copy_from_slice(&shorter.to_be_bytes());
    }

    let mut files = Files::new();
    let input = SegmentInput {
        init: Some(files.add(&init)),
        ..files.segment(&segment)
    };
    let (_, out) =
        assemble(&[track(Role::Muxed, vec![input])]).unwrap_or_else(|e| unreachable!("{e}"));
    let samples = read_back(&out);
    assert_eq!(samples.len(), 1);
    assert_eq!(
        (samples[0].kind, samples[0].data.as_slice()),
        (TrackKind::Video, &[1, 2, 3, 4][..])
    );
}

#[test]
fn unusable_inputs_are_typed_errors() {
    let mut files = Files::new();
    let cancel = CancellationToken::new();
    let video = files.segment(&sample_stream(0, 3));

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        plan_layout(&[track(Role::Muxed, vec![video.clone()])], &cancelled),
        Err(StreamError::Cancelled)
    ));

    // A fragment without its init section.
    let fragment = files.segment(&fragmented(1).1[0]);
    assert!(matches!(
        plan_layout(&[track(Role::Muxed, vec![fragment])], &cancel),
        Err(StreamError::Unsupported(_))
    ));

    // An audio rendition that holds only video.
    let (init, segments) = fragmented(1);
    let silent = SegmentInput {
        init: Some(files.add(&init)),
        ..files.segment(&segments[0])
    };
    assert!(matches!(
        plan_layout(
            &[
                track(Role::VideoOnly, vec![video.clone()]),
                track(Role::AudioOnly, vec![silent.clone()]),
            ],
            &cancel
        ),
        Err(StreamError::Unsupported(_))
    ));

    // Two different codec configurations in one track.
    assert!(matches!(
        plan_layout(&[track(Role::Muxed, vec![video, silent])], &cancel),
        Err(StreamError::Unsupported(_))
    ));
}
