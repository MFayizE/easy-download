//! Assembly speed and memory on long streams. Ignored by default because it writes gigabytes.
//! Run one test at a time, so that each process peak belongs to one case:
//!
//! ```text
//! cargo test -p dm-protocols --release --test stream_assembly_bench two_hours -- --exact --ignored --nocapture
//! cargo test -p dm-protocols --release --test stream_assembly_bench two_hours_without -- --ignored --nocapture
//! cargo test -p dm-protocols --release --test stream_assembly_bench five_hours -- --ignored --nocapture
//! ```

mod common;

use std::io::Write;
use std::num::NonZeroU32;
use std::path::Path;
use std::time::Instant;

use common::peak_bytes;
use dm_protocols::stream::muxer::{SegmentInput, TrackInput, plan_layout, write_layout};
use dm_protocols::stream::plan::Role;
use sha2::{Digest, Sha256};
use shiguredo_mp4::TrackKind;
use shiguredo_mp4::bitstream::aac::{
    AudioObjectType, AudioSpecificConfig, ChannelConfiguration, Mp4aSampleEntryConfig,
    SamplingFrequency, build_mp4a_box,
};
use shiguredo_mp4::bitstream::h264::{H264SampleEntryConfig, LengthSize, build_avc1_box};
use shiguredo_mp4::boxes::SampleEntry;
use shiguredo_mp4::mux::{Fmp4SegmentMuxer, Sample};
use tokio_util::sync::CancellationToken;

/// Six seconds: 360 pictures at 60 fps and 281 audio frames, about 4 Mbit/s.
const VIDEO_SAMPLES: usize = 360;
const AUDIO_SAMPLES: usize = 281;
const VIDEO_BYTES: usize = 8192;
const AUDIO_BYTES: usize = 384;

fn entries() -> (SampleEntry, SampleEntry) {
    let video = build_avc1_box(
        &[vec![0x67, 0x42, 0xC0, 0x0A, 0xDD, 0xEC, 0x04, 0x40]],
        &[vec![0x68, 0xCE, 0x0F, 0xC8]],
        &H264SampleEntryConfig {
            length_size: LengthSize::FourBytes,
        },
    )
    .expect("video entry");
    let audio = build_mp4a_box(
        &AudioSpecificConfig {
            audio_object_type: AudioObjectType::AacLc,
            sampling_frequency: SamplingFrequency::from_hz(48_000).expect("rate"),
            channel_configuration: ChannelConfiguration::Stereo,
        },
        &Mp4aSampleEntryConfig {
            es_id: 1,
            buffer_size_db: 0,
            max_bitrate: 0,
            avg_bitrate: 0,
        },
    )
    .expect("audio entry");
    (SampleEntry::Avc1(video), SampleEntry::Mp4a(audio))
}

/// One init section and one media segment, written once and referenced by every entry.
fn segment(folder: &Path) -> SegmentInput {
    let (video, audio) = entries();
    let mut samples = Vec::new();
    let mut offset = 0u64;
    let mut add = |kind, entry: &SampleEntry, rate: u32, duration, size, key| {
        samples.push(Sample {
            track_kind: kind,
            sample_entry: Some(entry.clone()),
            keyframe: key,
            timescale: NonZeroU32::new(rate).expect("rate"),
            duration,
            composition_time_offset: None,
            data_offset: offset,
            data_size: size,
        });
        offset += size as u64;
    };
    for i in 0..VIDEO_SAMPLES {
        add(TrackKind::Video, &video, 90_000, 1500, VIDEO_BYTES, i == 0);
    }
    for _ in 0..AUDIO_SAMPLES {
        add(TrackKind::Audio, &audio, 48_000, 1024, AUDIO_BYTES, true);
    }
    let mut muxer = Fmp4SegmentMuxer::new().expect("muxer");
    let mut media = muxer
        .create_media_segment_metadata(&samples)
        .expect("segment");
    media.resize(media.len() + usize::try_from(offset).expect("size"), 0x5A);
    let init = folder.join("init.mp4");
    std::fs::write(&init, muxer.init_segment_bytes().expect("init")).expect("write init");
    let path = folder.join("media.m4s");
    std::fs::write(&path, media).expect("write segment");
    SegmentInput {
        path,
        init: Some(init),
        discontinuity: true,
    }
}

/// Hashes while it writes, as the daemon does. `SHA-256` is slower than the daemon's `BLAKE3`,
/// so the measured speed is on the low side.
struct Hashing<W> {
    inner: W,
    hash: Sha256,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(data)?;
        self.hash.update(&data[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

struct Measured {
    bytes: u64,
    seconds: f64,
    growth: Option<u64>,
}

fn assemble(segments: usize, folder: &Path, out: &mut dyn Write) -> Measured {
    let input = [TrackInput {
        role: Role::Muxed,
        time_offset_us: 0,
        segments: vec![segment(folder); segments],
    }];
    let cancel = CancellationToken::new();
    let before = peak_bytes();
    let started = Instant::now();
    let layout = plan_layout(&input, &cancel).expect("layout");
    let mut last = (0, 0);
    let bytes = write_layout(
        &input,
        &layout,
        out,
        &mut |done, total| last = (done, total),
        &cancel,
    )
    .expect("write");
    out.flush().expect("flush");
    let seconds = started.elapsed().as_secs_f64();
    assert_eq!(last.0, last.1);
    assert_eq!(layout.samples(true), segments * VIDEO_SAMPLES);
    Measured {
        bytes,
        seconds,
        growth: before.zip(peak_bytes()).map(|(a, b)| b.saturating_sub(a)),
    }
}

#[allow(clippy::cast_precision_loss)] // a speed for a report
fn report(name: &str, m: &Measured) -> f64 {
    let speed = m.bytes as f64 / 1e6 / m.seconds;
    println!(
        "{name}: {} bytes in {:.1} s = {speed:.0} MB/s (both passes), peak memory +{:?} bytes",
        m.bytes, m.seconds, m.growth
    );
    speed
}

#[test]
#[ignore = "writes 3.6 GB"]
fn two_hours() {
    let folder = tempfile::tempdir().expect("folder");
    let file = std::fs::File::create(folder.path().join("out.mp4")).expect("output");
    let mut out = Hashing {
        inner: file,
        hash: Sha256::new(),
    };
    let measured = assemble(1200, folder.path(), &mut out);
    let speed = report("2 h", &measured);
    assert!(speed >= 150.0, "assembly at {speed:.0} MB/s");
    if let Some(growth) = measured.growth {
        assert!(growth <= 96_000_000, "memory grew by {growth} bytes");
    }
}

/// The engine's own share: the same hashing, with the bytes discarded instead of written.
#[test]
#[ignore = "reads 3.6 GB"]
fn two_hours_without_disk() {
    let folder = tempfile::tempdir().expect("folder");
    let mut out = Hashing {
        inner: std::io::sink(),
        hash: Sha256::new(),
    };
    let measured = assemble(1200, folder.path(), &mut out);
    let speed = report("2 h (discarded output)", &measured);
    assert!(speed >= 150.0, "assembly at {speed:.0} MB/s");
}

/// Spike `S7.4`: about 1.9 million samples, just under the job limit.
#[test]
#[ignore = "reads 9 GB"]
fn five_hours() {
    let folder = tempfile::tempdir().expect("folder");
    let measured = assemble(3000, folder.path(), &mut std::io::sink());
    report("5 h (discarded output)", &measured);
}
