use proptest::prelude::*;

use super::*;
use crate::stream::adts::test_frame;

/// Splits `payload` into packets of `pid`, padding the last one with an adaptation field.
fn packets(pid: u16, payload: &[u8], out: &mut Vec<u8>) {
    for (i, chunk) in payload.chunks(184).enumerate() {
        let mut packet = vec![SYNC, 0, 0, 0];
        packet[1..3].copy_from_slice(&pid.to_be_bytes());
        if i == 0 {
            packet[1] |= 0x40;
        }
        let counter = u8::try_from(i % 16).unwrap_or(0);
        if chunk.len() == 184 {
            packet[3] = 0x10 | counter;
        } else {
            packet[3] = 0x30 | counter;
            let stuffing = 183 - chunk.len();
            packet.push(u8::try_from(stuffing).unwrap_or(0));
            if stuffing > 0 {
                packet.push(0);
                packet.resize(packet.len() + stuffing - 1, 0xFF);
            }
        }
        packet.extend_from_slice(chunk);
        out.extend(packet);
    }
}

fn table(table_id: u8, body: &[u8]) -> Vec<u8> {
    let length = body.len() + 5 + 4;
    let mut out = vec![
        0,
        table_id,
        0xB0,
        u8::try_from(length).unwrap_or(0),
        0,
        1,
        0xC1,
        0,
        0,
    ];
    out.extend_from_slice(body);
    out.extend([0; 4]);
    out
}

fn stamp(prefix: u8, value: i64) -> [u8; 5] {
    let v = u64::try_from(value.rem_euclid(1 << 33)).unwrap_or(0);
    let byte = |shift: u32, mask: u64| u8::try_from((v >> shift) & mask).unwrap_or(0);
    [
        prefix << 4 | byte(30, 7) << 1 | 1,
        byte(22, 0xFF),
        byte(15, 0x7F) << 1 | 1,
        byte(7, 0xFF),
        byte(0, 0x7F) << 1 | 1,
    ]
}

fn pes(pts: i64, dts: i64, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0, 0, 1, 0xE0, 0, 0, 0x80, 0xC0, 10];
    out.extend(stamp(3, pts));
    out.extend(stamp(1, dts));
    out.extend_from_slice(data);
    out
}

/// A tiny but real SPS / PPS pair (`Constrained Baseline`, 16x16).
pub(crate) const SPS: &[u8] = &[
    0x67, 0x42, 0xC0, 0x0A, 0xDD, 0xEC, 0x04, 0x40, 0x00, 0x00, 0x03, 0x00, 0x40, 0x00, 0x00, 0x0F,
    0x03, 0xC4, 0x89, 0xE0,
];
pub(crate) const PPS: &[u8] = &[0x68, 0xCE, 0x0F, 0xC8];

fn annexb(nals: &[&[u8]]) -> Vec<u8> {
    nals.iter()
        .flat_map(|n| [0u8, 0, 0, 1].into_iter().chain(n.iter().copied()))
        .collect()
}

/// PAT, PMT (with an unknown stream type), video with `frames` pictures and two audio frames.
pub(crate) fn sample_stream(first_dts: i64, frames: usize) -> Vec<u8> {
    let mut out = Vec::new();
    packets(0, &table(0, &[0, 1, 0xE1, 0x00]), &mut out);
    let pmt = [
        0xE1, 0x01, 0xF0, 0x00, // PCR PID, no descriptors
        0x1B, 0xE1, 0x01, 0xF0, 0x00, // H.264
        0x86, 0xE1, 0x03, 0xF0, 0x00, // SCTE-35, ignored
        0x0F, 0xE1, 0x02, 0xF0, 0x00, // AAC
    ];
    packets(0x100, &table(2, &pmt), &mut out);

    // One elementary stream, cut into packets that do not line up with pictures.
    let mut stream = annexb(&[&[0x09, 0xF0], SPS, PPS, &[0x65, 0x88, 1, 2, 3, 4]]);
    let mut starts = vec![0];
    for i in 1..frames {
        starts.push(stream.len());
        let body: Vec<u8> = [0x41, 0x9A]
            .into_iter()
            .chain(std::iter::repeat_n(
                u8::try_from(i % 200 + 2).unwrap_or(2),
                300,
            ))
            .collect();
        stream.extend(annexb(&[&[0x09, 0xF0], &body]));
    }
    // Each packet starts 40 bytes before a picture and ends 40 bytes before the next one.
    let mut cuts = vec![0];
    cuts.extend(starts.iter().skip(1).map(|s| s - 40.min(*s)));
    cuts.push(stream.len());
    for (i, window) in cuts.windows(2).enumerate() {
        let dts = first_dts + 3000 * i64::try_from(i).unwrap_or(0);
        packets(
            0x101,
            &pes(dts + 6000, dts, &stream[window[0]..window[1]]),
            &mut out,
        );
    }
    let mut audio = test_frame(&[9, 9]);
    audio.extend(test_frame(&[8]));
    packets(
        0x102,
        &pes(first_dts + 6000, first_dts + 6000, &audio),
        &mut out,
    );
    out
}

#[test]
fn pictures_are_rebuilt_when_packets_do_not_align_with_them() {
    let data = sample_stream(90_000, 10);
    let mut state = TsState::default();
    let media = demux(&data, &mut state).unwrap_or_else(|e| unreachable!("{e}"));
    let video = media.video.as_ref().unwrap_or_else(|| unreachable!());
    assert_eq!(video.frames.len(), 10);
    assert!(video.entry.is_some());
    assert!(video.frames[0].keyframe && !video.frames[1].keyframe);
    let times: Vec<i64> = video.frames.iter().map(|f| f.time).collect();
    let expected: Vec<i64> = (0..10).map(|i| 90_000 + 3000 * i).collect();
    assert_eq!(times, expected);
    assert!(video.frames.iter().all(|f| f.cts == 6000));
    // Each sample holds exactly its own picture.
    assert_eq!(
        media.sample(&video.frames[1]).map(|s| (s.len(), s[4])),
        Some((306, 0x41))
    );
    let audio = media.audio.as_ref().unwrap_or_else(|| unreachable!());
    assert_eq!(audio.frames.len(), 2);
    assert_eq!(audio.timescale, 48_000);
    assert_eq!(audio.frames[0].time, (96_000 * 48_000 + 45_000) / 90_000);
}

#[test]
fn timestamps_wrap_past_2_33_without_jumping() {
    let first = (1i64 << 33) - 9000;
    let mut state = TsState::default();
    let media = demux(&sample_stream(first, 8), &mut state).unwrap_or_else(|e| unreachable!("{e}"));
    let video = media.video.unwrap_or_default();
    let times: Vec<i64> = video.frames.iter().map(|f| f.time - first).collect();
    assert_eq!(times, (0..8).map(|i| 3000 * i).collect::<Vec<i64>>());

    // The next segment continues on the same unwrapped timeline.
    let next = demux(&sample_stream(first + 8 * 3000, 2), &mut state)
        .unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(
        next.video.and_then(|v| v.frames.first().map(|f| f.time)),
        Some(first + 8 * 3000)
    );
}

#[test]
fn an_audio_frame_split_between_segments_is_not_lost() {
    let mut frame = test_frame(&[5; 20]);
    let second = frame.split_off(9);
    let segment = |audio: &[u8], pts: i64| {
        let mut out = Vec::new();
        packets(0, &table(0, &[0, 1, 0xE1, 0x00]), &mut out);
        packets(
            0x100,
            &table(2, &[0xE1, 2, 0xF0, 0, 0x0F, 0xE1, 0x02, 0xF0, 0]),
            &mut out,
        );
        packets(0x102, &pes(pts, pts, audio), &mut out);
        out
    };
    let mut head = test_frame(&[1]);
    head.extend(&frame);
    let mut tail = second;
    tail.extend(test_frame(&[2]));
    let mut state = TsState::default();
    let first = demux(&segment(&head, 0), &mut state).unwrap_or_else(|e| unreachable!("{e}"));
    let rest = demux(&segment(&tail, 3840), &mut state).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(first.audio.map(|a| a.frames.len()), Some(1));
    assert_eq!(rest.audio.map(|a| a.frames.len()), Some(2));
}

#[test]
fn malformed_streams_are_typed_errors() {
    let good = sample_stream(0, 3);
    let mut lost_sync = good.clone();
    lost_sync[PACKET] = 0;
    let no_tables = good[2 * PACKET..].to_vec();
    let mut scrambled = good.clone();
    scrambled[3] |= 0x80;
    for bad in [&good[..good.len() - 1], &lost_sync, &no_tables, &[][..]] {
        assert!(matches!(
            demux(bad, &mut TsState::default()),
            Err(StreamError::Media(_))
        ));
    }
    assert!(matches!(
        demux(&scrambled, &mut TsState::default()),
        Err(StreamError::Drm(_))
    ));
}

#[test]
fn sample_aes_and_unsupported_codecs_are_refused() {
    let program = |kind: u8| {
        let mut out = Vec::new();
        packets(0, &table(0, &[0, 1, 0xE1, 0x00]), &mut out);
        packets(
            0x100,
            &table(2, &[0xE1, 1, 0xF0, 0, kind, 0xE1, 0x01, 0xF0, 0]),
            &mut out,
        );
        out
    };
    assert!(matches!(
        demux(&program(0xDB), &mut TsState::default()),
        Err(StreamError::Drm(_))
    ));
    for kind in [0x02, 0x03, 0x81] {
        assert!(matches!(
            demux(&program(kind), &mut TsState::default()),
            Err(StreamError::Unsupported(_))
        ));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Corrupting a valid stream never panics.
    #[test]
    fn mutated_streams_never_panic(edits in proptest::collection::vec((any::<usize>(), any::<u8>()), 1..12)) {
        let mut data = sample_stream(1000, 4);
        let len = data.len();
        for (at, value) in edits {
            data[at % len] = value;
        }
        let mut state = TsState::default();
        if let Ok(media) = demux(&data, &mut state) {
            for track in media.video.iter().chain(&media.audio) {
                for frame in &track.frames {
                    prop_assert!(media.sample(frame).is_some());
                }
            }
        }
    }
}
