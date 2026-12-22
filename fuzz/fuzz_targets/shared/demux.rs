//! Body of `fuzz_mp4_fmp4_demux`, also replayed over the seeds by an ordinary test
//! (`crates/dm-protocols/tests/stream_fuzz_replay.rs`).
//!
//! The first byte picks the input kind. No segment may panic a demuxer, make it keep more samples
//! than the limit, or hand out a sample outside the segment. Run with `-rss_limit_mb=512`: the
//! 112-byte sample-count case needs 1.5 GiB when the guard in front of the MP4 library is gone.

use dm_protocols::stream::es::{self, SegmentMedia, VideoCodec};
use dm_protocols::stream::plan::ByteRange;
use dm_protocols::stream::{adts, fmp4, guard, limits, ts};

/// A real init section, so that most inputs reach the MP4 library.
const INIT: &[u8] = include_bytes!("../../seeds/init.mp4");

fn check(media: &SegmentMedia) {
    for track in media.video.iter().chain(&media.audio) {
        assert!(track.frames.len() as u64 <= limits::MAX_SAMPLES_PER_SEGMENT);
        assert!(track.frames.iter().all(|f| media.sample(f).is_some()));
    }
}

fn segment(init: &[u8], data: &[u8]) {
    if let Ok(mut reader) = fmp4::Reader::new(init)
        && let Ok(media) = reader.demux(data.to_vec())
    {
        check(&media);
    }
}

pub fn run(data: &[u8]) {
    let Some((&kind, rest)) = data.split_first() else {
        return;
    };
    match kind % 6 {
        0 => segment(INIT, rest),
        1 => {
            // Both halves come from the input: init length, init section, media segment.
            if let Some((length, body)) = rest.split_first_chunk::<2>() {
                let at = usize::from(u16::from_le_bytes(*length)).min(body.len());
                let (init, media) = body.split_at(at);
                segment(init, media);
            }
        }
        2 => {
            // Twice with one state, as for two segments of a stream.
            let mut state = ts::TsState::default();
            for _ in 0..2 {
                if let Ok(media) = ts::demux(rest, &mut state) {
                    check(&media);
                }
            }
        }
        3 => {
            let mut clock = None;
            if let Ok(media) = adts::demux_packed(rest, &mut clock) {
                check(&media);
            }
        }
        4 => {
            let index = ByteRange::new(1000, rest.len().max(1) as u64);
            if let Ok(entries) = index.and_then(|r| guard::parse_sidx(rest, r)) {
                assert!(entries.len() <= limits::MAX_SEGMENTS_PER_TRACK);
            }
        }
        _ => {
            for codec in [VideoCodec::H264, VideoCodec::Hevc] {
                if let Ok(units) = es::access_units(codec, rest) {
                    let _ = es::video_entry(codec, &units);
                }
            }
        }
    }
}
