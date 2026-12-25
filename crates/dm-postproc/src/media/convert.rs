//! What `FFmpeg` says about a file, and how its picture becomes H.264. A build without GPL parts has
//! no `libx264`, so the encoder is chosen from those that the installed program has.

use std::ffi::OsString;
use std::io::Read as _;
use std::path::Path;

use tokio_util::sync::CancellationToken;

use super::runner::{
    FfmpegRecipe, H264, Leftovers, ONLY_THIS_FILE, RunnerError, prepare_plain, run_child,
};
use crate::sidecars::VerifiedSidecar;

/// The best one first. The last one is a part of Windows.
const H264_ENCODERS: [&str; 4] = ["libx264", "libopenh264", "h264_videotoolbox", "h264_mf"];
/// The list of encoders is about 20 KiB long.
const MAX_ENCODER_LIST_BYTES: u64 = 1024 * 1024;

/// What a video or sound file contains, as far as `FFmpeg` says it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaInfo {
    pub duration_secs: Option<u64>,
    pub video: Option<VideoInfo>,
    /// Name of the first sound format.
    pub audio: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoInfo {
    pub codec: String,
    pub pixel_format: String,
    pub size: Option<(u32, u32)>,
}

/// Reads what `ffmpeg -i` prints about its input.
#[must_use]
pub fn parse_media_info(text: &str) -> MediaInfo {
    let mut info = MediaInfo::default();
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("Duration: ") {
            info.duration_secs = info.duration_secs.or_else(|| seconds(rest));
        } else if line.starts_with("Stream #") {
            if let Some((_, video)) = line.split_once(" Video: ") {
                info.video.get_or_insert_with(|| video_info(video));
            } else if let Some((_, audio)) = line.split_once(" Audio: ") {
                info.audio.get_or_insert_with(|| first_word(audio));
            }
        }
    }
    info
}

fn first_word(text: &str) -> String {
    let end = text.find([' ', ',', '(']).unwrap_or(text.len());
    text[..end].to_owned()
}

/// `00:01:02.50, start: …`. An unknown duration is `N/A`.
fn seconds(text: &str) -> Option<u64> {
    let clock = text.split([',', '.']).next()?;
    clock.split(':').try_fold(0u64, |sum, part| {
        sum.checked_mul(60)?.checked_add(part.parse().ok()?)
    })
}

fn video_info(text: &str) -> VideoInfo {
    let mut parts = text.split(", ");
    let codec = parts.next().map(first_word).unwrap_or_default();
    let pixel_format = parts.next().map(first_word).unwrap_or_default();
    let size = parts.find_map(|part| {
        let (width, height) = part.split(' ').next()?.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    });
    VideoInfo {
        codec,
        pixel_format,
        size,
    }
}

/// The best H.264 encoder in the output of `ffmpeg -encoders`.
#[must_use]
pub fn pick_h264_encoder(list: &str) -> Option<&'static str> {
    H264_ENCODERS.into_iter().find(|name| {
        list.lines()
            .any(|line| line.split_whitespace().nth(1) == Some(name))
    })
}

/// About 6 Mbit/s for 1920 × 1080, for encoders that cannot be told a quality.
fn bits_per_second((width, height): (u32, u32)) -> u64 {
    (u64::from(width) * u64::from(height) * 3).clamp(800_000, 40_000_000)
}

/// Asks `FFmpeg` what `file` is.
pub async fn inspect_media(
    ffmpeg: &VerifiedSidecar,
    file: &Path,
    cancel: CancellationToken,
) -> Result<MediaInfo, RunnerError> {
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner"]
        .iter()
        .chain(&ONLY_THIS_FILE)
        .map(OsString::from)
        .collect();
    args.extend(["-i".into(), file.as_os_str().to_owned()]);
    let command = prepare_plain(&ffmpeg.exe_path, &args);
    // It always ends with an error, because it gets no file to write.
    match run_child(command, cancel, Leftovers::End, drop).await {
        Ok(_) => Ok(MediaInfo::default()),
        Err(RunnerError::NonZeroExit(text)) => Ok(parse_media_info(&text)),
        Err(error) => Err(error),
    }
}

/// How `ffmpeg` can make an MP4 for every player from a file with this content: what fits already is
/// copied. `None` when the program has no encoder for it.
pub async fn plan_mp4(
    ffmpeg: &VerifiedSidecar,
    info: &MediaInfo,
    src: &Path,
    dst: &Path,
    cancel: CancellationToken,
) -> Result<Option<FfmpegRecipe>, RunnerError> {
    let video = info.video.clone().unwrap_or_default();
    // Most players cannot show H.264 with 10 bits.
    let video = if video.codec == "h264" && video.pixel_format == "yuv420p" {
        H264::Copy
    } else {
        let args = ["-hide_banner", "-encoders"].map(OsString::from);
        let command = prepare_plain(&ffmpeg.exe_path, &args);
        let (_, list) = run_child(command, cancel, Leftovers::End, |out| {
            let mut list = Vec::new();
            let _ = out.take(MAX_ENCODER_LIST_BYTES).read_to_end(&mut list);
            list
        })
        .await?;
        let list = list.unwrap_or_default();
        match pick_h264_encoder(&String::from_utf8_lossy(&list)) {
            Some("libx264") => H264::X264,
            Some(name) => H264::Encoder {
                name,
                bits_per_second: bits_per_second(video.size.unwrap_or((1920, 1080))),
            },
            None => return Ok(None),
        }
    };
    Ok(Some(FfmpegRecipe::ConvertMp4H264 {
        src: src.to_owned(),
        dst: dst.to_owned(),
        video,
        copy_audio: info.audio.as_deref() == Some("aac"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABOUT: &str = "Input #0, matroska,webm, from 'a.webm':
  Metadata:
    title           : a Video: h264, yuv420p, 1x1
  Duration: 01:02:03.52, start: -0.007000, bitrate: 1234 kb/s
  Stream #0:0(eng): Video: vp9 (Profile 0), yuv420p(tv, bt709, progressive), 1280x720 [SAR 1:1 DAR 16:9], 30 fps
  Stream #0:1(eng): Audio: opus, 48000 Hz, stereo, fltp (default)
  Stream #0:2: Video: mjpeg (Baseline), yuvj420p(pc, bt470bg/unknown/unknown), 480x360, 90k tbr (attached pic)
At least one output file must be specified";

    #[test]
    fn the_answer_of_ffmpeg_is_read() {
        let info = parse_media_info(ABOUT);
        assert_eq!(info.duration_secs, Some(3723));
        assert_eq!(info.audio.as_deref(), Some("opus"));
        let video = info.video.unwrap_or_default();
        assert_eq!(
            (video.codec.as_str(), video.size),
            ("vp9", Some((1280, 720)))
        );
        assert_eq!(video.pixel_format, "yuv420p");

        let mp4 = "Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p, 640x360";
        let video = parse_media_info(mp4).video.unwrap_or_default();
        assert_eq!(
            (video.codec.as_str(), video.size),
            ("h264", Some((640, 360)))
        );
        let unknown = parse_media_info("Duration: N/A, bitrate: N/A\nnot a stream");
        assert_eq!(unknown, MediaInfo::default());
    }

    #[test]
    fn the_best_encoder_that_there_is() {
        let list = " V....D h264_mf              H264 via MediaFoundation (codec h264)\n \
             V....D libopenh264          OpenH264 (codec h264)\n A....D aac                  AAC";
        assert_eq!(pick_h264_encoder(list), Some("libopenh264"));
        assert_eq!(
            pick_h264_encoder(" V....D libx264rgb x\n V....D mpeg4 y"),
            None
        );
        assert_eq!(bits_per_second((1920, 1080)), 6_220_800);
        assert_eq!(bits_per_second((16, 16)), 800_000);
    }
}
