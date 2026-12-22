//! A 112-byte segment that declares 12,000,000 samples must be refused without the memory it asks
//! for (about 1.5 GB when it reaches the MP4 library). This test is alone in its binary, so the
//! process peak belongs to this one case.

mod common;

use std::num::NonZeroU32;

use common::peak_bytes;

use dm_protocols::stream::StreamError;
use dm_protocols::stream::fmp4::Reader;
use shiguredo_mp4::TrackKind;
use shiguredo_mp4::bitstream::h264::{H264SampleEntryConfig, LengthSize, build_avc1_box};
use shiguredo_mp4::boxes::SampleEntry;
use shiguredo_mp4::mux::{Fmp4SegmentMuxer, Sample};

#[allow(clippy::trivially_copy_pass_by_ref)] // so that callers can write `b"moof"`
fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(payload.len() + 8)
        .unwrap_or(u32::MAX)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

/// `tfhd` gives every sample a default duration and size, so the one `trun` can declare any
/// number of samples without a byte for each.
fn bomb() -> Vec<u8> {
    let tfhd = [0, 0x02, 0, 0x18, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0];
    let mut trun = vec![0, 0, 0, 0x01];
    trun.extend(12_000_000u32.to_be_bytes());
    trun.extend(104u32.to_be_bytes());
    let mut traf = boxed(b"tfhd", &tfhd);
    traf.extend(boxed(b"tfdt", &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    traf.extend(boxed(b"trun", &trun));
    let mut moof = boxed(b"mfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
    moof.extend(boxed(b"traf", &traf));
    let mut out = boxed(b"moof", &moof);
    out.extend(boxed(b"mdat", &[0; 8]));
    out
}

/// A valid init section with one video track whose id is 1.
fn init_section() -> Vec<u8> {
    let parameter_sets = (
        vec![0x67, 0x42, 0xC0, 0x0A, 0xDD, 0xEC, 0x04, 0x40],
        vec![0x68, 0xCE, 0x0F, 0xC8],
    );
    let entry = SampleEntry::Avc1(
        build_avc1_box(
            &[parameter_sets.0],
            &[parameter_sets.1],
            &H264SampleEntryConfig {
                length_size: LengthSize::FourBytes,
            },
        )
        .expect("sample entry"),
    );
    let mut muxer = Fmp4SegmentMuxer::new().expect("muxer");
    muxer
        .create_media_segment_metadata(&[Sample {
            track_kind: TrackKind::Video,
            sample_entry: Some(entry),
            keyframe: true,
            timescale: NonZeroU32::MIN.saturating_add(999),
            duration: 1,
            composition_time_offset: None,
            data_offset: 0,
            data_size: 1,
        }])
        .expect("segment");
    muxer.init_segment_bytes().expect("init section")
}

#[test]
fn the_sample_count_bomb_is_refused_within_16_mib() {
    let segment = bomb();
    assert_eq!(segment.len(), 112);
    let mut reader = Reader::new(&init_section()).expect("reader");

    let before = peak_bytes();
    let refused = matches!(reader.demux(segment), Err(StreamError::Limit(_)));
    let after = peak_bytes();
    assert!(refused);

    if cfg!(any(target_os = "linux", windows)) {
        let (before, after) = before.zip(after).expect("peak memory is readable");
        let growth = after.saturating_sub(before);
        println!("peak memory: {before} -> {after} bytes (+{growth})");
        assert!(
            growth < 16 * 1024 * 1024,
            "peak memory grew by {growth} bytes"
        );
    }
}
