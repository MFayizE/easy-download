//! Time to plan the largest playlist the engine accepts (`2 MiB`). Ignored by default because the
//! limit holds for release builds only:
//!
//! ```text
//! cargo test -p dm-protocols --release --test stream_plan_bench -- --ignored --nocapture
//! ```

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use dm_protocols::stream::limits::{MAX_PLAYLIST_BYTES, MAX_SEGMENTS_PER_TRACK};
use dm_protocols::stream::plan::Role;
use dm_protocols::stream::{dash, hls};
use url::Url;

const LIMIT: Duration = Duration::from_millis(50);

/// Median of 21 runs, after one that warms the caches.
fn median<T>(name: &str, input: &str, plan: impl Fn(&[u8]) -> T, count: impl Fn(&T) -> usize) {
    assert!(input.len() <= MAX_PLAYLIST_BYTES, "{} bytes", input.len());
    assert!(
        input.len() > MAX_PLAYLIST_BYTES * 9 / 10,
        "{} bytes",
        input.len()
    );
    let segments = count(&plan(input.as_bytes()));
    let mut times: Vec<Duration> = (0..21)
        .map(|_| {
            let start = Instant::now();
            let planned = plan(input.as_bytes());
            let time = start.elapsed();
            drop(planned);
            time
        })
        .collect();
    times.sort();
    println!(
        "plan {name}: {} bytes, {segments} segments, median {:.2} ms, slowest {:.2} ms",
        input.len(),
        times[10].as_secs_f64() * 1e3,
        times[20].as_secs_f64() * 1e3,
    );
    assert!(times[10] < LIMIT, "{name}: {:?}", times[10]);
}

#[test]
#[ignore = "release builds only"]
fn a_two_mebibyte_playlist_is_planned_within_50_ms() {
    let url = Url::parse("https://media.example/show/index.m3u8").expect("url");
    let mut playlist = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:6\n");
    for i in 0..MAX_SEGMENTS_PER_TRACK {
        let _ = writeln!(playlist, "#EXTINF:6.000,\nsegment-{i:06}-{:064}.ts", i * 7);
    }
    playlist.push_str("#EXT-X-ENDLIST\n");
    median(
        "HLS",
        &playlist,
        |bytes| match hls::parse(bytes, &url).expect("HLS") {
            hls::Playlist::Media(media) => media,
            hls::Playlist::Master(_) => panic!("a media playlist"),
        },
        |media| media.segments.len(),
    );

    // Five representations with a timeline of their own; one picture and one sound track is
    // planned, as a download does.
    let mut manifest = String::from(
        r#"<MPD type="static" mediaPresentationDuration="PT20000S" xmlns="urn:mpeg:dash:schema:mpd:2011"><Period>"#,
    );
    for set in 0..5 {
        let kind = if set == 4 { "audio" } else { "video" };
        let _ = write!(
            manifest,
            r#"<AdaptationSet contentType="{kind}" mimeType="{kind}/mp4"><Representation id="r{set}" bandwidth="{}"><SegmentTemplate timescale="1000" media="$RepresentationID$/$Time$.m4s" initialization="$RepresentationID$/i.mp4"><SegmentTimeline>"#,
            1000 * (set + 1)
        );
        for i in 0..MAX_SEGMENTS_PER_TRACK {
            let _ = write!(manifest, r#"<S d="{}" r="0"/>"#, 1000 + i % 2);
        }
        manifest.push_str("</SegmentTimeline></SegmentTemplate></Representation></AdaptationSet>");
    }
    manifest.push_str("</Period></MPD>");
    median(
        "DASH",
        &manifest,
        |bytes| {
            let manifest = dash::parse(bytes, &url).expect("DASH");
            let video = manifest.track(&manifest.video[0], Role::VideoOnly);
            let audio = manifest.track(&manifest.audio[0], Role::AudioOnly);
            (video.expect("video"), audio.expect("audio"), manifest)
        },
        |(video, audio, _)| video.segments.len() + audio.segments.len(),
    );
}
