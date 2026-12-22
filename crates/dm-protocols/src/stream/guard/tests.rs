use proptest::prelude::*;

use super::*;

/// A box with a 32-bit size.
#[allow(clippy::trivially_copy_pass_by_ref)] // so that callers can write `b"moof"`
pub(crate) fn bx(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(payload.len() + 8)
        .unwrap_or(u32::MAX)
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn trun(samples: u32) -> Vec<u8> {
    let mut body = vec![0, 0, 0, 0];
    body.extend_from_slice(&samples.to_be_bytes());
    bx(b"trun", &body)
}

/// `moof` with one `traf` holding one `trun` per count, followed by `mdat`.
pub(crate) fn fragment(counts: &[u32]) -> Vec<u8> {
    let mut traf = bx(b"tfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
    for c in counts {
        traf.extend(trun(*c));
    }
    let mut moof = bx(b"mfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
    moof.extend(bx(b"traf", &traf));
    let mut out = bx(b"moof", &moof);
    out.extend(bx(b"mdat", &[]));
    out
}

/// 112 bytes that declare `12,000,000` samples: the `tfhd` gives every sample a default duration
/// and size, so the one `trun` needs no per-sample data at all.
fn sample_bomb() -> Vec<u8> {
    // default-base-is-moof, default duration, default size.
    let mut tfhd = vec![0, 0x02, 0, 0x18, 0, 0, 0, 1];
    tfhd.extend([0, 0, 0, 1, 0, 0, 0, 0]);
    let mut trun = vec![0, 0, 0, 0x01];
    trun.extend(12_000_000u32.to_be_bytes());
    trun.extend(104u32.to_be_bytes());
    let mut traf = bx(b"tfhd", &tfhd);
    traf.extend(bx(b"tfdt", &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    traf.extend(bx(b"trun", &trun));
    let mut moof = bx(b"mfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
    moof.extend(bx(b"traf", &traf));
    let mut out = bx(b"moof", &moof);
    out.extend(bx(b"mdat", &[0; 8]));
    out
}

#[test]
fn the_112_byte_sample_bomb_is_refused() {
    let bomb = sample_bomb();
    assert_eq!(bomb.len(), 112);
    assert!(matches!(split_segment(&bomb), Err(StreamError::Limit(_))));
}

#[test]
fn counts_are_summed_over_boxes_and_fragments() {
    assert!(matches!(
        split_segment(&fragment(&[40_000, 40_000])),
        Err(StreamError::Limit(_))
    ));
    let mut two = fragment(&[40_000]);
    two.extend(fragment(&[40_000]));
    assert!(matches!(split_segment(&two), Err(StreamError::Limit(_))));
    let at_limit = split_segment(&fragment(&[65_536]));
    assert_eq!(at_limit.ok().map(|f| f.samples), Some(65_536));
}

#[test]
fn styp_sidx_multiple_pairs_and_trailing_boxes_are_accepted() {
    let pair = fragment(&[2]);
    let mut segment = bx(b"styp", b"msdh\0\0\0\0");
    segment.extend(bx(b"sidx", &[0; 24]));
    segment.extend(bx(b"prft", &[0; 16]));
    let first = segment.len();
    segment.extend(&pair);
    segment.extend(bx(b"emsg", &[0; 8]));
    let second = segment.len();
    segment.extend(&pair);
    segment.extend(bx(b"free", &[0; 4]));
    segment.extend(bx(b"skip", &[]));
    let found = split_segment(&segment).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(
        found.ranges,
        [first..first + pair.len(), second..second + pair.len()]
    );
    assert_eq!(found.samples, 4);
}

#[test]
fn broken_layouts_are_refused() {
    let pair = fragment(&[1]);
    let moof_only = &pair[..pair.len() - 8];
    let mut separated = moof_only.to_vec();
    separated.extend(bx(b"free", &[]));
    separated.extend(bx(b"mdat", &[]));
    for bad in [
        &[][..],
        moof_only,
        &separated,
        &pair[..pair.len() - 1],
        &[0, 0, 0, 4, b'f', b'r', b'e', b'e'],
        &[
            0, 0, 0, 1, b'm', b'd', b'a', b't', 255, 255, 255, 255, 255, 255, 255, 255,
        ],
    ] {
        assert!(
            matches!(split_segment(bad), Err(StreamError::Media(_))),
            "{bad:?}"
        );
    }
}

#[test]
fn protection_boxes_are_drm() {
    let mut pssh = bx(b"pssh", &[0; 20]);
    pssh.extend(fragment(&[1]));
    assert!(matches!(split_segment(&pssh), Err(StreamError::Drm(_))));

    let mut traf = bx(b"tfhd", &[0; 8]);
    traf.extend(bx(b"senc", &[0; 8]));
    let mut segment = bx(b"moof", &bx(b"traf", &traf));
    segment.extend(bx(b"mdat", &[]));
    assert!(matches!(split_segment(&segment), Err(StreamError::Drm(_))));
}

/// `ftyp` + `moov` with one track whose sample entry is `entry`.
#[allow(clippy::trivially_copy_pass_by_ref)]
pub(crate) fn init_with(entry: &[u8; 4]) -> Vec<u8> {
    let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
    stsd.extend(bx(entry, &[0; 16]));
    let stbl = bx(b"stbl", &bx(b"stsd", &stsd));
    let mut mdhd = vec![0; 24];
    mdhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
    let mut mdia = bx(b"mdhd", &mdhd);
    mdia.extend(bx(b"minf", &stbl));
    let mut tkhd = vec![0; 84];
    tkhd[12..16].copy_from_slice(&7u32.to_be_bytes());
    // One empty edit of 500 ms, then media time 2000.
    let mut elst = vec![0, 0, 0, 0, 0, 0, 0, 2];
    for (duration, time) in [(500u32, u32::MAX), (0, 2000)] {
        elst.extend(duration.to_be_bytes());
        elst.extend(time.to_be_bytes());
        elst.extend([0, 1, 0, 0]);
    }
    let mut trak = bx(b"tkhd", &tkhd);
    trak.extend(bx(b"edts", &bx(b"elst", &elst)));
    trak.extend(bx(b"mdia", &mdia));
    let mut movie_header = vec![0; 100];
    movie_header[12..16].copy_from_slice(&1000u32.to_be_bytes());
    let mut moov = bx(b"mvhd", &movie_header);
    moov.extend(bx(b"trak", &trak));
    let mut out = bx(b"ftyp", b"isom\0\0\0\0");
    out.extend(bx(b"moov", &moov));
    out
}

#[test]
fn encrypted_sample_entries_in_the_init_section_are_refused() {
    for entry in [b"encv", b"enca"] {
        assert!(matches!(
            check_init(&init_with(entry)),
            Err(StreamError::Drm(_))
        ));
    }
    assert!(check_init(&init_with(b"avc1")).is_ok());
}

#[test]
fn edit_lists_give_the_timeline_shift() {
    let edits = check_init(&init_with(b"avc1")).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(
        edits,
        [InitTrack {
            track_id: 7,
            shift_us: 2_000_000 - 500_000,
            // The test track has no `hdlr`.
            media: false,
        }]
    );
}

#[test]
fn oversized_and_empty_init_sections_are_refused() {
    let big = vec![0; limits::MAX_INIT_BYTES + 1];
    assert!(matches!(check_init(&big), Err(StreamError::Limit(_))));
    assert!(matches!(
        check_init(&bx(b"ftyp", &[])),
        Err(StreamError::Media(_))
    ));
}

#[test]
fn sidx_offsets_follow_the_index() {
    let mut body = vec![0, 0, 0, 0];
    for v in [1u32, 1000, 0, 16] {
        body.extend(v.to_be_bytes());
    }
    body.extend([0, 0, 0, 2]);
    for (size, duration) in [(100u32, 4000u32), (50, 2000)] {
        body.extend(size.to_be_bytes());
        body.extend(duration.to_be_bytes());
        body.extend([0x90, 0, 0, 0]);
    }
    let sidx = bx(b"sidx", &body);
    let range = ByteRange {
        start: 900,
        length: sidx.len() as u64,
    };
    let parts = parse_sidx(&sidx, range).unwrap_or_else(|e| unreachable!("{e}"));
    let first = 900 + sidx.len() as u64 + 16;
    assert_eq!(
        parts,
        [
            (
                ByteRange {
                    start: first,
                    length: 100
                },
                4000
            ),
            (
                ByteRange {
                    start: first + 100,
                    length: 50
                },
                2000
            ),
        ]
    );
    assert!(parse_sidx(&sidx[..20], range).is_err());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Arbitrary bytes are refused or accepted without a panic.
    #[test]
    fn arbitrary_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..512)) {
        let _ = split_segment(&data);
        let _ = check_init(&data);
        let _ = parse_sidx(&data, ByteRange { start: 0, length: 1 });
    }

    /// Flipping bytes of a valid fragment never yields more samples than the limit.
    #[test]
    fn mutated_fragments_stay_within_limits(at in 0usize..96, value in any::<u8>()) {
        let mut data = fragment(&[3, 4]);
        let len = data.len();
        data[at % len] = value;
        if let Ok(found) = split_segment(&data) {
            prop_assert!(found.samples <= limits::MAX_SAMPLES_PER_SEGMENT);
            prop_assert!(found.ranges.iter().all(|r| r.end <= data.len()));
        }
    }
}
