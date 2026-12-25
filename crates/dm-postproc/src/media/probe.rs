//! Which qualities a video page offers, asked of `yt-dlp --dump-single-json`. Nothing is
//! downloaded.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Read;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use tokio_util::sync::CancellationToken;

use super::runner::{JsRuntime, ONE_VIDEO, RunnerError, run_in_private_folder, validate_http_url};
use crate::sidecars::{SidecarKind, SidecarManager};

/// The largest description of a video that is read. The subtitles alone can take 2 MiB.
pub const MAX_PROBE_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// How many heights are offered, the largest first.
const MAX_HEIGHTS: usize = 12;
const SANE_HEIGHTS: std::ops::RangeInclusive<u32> = 100..=8640;

/// One quality to choose from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaProbeFormat {
    pub label: String,
    pub resolution: Option<String>,
    /// The kind of file it becomes, in capitals.
    pub ext: String,
    /// What `yt-dlp -f` needs to load this quality.
    pub format_selector: String,
    pub estimated_bytes: Option<u64>,
    pub bandwidth: Option<u64>,
    pub audio_only: bool,
}

/// What a video page offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaProbeResult {
    pub title: Option<String>,
    pub duration_ms: Option<u64>,
    pub is_live: bool,
    pub drm_protected: bool,
    /// There are better qualities, but only FFmpeg can put their picture and sound together, and it
    /// is not installed.
    pub needs_ffmpeg: bool,
    pub formats: Vec<MediaProbeFormat>,
}

/// Asks the verified `yt-dlp` which qualities `url` offers. A site can keep it waiting for minutes,
/// so the caller sets the limit: dropping the future stops the program.
pub async fn probe_ytdlp_formats(
    sidecars: &SidecarManager,
    url: &str,
    proxy: Option<String>,
    cancel: CancellationToken,
) -> Result<MediaProbeResult, RunnerError> {
    let url = url.to_owned();
    let command = move |manager: &SidecarManager| {
        let ytdlp = manager.verify_before_exec(SidecarKind::YtDlp)?;
        let runtime = manager
            .verify_js_runtime()?
            .map(|runtime| JsRuntime::from_verified(&runtime))
            .transpose()?;
        let args = build_ytdlp_probe_args(&url, runtime.as_ref(), proxy.as_deref())?;
        Ok((ytdlp.exe_path, args))
    };
    let json = run_in_private_folder(sidecars, &cancel, command, read_description)
        .await?
        .ok_or_else(|| unreadable("it has no end"))??;
    let manager = sidecars.clone();
    tokio::task::spawn_blocking(move || {
        let tools = manager.load_manifest()?.entries;
        parse_ytdlp_probe_json(&json, tools.contains_key(&SidecarKind::Ffmpeg))
    })
    .await
    .map_err(RunnerError::other)?
}

fn read_description(mut output: impl Read) -> Result<Vec<u8>, RunnerError> {
    let mut json = Vec::new();
    let mut allowed = output.by_ref().take(MAX_PROBE_JSON_BYTES);
    allowed.read_to_end(&mut json)?;
    // Read to the end in any case. A closed pipe would make `yt-dlp` fail with an error of its own.
    if std::io::copy(&mut output, &mut std::io::sink())? > 0 {
        return Err(unreadable("it is too large"));
    }
    Ok(json)
}

fn unreadable(why: impl std::fmt::Display) -> RunnerError {
    RunnerError::YtDlp(format!(
        "yt-dlp described this video in a way Downdeck cannot read: {why}"
    ))
}

/// Builds hardened `argv` for `yt-dlp --dump-single-json` (metadata only, no download).
pub fn build_ytdlp_probe_args(
    url: &str,
    js_runtime: Option<&JsRuntime>,
    proxy: Option<&str>,
) -> Result<Vec<OsString>, RunnerError> {
    validate_http_url(url)?;
    let mut args: Vec<OsString> = ["--no-config", "--no-exec"]
        .into_iter()
        .chain(ONE_VIDEO)
        .chain(["--skip-download", "--dump-single-json", "--no-warnings"])
        .chain(["--no-js-runtimes"])
        .map(OsString::from)
        .collect();
    if let Some(runtime) = js_runtime {
        args.push("--js-runtimes".into());
        args.push(runtime.argument());
    }
    args.push("--no-remote-components".into());
    if let Some(proxy) = proxy {
        args.extend(["--proxy", proxy].map(OsString::from));
    }
    args.extend(["--", url].map(OsString::from));
    Ok(args)
}

/// What `yt-dlp` prints about an address: a video, or a list of them.
#[derive(Debug, Default, Deserialize)]
struct Page {
    #[serde(default, deserialize_with = "lenient")]
    title: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    duration: Option<f64>,
    #[serde(default, deserialize_with = "lenient")]
    is_live: Option<bool>,
    #[serde(default)]
    formats: Option<Vec<Format>>,
    #[serde(default)]
    entries: Option<Vec<Option<Page>>>,
}

/// One file or stream of a video.
#[derive(Debug, Default, Deserialize)]
struct Format {
    #[serde(default, deserialize_with = "lenient")]
    ext: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    vcodec: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    acodec: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    width: Option<f64>,
    #[serde(default, deserialize_with = "lenient")]
    height: Option<f64>,
    #[serde(default, deserialize_with = "lenient")]
    filesize: Option<f64>,
    #[serde(default, deserialize_with = "lenient")]
    filesize_approx: Option<f64>,
    #[serde(default, deserialize_with = "lenient")]
    tbr: Option<f64>,
    #[serde(default, deserialize_with = "lenient")]
    vbr: Option<f64>,
    #[serde(default, deserialize_with = "lenient")]
    abr: Option<f64>,
    #[serde(default, deserialize_with = "lenient")]
    has_drm: Option<bool>,
}

/// A value of an unexpected type counts as missing. There are 1,800 sites, and one odd field must
/// not hide a video.
fn lenient<'de, D, T>(source: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = serde_json::Value::deserialize(source)?;
    Ok(serde_json::from_value(value).ok())
}

/// The whole part. `None` for a number that no size and no length can have.
fn whole(number: f64) -> Option<u64> {
    // A checked conversion, which `as` is not.
    let seconds = Duration::try_from_secs_f64(number).ok()?;
    Some(seconds.as_secs()).filter(|n| *n > 0)
}

impl Format {
    /// Like `yt-dlp`, which takes a codec that is not named for present. Only `none` says that
    /// there is no picture or no sound.
    fn has_video(&self) -> bool {
        self.vcodec.as_deref() != Some("none")
    }

    fn has_audio(&self) -> bool {
        self.acodec.as_deref() != Some("none")
    }

    fn ext(&self) -> &str {
        self.ext.as_deref().unwrap_or_default()
    }

    fn height(&self) -> Option<u32> {
        let height = u32::try_from(whole(self.height?)?).ok()?;
        SANE_HEIGHTS.contains(&height).then_some(height)
    }

    fn width(&self) -> Option<u32> {
        u32::try_from(whole(self.width?)?).ok()
    }

    /// Bits per second. The page gives kilobits.
    fn bandwidth(&self) -> Option<u64> {
        let rate = self.tbr.or(self.vbr).or(self.abr)?;
        whole(rate * 1000.0)
    }

    fn bytes(&self, duration_secs: Option<f64>) -> Option<u64> {
        let given = self.filesize.or(self.filesize_approx).and_then(whole);
        given.or_else(|| {
            let kilobits = self.tbr.or(self.vbr).or(self.abr)?;
            whole(kilobits * 125.0 * duration_secs?)
        })
    }
}

/// The one of the wanted kind with the highest bit rate, otherwise the one with the highest.
fn best<'a>(formats: impl Iterator<Item = &'a Format>, ext: &str) -> Option<&'a Format> {
    formats.max_by_key(|f| (f.ext().eq_ignore_ascii_case(ext), f.bandwidth()))
}

/// Reads what [`build_ytdlp_probe_args`] makes `yt-dlp` print. With `can_merge`, FFmpeg can put a
/// picture and a sound together that the site keeps apart.
pub fn parse_ytdlp_probe_json(
    raw: &[u8],
    can_merge: bool,
) -> Result<MediaProbeResult, RunnerError> {
    let page: Page = serde_json::from_slice(raw).map_err(unreadable)?;
    let Page { title, entries, .. } = page;
    let video = match page.formats {
        Some(formats) => Page {
            title: None,
            duration: page.duration,
            is_live: page.is_live,
            formats: Some(formats),
            entries: None,
        },
        None => entries
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .next()
            .unwrap_or_default(),
    };
    let formats = video.formats.unwrap_or_default();
    let offer = Offer::new(&formats, video.duration, can_merge);
    Ok(MediaProbeResult {
        title: video.title.or(title).and_then(|t| clean_title(&t)),
        duration_ms: video.duration.and_then(|secs| whole(secs * 1000.0)),
        is_live: video.is_live.unwrap_or(false),
        drm_protected: offer.is_empty() && formats.iter().any(|f| f.has_drm == Some(true)),
        needs_ffmpeg: offer.needs_ffmpeg(),
        formats: offer.choices(),
    })
}

fn clean_title(raw: &str) -> Option<String> {
    let text: String = raw.chars().filter(|c| !c.is_control()).take(200).collect();
    Some(text.trim().to_owned()).filter(|t| !t.is_empty())
}

/// The formats that can be saved, sorted by what they hold.
struct Offer<'a> {
    /// Picture and sound in one file.
    muxed: Vec<&'a Format>,
    video_only: Vec<&'a Format>,
    audio_only: Vec<&'a Format>,
    duration_secs: Option<f64>,
    can_merge: bool,
}

impl<'a> Offer<'a> {
    fn new(formats: &'a [Format], duration_secs: Option<f64>, can_merge: bool) -> Self {
        let kind = |video: bool, audio: bool| {
            formats
                .iter()
                .filter(|f| f.has_drm != Some(true))
                .filter(|f| f.has_video() == video && f.has_audio() == audio)
                .collect::<Vec<_>>()
        };
        Self {
            muxed: kind(true, true),
            video_only: kind(true, false),
            audio_only: kind(false, true),
            duration_secs,
            can_merge,
        }
    }

    fn is_empty(&self) -> bool {
        self.muxed.is_empty() && self.video_only.is_empty() && self.audio_only.is_empty()
    }

    /// The site has no sound for this video at all, so nothing is missing from a picture alone.
    fn is_silent(&self) -> bool {
        self.muxed.is_empty() && self.audio_only.is_empty()
    }

    /// Pictures that can become a complete file.
    fn videos(&self) -> impl Iterator<Item = &'a Format> {
        let alone_is_enough = self.is_silent();
        let with_sound = self.can_merge && !self.audio_only.is_empty();
        let apart = (alone_is_enough || with_sound).then_some(&self.video_only);
        self.muxed
            .iter()
            .chain(apart.into_iter().flatten())
            .copied()
    }

    fn needs_ffmpeg(&self) -> bool {
        let best = |formats: &[&Format]| formats.iter().filter_map(|f| f.height()).max();
        !self.can_merge && !self.is_silent() && best(&self.video_only) > best(&self.muxed)
    }

    fn choices(&self) -> Vec<MediaProbeFormat> {
        let heights: BTreeSet<u32> = self.videos().filter_map(Format::height).collect();
        let mut choices: Vec<_> = heights
            .into_iter()
            .rev()
            .take(MAX_HEIGHTS)
            .filter_map(|height| self.choice(Some(height)))
            .collect();
        if choices.is_empty() {
            choices.extend(self.choice(None));
        }
        choices.extend(self.sound_alone());
        choices
    }

    /// The choice for one height, or for a video whose height the site does not tell.
    fn choice(&self, height: Option<u32>) -> Option<MediaProbeFormat> {
        let fitting = || self.videos().filter(|f| f.height() == height);
        // The order in which the selector looks for them.
        let video =
            best(fitting().filter(|f| !f.has_audio()), "mp4").or_else(|| best(fitting(), "mp4"))?;
        let sound_ext = if video.ext() == "mp4" { "m4a" } else { "webm" };
        let sound = (!video.has_audio())
            .then(|| best(self.audio_only.iter().copied(), sound_ext))
            .flatten();
        let bytes = video.bytes(self.duration_secs).and_then(|bytes| {
            let sound = sound.map_or(Some(0), |s| s.bytes(self.duration_secs))?;
            Some(bytes.saturating_add(sound))
        });
        Some(MediaProbeFormat {
            label: height.map_or_else(|| "Best quality".to_owned(), |h| label(h, video.width())),
            resolution: height.map(|h| {
                video
                    .width()
                    .map_or_else(|| format!("{h}p"), |w| format!("{w}x{h}"))
            }),
            ext: container(video, sound),
            format_selector: self.selector(height),
            estimated_bytes: bytes,
            bandwidth: video.bandwidth(),
            audio_only: false,
        })
    }

    /// The exact height comes first: `height<=2160` alone would take an MP4 of 1080 lines for a
    /// video whose larger pictures are WebM. The smaller ones are for a page that changed since.
    fn selector(&self, height: Option<u32>) -> String {
        match (height, self.can_merge) {
            (Some(h), true) => format!(
                "bv[height={h}][ext=mp4]+ba[ext=m4a]/bv[height={h}]+ba/bv*[height={h}]\
                 /bv[height<={h}]+ba/b[height<={h}]"
            ),
            // Without FFmpeg a `+` would leave two files, one of them silent.
            (Some(h), false) if self.is_silent() => {
                format!("bv*[height={h}]/bv*[height<={h}]")
            }
            (Some(h), false) => format!("b[height={h}]/b[height<={h}]"),
            (None, true) => "bv*+ba/b/bv*".to_owned(),
            (None, false) => "b/bv*".to_owned(),
        }
    }

    fn sound_alone(&self) -> Option<MediaProbeFormat> {
        let sound = best(self.audio_only.iter().copied(), "m4a")?;
        Some(MediaProbeFormat {
            label: "Audio only".to_owned(),
            resolution: None,
            ext: shown_ext(sound, "M4A"),
            format_selector: "ba[ext=m4a]/ba".to_owned(),
            estimated_bytes: sound.bytes(self.duration_secs),
            bandwidth: sound.bandwidth(),
            audio_only: true,
        })
    }
}

/// Named after the shorter side, as the sites do it: a phone video of 1080 x 1920 is `1080p`.
fn label(height: u32, width: Option<u32>) -> String {
    match width.map_or(height, |w| w.min(height)) {
        lines @ 4320.. => format!("8K ({lines}p)"),
        lines @ 2160.. => format!("4K ({lines}p)"),
        lines => format!("{lines}p"),
    }
}

/// The kind of file `yt-dlp` makes of a picture and a sound.
fn container(video: &Format, sound: Option<&Format>) -> String {
    match sound {
        None => shown_ext(video, "MP4"),
        Some(sound) => match (video.ext(), sound.ext()) {
            ("mp4", "m4a") => "MP4",
            ("webm", "webm") => "WEBM",
            _ => "MKV",
        }
        .to_owned(),
    }
}

fn shown_ext(format: &Format, unknown: &str) -> String {
    let ext = format.ext();
    if (1..=8).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        ext.to_ascii_uppercase()
    } else {
        unknown.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn parse(page: &Value, can_merge: bool) -> MediaProbeResult {
        parse_ytdlp_probe_json(page.to_string().as_bytes(), can_merge).expect("a description")
    }

    fn labels(found: &MediaProbeResult) -> Vec<&str> {
        found.formats.iter().map(|f| f.label.as_str()).collect()
    }

    /// Cut down from what YouTube gives: MP4 up to 1080 lines, WebM above, one small complete file.
    fn page() -> Value {
        json!({
            "title": " A\u{7} title ",
            "duration": 100,
            "is_live": false,
            "formats": [
                {"ext": "mhtml", "vcodec": "none", "acodec": "none", "width": 160, "height": 90},
                {"ext": "m4a", "vcodec": "none", "acodec": "mp4a.40.2", "filesize": 1_000_000, "tbr": 129.5},
                {"ext": "webm", "vcodec": "none", "acodec": "opus", "filesize": 1_200_000, "tbr": 140},
                {"ext": "mp4", "vcodec": "avc1", "acodec": "mp4a", "width": 640, "height": 360, "tbr": 500},
                {"ext": "mp4", "vcodec": "avc1", "acodec": "none", "width": 1920, "height": 1080, "filesize": 40_000_000, "tbr": 3000},
                {"ext": "webm", "vcodec": "vp9", "acodec": "none", "width": 1920, "height": 1080, "tbr": 3500},
                {"ext": "webm", "vcodec": "vp9", "acodec": "none", "width": 3840, "height": 2160, "filesize_approx": 200_000_000.7, "tbr": null, "vbr": 16000},
            ],
        })
    }

    #[test]
    fn a_page_offers_its_heights_and_the_sound() {
        let found = parse(&page(), true);
        assert_eq!(found.title.as_deref(), Some("A title"));
        assert_eq!(found.duration_ms, Some(100_000));
        assert_eq!(
            labels(&found),
            ["4K (2160p)", "1080p", "360p", "Audio only"]
        );
        let shown: Vec<_> = found
            .formats
            .iter()
            .map(|f| (f.ext.as_str(), f.estimated_bytes))
            .collect();
        assert_eq!(
            shown,
            [
                ("WEBM", Some(201_200_000)),
                ("MP4", Some(41_000_000)),
                ("MP4", Some(6_250_000)),
                ("M4A", Some(1_000_000)),
            ]
        );
        assert_eq!(found.formats[0].resolution.as_deref(), Some("3840x2160"));
        assert_eq!(found.formats[0].bandwidth, Some(16_000_000));
        assert!(found.formats[3].audio_only);
        assert!(!found.needs_ffmpeg && !found.drm_protected && !found.is_live);
    }

    #[test]
    fn the_chosen_height_is_asked_for_before_any_smaller_one() {
        for choice in parse(&page(), true).formats {
            let selector = choice.format_selector;
            assert!(selector.len() <= super::super::runner::MAX_YTDLP_OPT_BYTES);
            if !choice.audio_only {
                let exact = selector.rfind("height=").expect("the exact height");
                assert!(
                    exact < selector.find("height<=").expect("smaller ones"),
                    "{selector}"
                );
            }
        }
    }

    #[test]
    fn without_ffmpeg_only_complete_files_are_offered() {
        let found = parse(&page(), false);
        assert_eq!(labels(&found), ["360p", "Audio only"]);
        assert!(found.needs_ffmpeg);
        assert!(
            found
                .formats
                .iter()
                .all(|f| !f.format_selector.contains('+'))
        );
        assert_eq!(
            found.formats[0].format_selector,
            "b[height=360]/b[height<=360]"
        );
    }

    #[test]
    fn a_codec_that_is_not_named_counts_as_present() {
        let found = parse(
            &json!({"formats": [
                {"ext": "mp4", "height": 720},
                {"ext": "mp4", "vcodec": null, "acodec": "mp4a", "height": 480},
            ]}),
            false,
        );
        assert_eq!(labels(&found), ["720p", "480p"]);
        // Nothing but a file: there is something to choose, and it is not "audio only".
        let found = parse(&json!({"formats": [{"ext": "mp4", "url": "x"}]}), true);
        assert_eq!(labels(&found), ["Best quality"]);
        assert_eq!(found.formats[0].resolution, None);
    }

    #[test]
    fn a_silent_clip_needs_no_sound() {
        let clip = json!({"formats": [
            {"ext": "mp4", "vcodec": "avc1", "acodec": "none", "width": 480, "height": 270, "filesize": 10},
        ]});
        for can_merge in [true, false] {
            let found = parse(&clip, can_merge);
            assert_eq!(labels(&found), ["270p"]);
            assert_eq!(found.formats[0].estimated_bytes, Some(10));
            assert!(found.formats[0].format_selector.contains("bv*[height=270]"));
            assert!(!found.needs_ffmpeg);
        }
    }

    #[test]
    fn labels_follow_the_shorter_side() {
        assert_eq!(label(1920, Some(1080)), "1080p");
        assert_eq!(label(4320, Some(7680)), "8K (4320p)");
        assert_eq!(label(2160, None), "4K (2160p)");
    }

    #[test]
    fn protected_and_playing_videos_are_named_as_such() {
        let found = parse(
            &json!({"is_live": true, "formats": [{"ext": "mp4", "height": 720, "has_drm": true}]}),
            true,
        );
        assert!(found.drm_protected && found.is_live && found.formats.is_empty());
        // Only one of them is protected.
        let mixed = json!({"formats": [
            {"ext": "mp4", "height": 720, "has_drm": true},
            {"ext": "mp4", "height": 480, "has_drm": "maybe"},
        ]});
        let found = parse(&mixed, true);
        assert!(!found.drm_protected);
        assert_eq!(labels(&found), ["480p"]);
    }

    #[test]
    fn the_first_video_of_a_list_is_described() {
        let list = json!({"_type": "playlist", "title": "A post", "entries": [null, page()]});
        let found = parse(&list, true);
        assert_eq!(found.title.as_deref(), Some("A title"));
        assert_eq!(found.formats.len(), 4);
        let untitled = json!({"title": "A post", "entries": [{"formats": [{"ext": "mp4"}]}]});
        assert_eq!(parse(&untitled, true).title.as_deref(), Some("A post"));
    }

    #[test]
    fn odd_values_are_left_out_and_an_odd_answer_is_an_error() {
        let odd = json!({"title": 5, "duration": -1, "formats": [
            {"ext": "../../x", "vcodec": 7, "height": 1e300, "tbr": "fast", "filesize": -4},
            {"ext": "mp4", "height": 480, "tbr": 1e300, "filesize": 1e300},
        ]});
        let found = parse(&odd, true);
        assert_eq!((found.title.as_deref(), found.duration_ms), (None, None));
        assert_eq!(labels(&found), ["480p"]);
        assert_eq!(found.formats[0].estimated_bytes, None);
        assert_eq!(parse(&json!({}), true), MediaProbeResult::default());
        for raw in ["", "null", "{\"formats\": 1}", "{\"title\": \"cut"] {
            assert!(
                matches!(
                    parse_ytdlp_probe_json(raw.as_bytes(), true),
                    Err(RunnerError::YtDlp(_))
                ),
                "{raw}"
            );
        }
    }

    #[test]
    fn a_description_over_the_limit_is_refused() {
        assert_eq!(read_description(&b"{}"[..]).expect("small"), b"{}");
        let too_large = std::io::repeat(b' ').take(MAX_PROBE_JSON_BYTES + 1);
        assert!(matches!(
            read_description(too_large),
            Err(RunnerError::YtDlp(_))
        ));
    }

    #[test]
    fn the_address_can_not_become_an_option() {
        let args =
            build_ytdlp_probe_args("https://e.test/-x?a=--exec", None, None).expect("arguments");
        assert_eq!(args[args.len() - 2..], ["--", "https://e.test/-x?a=--exec"]);
        assert!(args.windows(2).any(|w| w == ["--playlist-items", "1"]));
        for bad in ["--exec=x", "file:///etc/passwd", "", "https://e.test/\n"] {
            assert!(build_ytdlp_probe_args(bad, None, None).is_err(), "{bad:?}");
        }
    }
}
