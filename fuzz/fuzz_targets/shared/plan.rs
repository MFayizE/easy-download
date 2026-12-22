//! Body of `fuzz_hls_segment_plan`, also replayed over the seeds by an ordinary test
//! (`crates/dm-protocols/tests/stream_fuzz_replay.rs`).
//!
//! No playlist or manifest may panic the planners, exceed a limit of `stream::limits`, or name a
//! segment that leaves `HTTPS` when the playlist itself came over `HTTPS`.

use dm_protocols::stream::plan::{Role, Segment};
use dm_protocols::stream::{dash, hls, limits};
use url::Url;

fn check(segments: &[Segment], keys: usize, inits: usize) {
    assert!(segments.len() <= limits::MAX_SEGMENTS_PER_TRACK);
    for segment in segments {
        assert_eq!(segment.resource.url.scheme(), "https");
        assert!(segment.encryption.is_none_or(|e| e.key < keys));
        assert!(segment.init.is_none_or(|i| i < inits));
    }
}

pub fn run(data: &[u8]) {
    let url = Url::parse("https://media.example/v/index.m3u8").expect("base URL");
    match hls::parse(data, &url) {
        Ok(hls::Playlist::Media(media)) => {
            assert!(media.keys.len() <= limits::MAX_KEYS);
            assert!(media.keys.iter().all(|k| k.scheme() == "https"));
            check(&media.segments, media.keys.len(), media.inits.len());
        }
        Ok(hls::Playlist::Master(master)) => {
            assert!(master.variants.len() <= limits::MAX_VARIANTS);
            assert!(master.variants.iter().all(|v| v.url.scheme() == "https"));
        }
        Err(_) => {}
    }
    if let Ok(manifest) = dash::parse(data, &url) {
        assert!(manifest.video.len() + manifest.audio.len() <= limits::MAX_VARIANTS * 2);
        let video = manifest.video.iter().take(3).map(|r| (r, Role::VideoOnly));
        let audio = manifest.audio.iter().take(3).map(|r| (r, Role::AudioOnly));
        for (representation, role) in video.chain(audio) {
            if let Ok(track) = manifest.track(representation, role) {
                check(&track.segments, 0, track.inits.len());
            }
        }
    }
}
