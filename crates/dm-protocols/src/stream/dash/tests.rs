use proptest::prelude::*;

use super::*;

fn url() -> Url {
    Url::parse("https://media.example/dash/manifest.mpd").unwrap_or_else(|_| unreachable!())
}

fn mpd(attrs: &str, body: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><MPD xmlns=\"urn:mpeg:dash:schema:mpd:2011\" {attrs}>\
         <Period>{body}</Period></MPD>"
    )
}

fn manifest(text: &str) -> Manifest {
    parse(text.as_bytes(), &url()).unwrap_or_else(|e| unreachable!("{e}"))
}

fn video_set(segments: &str) -> String {
    format!(
        "<AdaptationSet mimeType=\"video/mp4\">{segments}\
         <Representation id=\"v1\" bandwidth=\"800000\" codecs=\"avc1.64001f\" width=\"1280\" height=\"720\"/>\
         </AdaptationSet>"
    )
}

fn urls(track: &Track) -> Vec<&str> {
    track
        .segments
        .iter()
        .map(|s| s.resource.url.path())
        .collect()
}

fn build(text: &str) -> Result<Track, StreamError> {
    let m = parse(text.as_bytes(), &url())?;
    m.track(&m.video[0], Role::VideoOnly)
}

#[test]
fn template_with_duration_counts_segments_from_the_period() {
    let text = mpd(
        "type=\"static\" mediaPresentationDuration=\"PT9.5S\"",
        &video_set(
            "<SegmentTemplate timescale=\"1000\" duration=\"4000\" startNumber=\"3\" \
             initialization=\"$RepresentationID$/init.mp4\" media=\"$RepresentationID$/$Number%05d$.m4s\"/>",
        ),
    );
    let track = build(&text).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(track.inits[0].resource.url.path(), "/dash/v1/init.mp4");
    assert_eq!(
        urls(&track),
        [
            "/dash/v1/00003.m4s",
            "/dash/v1/00004.m4s",
            "/dash/v1/00005.m4s"
        ]
    );
}

#[test]
fn timeline_supports_repeats_and_times() {
    let text = mpd(
        "mediaPresentationDuration=\"PT1M\"",
        &video_set(
            "<SegmentTemplate timescale=\"10\" media=\"s_$Time$_$Bandwidth$$$.m4s\">\
             <SegmentTimeline><S t=\"100\" d=\"20\" r=\"1\"/><S d=\"30\" r=\"-1\"/><S t=\"200\" d=\"5\"/>\
             </SegmentTimeline></SegmentTemplate>",
        ),
    );
    let track = build(&text).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(
        urls(&track),
        [
            "/dash/s_100_800000$.m4s",
            "/dash/s_120_800000$.m4s",
            "/dash/s_140_800000$.m4s",
            "/dash/s_170_800000$.m4s",
            "/dash/s_200_800000$.m4s",
        ]
    );
}

#[test]
fn oversized_repeat_counts_are_refused_before_allocating() {
    for s in [
        "<S d=\"1\" r=\"20000\"/>",
        "<S d=\"1\" r=\"18446744073709551614\"/>",
        "<S d=\"1\" r=\"-1\"/>",
    ] {
        let text = mpd(
            "mediaPresentationDuration=\"P7D\"",
            &video_set(&format!(
                "<SegmentTemplate timescale=\"1000\" media=\"$Number$.m4s\">\
                 <SegmentTimeline>{s}</SegmentTimeline></SegmentTemplate>"
            )),
        );
        assert!(matches!(build(&text), Err(StreamError::Limit(_))), "{s}");
    }
    let overflow = mpd(
        "",
        &video_set(
            "<SegmentTemplate media=\"$Time$.m4s\"><SegmentTimeline>\
             <S t=\"18446744073709551615\" d=\"2\"/></SegmentTimeline></SegmentTemplate>",
        ),
    );
    assert!(matches!(build(&overflow), Err(StreamError::Manifest(_))));
}

#[test]
fn segment_list_and_segment_base() {
    let list = mpd(
        "",
        &video_set(
            "<BaseURL>sub/</BaseURL><SegmentList duration=\"6\"><Initialization sourceURL=\"all.mp4\" range=\"0-799\"/>\
             <SegmentURL media=\"all.mp4\" mediaRange=\"800-1799\"/><SegmentURL mediaRange=\"1800-1899\"/></SegmentList>",
        ),
    );
    let track = build(&list).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(
        track.segments[0].resource.range,
        Some(ByteRange {
            start: 800,
            length: 1000
        })
    );
    assert_eq!(track.segments[0].duration_ms, 6000);

    let base = mpd(
        "",
        "<AdaptationSet mimeType=\"video/mp4\"><Representation id=\"1\" bandwidth=\"1\">\
         <BaseURL>video.mp4</BaseURL><SegmentBase indexRange=\"900-999\" timescale=\"1000\" presentationTimeOffset=\"2500\"/>\
         </Representation></AdaptationSet>",
    );
    let track = build(&base).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(
        track.inits[0].resource.range,
        Some(ByteRange {
            start: 0,
            length: 900
        })
    );
    assert_eq!(
        track.index.and_then(|i| i.index.range),
        Some(ByteRange {
            start: 900,
            length: 100
        })
    );
    assert_eq!(track.time_offset_us, 2_500_000);
}

#[test]
fn live_multi_period_and_drm_are_refused() {
    let live = mpd("type=\"dynamic\"", &video_set(""));
    assert!(matches!(
        parse(live.as_bytes(), &url()),
        Err(StreamError::Live)
    ));
    let two = "<MPD><Period/><Period/></MPD>";
    assert!(matches!(
        parse(two.as_bytes(), &url()),
        Err(StreamError::Unsupported(_))
    ));
    for scheme in [
        "urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed",
        "urn:uuid:9a04f079-9840-4286-ab92-e65be0885f95",
        "urn:uuid:94ce86fb-07ff-4f43-adb8-93d2fa968ca2",
        "urn:mpeg:dash:mp4protection:2011",
    ] {
        let text = mpd(
            "",
            &format!(
                "<AdaptationSet mimeType=\"video/mp4\"><ContentProtection schemeIdUri=\"{scheme}\"/>\
                 <Representation id=\"1\"/></AdaptationSet>"
            ),
        );
        assert!(
            matches!(parse(text.as_bytes(), &url()), Err(StreamError::Drm(_))),
            "{scheme}"
        );
    }
}

#[test]
fn video_and_audio_are_listed_separately() {
    let text = mpd(
        "",
        "<AdaptationSet contentType=\"video\"><Representation id=\"v\" bandwidth=\"2\" mimeType=\"video/webm\"/></AdaptationSet>\
         <AdaptationSet mimeType=\"audio/mp4\" lang=\"en\"><Role schemeIdUri=\"urn:mpeg:dash:role:2011\" value=\"main\"/>\
         <Representation id=\"a\" bandwidth=\"1\" codecs=\"mp4a.40.2\"/></AdaptationSet>\
         <AdaptationSet mimeType=\"text/vtt\"><Representation id=\"t\"/></AdaptationSet>",
    );
    let m = manifest(&text);
    assert_eq!((m.video.len(), m.audio.len()), (1, 1));
    assert!(!m.video[0].readable);
    assert!(m.audio[0].main);
    assert_eq!(m.audio[0].language.as_deref(), Some("en"));
}

#[test]
fn hostile_input_is_a_typed_error() {
    let dtd = "<!DOCTYPE MPD [<!ENTITY a \"aaaa\">]><MPD><Period/></MPD>";
    assert!(matches!(
        parse(dtd.as_bytes(), &url()),
        Err(StreamError::Manifest(_))
    ));
    let file = mpd(
        "mediaPresentationDuration=\"PT1S\"",
        &video_set("<SegmentTemplate duration=\"1\" media=\"file:///x$Number$\"/>"),
    );
    assert!(matches!(build(&file), Err(StreamError::Url(_))));
    for template in ["$Number", "$Nope$", "$Number%5d$", "$Number%099d$"] {
        let text = mpd(
            "mediaPresentationDuration=\"PT1S\"",
            &video_set(&format!(
                "<SegmentTemplate duration=\"1\" media=\"{template}\"/>"
            )),
        );
        assert!(
            matches!(build(&text), Err(StreamError::Manifest(_))),
            "{template}"
        );
    }
}

#[test]
fn durations() {
    assert_eq!(parse_duration_ms("PT1H2M3.5S").ok(), Some(3_723_500));
    assert_eq!(parse_duration_ms("P1DT1S").ok(), Some(86_401_000));
    assert_eq!(parse_duration_ms("PT0S").ok(), Some(0));
    for bad in ["1H", "P1Y", "PT1.5M", "PTxS", "P99999999999999999D", "P8D"] {
        assert!(parse_duration_ms(bad).is_err(), "{bad}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Any timeline either stays within the limit or is a typed error.
    #[test]
    fn timelines_never_exceed_the_limit(
        entries in proptest::collection::vec((any::<Option<u64>>(), any::<u64>(), -2i64..i64::MAX), 1..8),
        timescale in 1u32..,
        seconds in 0u64..100_000,
    ) {
        let timeline: String = entries
            .iter()
            .fold(String::new(), |mut out, (t, d, r)| {
                let t = t.map_or(String::new(), |t| format!(" t=\"{t}\""));
                let _ = write!(out, "<S{t} d=\"{d}\" r=\"{r}\"/>");
                out
            });
        let text = mpd(
            &format!("mediaPresentationDuration=\"PT{seconds}S\""),
            &video_set(&format!(
                "<SegmentTemplate timescale=\"{timescale}\" media=\"$Number$\">\
                 <SegmentTimeline>{timeline}</SegmentTimeline></SegmentTemplate>"
            )),
        );
        if let Ok(track) = build(&text) {
            prop_assert!(track.segments.len() <= limits::MAX_SEGMENTS_PER_TRACK);
        }
    }
}

/// A track is planned from the manifest without the other adaptation sets. Whatever stands
/// between them, and a byte order mark before them, must not matter.
#[test]
fn each_adaptation_set_is_planned_on_its_own() {
    let set = |id: &str, kind: &str| {
        format!(
            "<AdaptationSet mimeType=\"{kind}/mp4\"><Representation id=\"{id}-low\"/>\
             <Representation id=\"{id}\"/></AdaptationSet>"
        )
    };
    let body = format!(
        "<BaseURL>médias/</BaseURL>{}<!-- <AdaptationSet> -->{}<SegmentTemplate duration=\"5\" \
         media=\"$RepresentationID$/$Number$.m4s\"/>{}",
        set("v1", "video"),
        set("v2", "video"),
        set("a1", "audio"),
    );
    let text = format!(
        "\u{feff}{}",
        mpd("mediaPresentationDuration=\"PT5S\"", &body)
    );
    let m = manifest(&text);
    let path = |rep| {
        let track = m.track(rep, Role::Muxed);
        urls(&track.unwrap_or_else(|e| unreachable!("{e}")))[0].to_owned()
    };
    let all: Vec<String> = m.video.iter().chain(&m.audio).map(path).collect();
    let expected = ["v1-low", "v1", "v2-low", "v2", "a1-low", "a1"]
        .map(|id| format!("/dash/m%C3%A9dias/{id}/1.m4s"));
    assert_eq!(all, expected);
}
