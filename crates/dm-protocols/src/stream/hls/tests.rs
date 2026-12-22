use proptest::prelude::*;

use super::*;

fn url() -> Url {
    Url::parse("https://media.example/path/index.m3u8").unwrap_or_else(|_| unreachable!())
}

fn media(text: &str) -> Media {
    match parse(text.as_bytes(), &url()) {
        Ok(Playlist::Media(m)) => m,
        other => unreachable!("expected a media playlist, got {other:?}"),
    }
}

fn error(text: &str) -> StreamError {
    match parse(text.as_bytes(), &url()) {
        Err(e) => e,
        Ok(p) => unreachable!("expected a refusal, got {p:?}"),
    }
}

#[test]
fn master_pairs_video_variants_with_audio_renditions() {
    let text = "#EXTM3U\n\
        #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"English, main\",LANGUAGE=\"en\",DEFAULT=YES,URI=\"audio/en.m3u8\"\n\
        #EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"s\",NAME=\"x\",URI=\"s.m3u8\"\n\
        #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=960x540,CODECS=\"avc1.4d401f,mp4a.40.2\",AUDIO=\"a\"\n\
        v/540.m3u8\n\
        #EXT-X-STREAM-INF:BANDWIDTH=8000000,RESOLUTION=1920x1080,CODECS=\"dvh1.05.06,ec-3\",AUDIO=\"a\"\n\
        v/1080.m3u8\n";
    let Ok(Playlist::Master(master)) = parse(text.as_bytes(), &url()) else {
        unreachable!("master expected")
    };
    assert_eq!(master.variants.len(), 2);
    let first = &master.variants[0];
    assert_eq!(first.url.as_str(), "https://media.example/path/v/540.m3u8");
    assert_eq!(first.audio_group.as_deref(), Some("a"));
    assert_eq!(first.quality.height, Some(540));
    assert!(first.quality.is_supported());
    assert!(!master.variants[1].quality.is_supported());
    assert_eq!(master.audio.len(), 1);
    assert_eq!(master.audio[0].name, "English, main");
    assert!(master.audio[0].default);
}

#[test]
fn init_section_and_byte_ranges_are_exact() {
    let m = media(
        "#EXTM3U\n#EXT-X-MAP:URI=\"all.mp4\",BYTERANGE=\"700@0\"\n\
         #EXTINF:6.006,\n#EXT-X-BYTERANGE:1000@700\nall.mp4\n\
         #EXTINF:6,\n#EXT-X-BYTERANGE:500\nall.mp4\n#EXT-X-ENDLIST\n",
    );
    assert_eq!(m.inits.len(), 1);
    assert_eq!(
        m.inits[0].resource.range,
        Some(ByteRange {
            start: 0,
            length: 700
        })
    );
    assert_eq!(
        m.segments[0].resource.range,
        Some(ByteRange {
            start: 700,
            length: 1000
        })
    );
    assert_eq!(
        m.segments[1].resource.range,
        Some(ByteRange {
            start: 1700,
            length: 500
        })
    );
    assert_eq!(m.segments[0].init, Some(0));
    assert_eq!(m.segments[0].duration_ms, 6006);
    assert_eq!(m.segments[1].duration_ms, 6000);
}

#[test]
fn keys_rotate_and_the_iv_defaults_to_the_sequence_number() {
    let m = media(
        "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:41\n\
         #EXT-X-KEY:METHOD=AES-128,URI=\"k1\"\n#EXTINF:4,\na.ts\n\
         #EXT-X-KEY:METHOD=AES-128,URI=\"k2\",IV=0x0000000000000000000000000000ff01\n\
         #EXTINF:4,\nb.ts\n\
         #EXT-X-KEY:METHOD=NONE\n#EXTINF:4,\nc.ts\n#EXT-X-ENDLIST\n",
    );
    assert_eq!(m.keys.len(), 2);
    let first = m.segments[0].encryption;
    assert_eq!(
        first.map(|e| (e.key, u128::from_be_bytes(e.iv))),
        Some((0, 41))
    );
    let second = m.segments[1].encryption;
    assert_eq!(
        second.map(|e| (e.key, u128::from_be_bytes(e.iv))),
        Some((1, 0xff01))
    );
    assert_eq!(m.segments[2].encryption, None);
}

#[test]
fn discontinuity_marks_only_the_next_segment() {
    let m = media(
        "#EXTM3U\n#EXTINF:1,\na.ts\n#EXT-X-DISCONTINUITY\n#EXTINF:1,\nb.ts\n\
         #EXTINF:1,\nc.ts\n#EXT-X-ENDLIST\n",
    );
    let flags: Vec<bool> = m.segments.iter().map(|s| s.discontinuity).collect();
    assert_eq!(flags, [false, true, false]);
}

#[test]
fn live_playlists_are_refused() {
    assert!(matches!(
        error("#EXTM3U\n#EXTINF:4,\na.ts\n"),
        StreamError::Live
    ));
    assert!(matches!(
        error("#EXTM3U\n#EXT-X-PLAYLIST-TYPE:EVENT\n#EXTINF:4,\na.ts\n"),
        StreamError::Live
    ));
}

#[test]
fn every_drm_signal_is_refused() {
    for tag in [
        "#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"k\"",
        "#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,URI=\"k\"",
        "#EXT-X-KEY:METHOD=AES-128,URI=\"skd://x\"",
        "#EXT-X-KEY:METHOD=AES-128,KEYFORMAT=\"com.apple.streamingkeydelivery\",URI=\"k\"",
        "#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\",URI=\"data:x\"",
        "#EXT-X-KEY:METHOD=SAMPLE-AES,KEYFORMAT=\"com.microsoft.playready\",URI=\"k\"",
        "#EXT-X-SESSION-KEY:METHOD=SAMPLE-AES,URI=\"k\"",
    ] {
        let text = format!("#EXTM3U\n{tag}\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n");
        assert!(matches!(error(&text), StreamError::Drm(_)), "{tag}");
    }
}

#[test]
fn unsafe_urls_stop_planning() {
    for uri in [
        "file:///etc/passwd",
        "data:video/mp2t,x",
        "ftp://h/a.ts",
        "http://media.example/a.ts",
    ] {
        let text = format!("#EXTM3U\n#EXTINF:4,\n{uri}\n#EXT-X-ENDLIST\n");
        assert!(matches!(error(&text), StreamError::Url(_)), "{uri}");
    }
    let key =
        "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"file:///k\"\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n";
    assert!(matches!(error(key), StreamError::Url(_)));
}

#[test]
fn limits_are_enforced() {
    let mut text = String::from("#EXTM3U\n");
    for _ in 0..=limits::MAX_SEGMENTS_PER_TRACK {
        text.push_str("#EXTINF:1,\na\n");
    }
    text.push_str("#EXT-X-ENDLIST\n");
    assert!(matches!(error(&text), StreamError::Limit(_)));

    let mut master = String::from("#EXTM3U\n");
    for _ in 0..=limits::MAX_VARIANTS {
        master.push_str("#EXT-X-STREAM-INF:BANDWIDTH=1\nv.m3u8\n");
    }
    assert!(matches!(error(&master), StreamError::Limit(_)));

    let big = vec![b'#'; limits::MAX_PLAYLIST_BYTES + 1];
    assert!(matches!(parse(&big, &url()), Err(StreamError::Limit(_))));
}

#[test]
fn malformed_values_are_typed_errors() {
    for body in [
        "#EXTINF:abc,\na.ts",
        "#EXTINF:99999999999,\na.ts",
        "#EXTINF:1,\n#EXT-X-BYTERANGE:10\na.ts",
        "#EXTINF:1,\n#EXT-X-BYTERANGE:2@18446744073709551615\na.ts",
        "#EXT-X-KEY:METHOD=AES-128,URI=\"k\",IV=0xZZ\n#EXTINF:1,\na.ts",
        "#EXT-X-MEDIA-SEQUENCE:18446744073709551615\n#EXTINF:1,\na.ts\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:1,\nb.ts",
        "#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXT-X-MAP:URI=\"i.mp4\"\n#EXTINF:1,\na.m4s",
        "a.ts",
    ] {
        let text = format!("#EXTM3U\n{body}\n#EXT-X-ENDLIST\n");
        assert!(matches!(error(&text), StreamError::Manifest(_)), "{body}");
    }
    assert!(matches!(error("not a playlist"), StreamError::Manifest(_)));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// No input produces a plan over a limit, and no input panics.
    #[test]
    fn plans_never_exceed_limits(lines in proptest::collection::vec(
        prop_oneof![
            Just("#EXTINF:4,".to_owned()),
            Just("seg.ts".to_owned()),
            Just("#EXT-X-ENDLIST".to_owned()),
            Just("#EXT-X-DISCONTINUITY".to_owned()),
            "#EXT-X-(KEY|MAP|BYTERANGE|STREAM-INF|MEDIA|MEDIA-SEQUENCE):[A-Z0-9=\",@x.-]{0,60}",
            "[ -~]{0,40}",
        ],
        0..80,
    )) {
        let text = format!("#EXTM3U\n{}", lines.join("\n"));
        match parse(text.as_bytes(), &url()) {
            Ok(Playlist::Media(m)) => {
                prop_assert!(m.segments.len() <= limits::MAX_SEGMENTS_PER_TRACK);
                prop_assert!(m.keys.len() <= limits::MAX_KEYS);
                for s in &m.segments {
                    prop_assert!(matches!(s.resource.url.scheme(), "http" | "https"));
                    if let Some(e) = s.encryption {
                        prop_assert!(e.key < m.keys.len());
                    }
                    if let Some(i) = s.init {
                        prop_assert!(i < m.inits.len());
                    }
                }
            }
            Ok(Playlist::Master(m)) => prop_assert!(m.variants.len() <= limits::MAX_VARIANTS),
            Err(_) => {}
        }
    }
}
