//! Hardened `argv`-only media subprocess runner (`yt-dlp` & `FFmpeg`, `ADR-019`, `OD-4.1`, `T18`).
//!
//! - Zero shell invocation (`Command::new(exe).args(&argv)` only).
//! - `yt-dlp` ALWAYS passes `--no-config`, `--no-exec`, `--newline`, `--progress`,
//!   `--no-playlist` (unless explicitly opted in), and `--` before the validated URL.
//! - `yt-dlp` ALWAYS passes `--no-js-runtimes` and `--no-remote-components`; a JavaScript runtime
//!   is named only by the absolute path of a sidecar verified just before the start (`T47`).
//! - `yt-dlp` runs in, and unpacks itself into, a private folder of its own (`RF-4`).
//! - SponsorBlock (`--sponsorblock-remove`) defaults strictly **OFF**.
//! - Bounded line reader (`<= 16 KiB/line`) prevents stdout/stderr OOM.
//! - Process-tree termination via `dm_platform::ProcessTreeGuard` achieves `< 1 s` cancel.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::time::Duration;

use dm_platform::{ProcessTreeGuard, configure_command_process_group};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::private_temp::PrivateTempDir;
use crate::sidecars::{SidecarError, SidecarKind, SidecarManager, VerifiedSidecar};

/// Hard maximum line length retained by the subprocess progress reader (`16 KiB`).
pub const MAX_PROGRESS_LINE_BYTES: usize = 16 * 1024;
/// Hard maximum tail bytes retained from subprocess `stderr` diagnostics (`4 KiB`).
pub const MAX_STDERR_TAIL_BYTES: usize = 4 * 1024;
/// Hard maximum length for optional `yt-dlp` value flags (`format_selector`, `sponsorblock_remove`).
pub const MAX_YTDLP_OPT_BYTES: usize = 256;

/// A verified JavaScript runtime for `yt-dlp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsRuntime {
    name: &'static str,
    exe: PathBuf,
}

impl JsRuntime {
    /// Only Deno and Node, by absolute path.
    pub fn from_verified(sidecar: &VerifiedSidecar) -> Result<Self, RunnerError> {
        if !matches!(sidecar.kind, SidecarKind::Deno | SidecarKind::Node) {
            return Err(RunnerError::WrongSidecar(sidecar.kind));
        }
        let exe = without_verbatim_prefix(&sidecar.exe_path);
        if !exe.is_absolute() {
            return Err(RunnerError::InvalidOption(
                "js_runtime",
                "must be an absolute path".to_owned(),
            ));
        }
        Ok(Self {
            name: sidecar.kind.as_str(),
            exe,
        })
    }

    pub(super) fn argument(&self) -> OsString {
        let mut value = OsString::from(self.name);
        value.push(":");
        value.push(&self.exe);
        value
    }
}

/// `C:\x` instead of the `\\?\C:\x` that `canonicalize` returns on Windows, which not every program
/// accepts. Other forms are left as they are.
fn without_verbatim_prefix(path: &Path) -> PathBuf {
    path.to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':') && rest.len() < 260)
        .map_or_else(|| path.to_path_buf(), PathBuf::from)
}

/// Options controlling `yt-dlp` argument construction.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct YtDlpOptions {
    pub url: String,
    pub output_template: PathBuf,
    pub format_selector: Option<String>,
    pub allow_playlist: bool,
    pub sponsorblock_remove: Option<String>,
    pub embed_subtitles: bool,
    pub embed_chapters: bool,
    pub embed_thumbnail: bool,
    pub verified_ffmpeg: Option<PathBuf>,
    pub js_runtime: Option<JsRuntime>,
    /// Made by [`super::cookies::write_ephemeral_netscape_cookies`]. Nothing sets this yet.
    pub cookies_file: Option<PathBuf>,
    /// The only way to the network, see [`dm_net::GuardProxy`]. `None` leaves it to `yt-dlp`.
    pub proxy: Option<String>,
}

/// Options controlling locked `FFmpeg` remux & conversion recipes (`OD-4.1`, Phase 9 M9.5).
#[derive(Debug, Clone)]
pub enum FfmpegRecipe {
    /// Lossless stream copy to MP4 with web-friendly faststart moov atom.
    RemuxFaststart { src: PathBuf, dst: PathBuf },
    /// Lossless mux of video + subtitle track (`-c:s mov_text`).
    MuxSubtitles {
        video: PathBuf,
        subtitles: PathBuf,
        dst: PathBuf,
    },
    /// Lossless embed of cover thumbnail (`-disposition:v:1 attached_pic`).
    EmbedThumbnail {
        video: PathBuf,
        thumbnail: PathBuf,
        dst: PathBuf,
    },
    /// Extract audio to MP3 (`bitrate_kbps` clamped to `64..=320`).
    ExtractMp3 {
        src: PathBuf,
        dst: PathBuf,
        bitrate_kbps: u16,
    },
    /// An MP4 with 8-bit H.264, AAC and `+faststart`, which every player knows.
    ConvertMp4H264 {
        src: PathBuf,
        dst: PathBuf,
        video: H264,
        /// The sound is AAC already.
        copy_audio: bool,
    },
    /// Lossless stream-copy trim from `start_secs` for `duration_secs`. `dst` is the same kind of
    /// file as `src`.
    Trim {
        src: PathBuf,
        dst: PathBuf,
        start_secs: u64,
        duration_secs: u64,
    },
}

/// How [`FfmpegRecipe::ConvertMp4H264`] makes the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum H264 {
    /// It is H.264 already.
    Copy,
    /// `libx264` with a constant quality.
    X264,
    /// Another encoder, which only knows a size per second.
    Encoder {
        name: &'static str,
        bits_per_second: u64,
    },
}

/// Errors produced by the hardened media subprocess runner.
#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("invalid media URL (only http/https allowed): {0}")]
    InvalidUrl(String),
    #[error("invalid media runner option `{0}`: {1}")]
    InvalidOption(&'static str, String),
    #[error("wrong sidecar kind `{0:?}` for requested operation")]
    WrongSidecar(SidecarKind),
    #[error(transparent)]
    Sidecar(#[from] SidecarError),
    #[error("media job cancelled")]
    Cancelled,
    #[error("subprocess exited with {0}")]
    NonZeroExit(String),
    #[error("platform error: {0}")]
    Platform(#[from] dm_platform::PlatformError),
    #[error(
        "the system refuses to start `{0}`: its folder may be on a volume mounted with `noexec`. \
         Streams that Downdeck saves by itself need no such program"
    )]
    NotExecutable(String),
    /// `yt-dlp` ran and could not do it. The text is for the user.
    #[error("{0}")]
    YtDlp(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl RunnerError {
    pub(super) fn other(error: impl std::fmt::Display) -> Self {
        Self::Io(std::io::Error::other(error.to_string()))
    }
}

fn validate_ytdlp_value_flag(name: &'static str, raw: &str) -> Result<(), RunnerError> {
    if raw.len() > MAX_YTDLP_OPT_BYTES {
        return Err(RunnerError::InvalidOption(
            name,
            format!("exceeds {MAX_YTDLP_OPT_BYTES} bytes"),
        ));
    }
    if raw.starts_with('-') {
        return Err(RunnerError::InvalidOption(
            name,
            "must not start with '-'".to_owned(),
        ));
    }
    if raw.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(RunnerError::InvalidOption(
            name,
            "must not contain NUL or ASCII control characters".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_http_url(raw: &str) -> Result<(), RunnerError> {
    if raw.is_empty() || raw.bytes().any(|b| b <= 0x1F || b == 0x7F) {
        return Err(RunnerError::InvalidUrl("empty or control char".to_owned()));
    }
    let parsed = Url::parse(raw).map_err(|e| RunnerError::InvalidUrl(e.to_string()))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(RunnerError::InvalidUrl(format!(
            "disallowed scheme `{}`",
            parsed.scheme()
        )));
    }
    Ok(())
}

/// `--no-playlist` only decides what an address means that names a video and a playlist. The address
/// of a channel or a playlist needs the second option, or all of it is loaded.
pub(super) const ONE_VIDEO: [&str; 3] = ["--no-playlist", "--playlist-items", "1"];

/// Builds discrete hardened `argv` elements for `yt-dlp`.
pub fn build_ytdlp_args(opts: &YtDlpOptions) -> Result<Vec<OsString>, RunnerError> {
    validate_http_url(&opts.url)?;
    let mut args = vec![
        OsString::from("--no-config"),
        OsString::from("--no-exec"),
        OsString::from("--newline"),
        OsString::from("--progress"),
        OsString::from("--progress-template"),
        OsString::from(PROGRESS_TEMPLATE),
        // Makes everything else quiet, except errors.
        OsString::from("--print"),
        OsString::from(SAVED_TEMPLATE),
        // Clears the runtimes `yt-dlp` would look for by name, so it must come before the one it
        // may use.
        OsString::from("--no-js-runtimes"),
    ];
    if let Some(ref runtime) = opts.js_runtime {
        args.push(OsString::from("--js-runtimes"));
        args.push(runtime.argument());
    }
    args.push(OsString::from("--no-remote-components"));
    if let Some(ref proxy) = opts.proxy {
        args.extend(["--proxy", proxy].map(OsString::from));
    }
    if opts.allow_playlist {
        args.push(OsString::from("--yes-playlist"));
    } else {
        args.extend(ONE_VIDEO.map(OsString::from));
    }
    if let Some(ref fmt) = opts.format_selector
        && !fmt.is_empty()
    {
        validate_ytdlp_value_flag("format_selector", fmt)?;
        args.push(OsString::from("-f"));
        args.push(OsString::from(fmt));
    }
    if let Some(ref ffmpeg_exe) = opts.verified_ffmpeg {
        args.push(OsString::from("--ffmpeg-location"));
        args.push(ffmpeg_exe.as_os_str().to_os_string());
    }
    if opts.embed_subtitles {
        args.push(OsString::from("--embed-subs"));
    }
    if opts.embed_chapters {
        args.push(OsString::from("--embed-chapters"));
    }
    if opts.embed_thumbnail {
        args.push(OsString::from("--embed-thumbnail"));
    }
    if let Some(ref cookies) = opts.cookies_file {
        args.push(OsString::from("--cookies"));
        args.push(cookies.as_os_str().to_os_string());
    }
    // Strictly opt-in: NEVER added unless user explicitly configured SponsorBlock.
    if let Some(ref sb) = opts.sponsorblock_remove
        && !sb.trim().is_empty()
    {
        let trimmed = sb.trim();
        validate_ytdlp_value_flag("sponsorblock_remove", trimmed)?;
        args.push(OsString::from("--sponsorblock-remove"));
        args.push(OsString::from(trimmed));
    }
    args.push(OsString::from("-o"));
    args.push(opts.output_template.as_os_str().to_os_string());
    // Hard `--` option terminator before the untrusted URL.
    args.push(OsString::from("--"));
    args.push(OsString::from(&opts.url));
    Ok(args)
}

/// Options before a downloaded file. In truth it can be a playlist, which names other files and
/// addresses. FFmpeg would open them, and on Windows also a network share, which gets the login of
/// the user. So only kinds of files are read that hold the picture and the sound themselves.
pub(super) const ONLY_THIS_FILE: [&str; 4] = [
    "-protocol_whitelist",
    "file",
    "-format_whitelist",
    "mov,matroska,avi,flv,mpegts,mpeg,mpegvideo,mp3,aac,flac,ogg,wav,w64,asf",
];

/// Builds discrete hardened `argv` elements for the locked `FFmpeg` recipes (`OD-4.1`).
pub fn build_ffmpeg_remux_args(recipe: &FfmpegRecipe) -> Vec<OsString> {
    const FASTSTART: [&str; 2] = ["-movflags", "+faststart"];
    const COPY: [&str; 2] = ["-c", "copy"];
    const BOTH_INPUTS: [&str; 4] = ["-map", "0", "-map", "1"];
    // The picture of an H.264 video has even sides.
    const EVEN_SIDES: [&str; 2] = ["-vf", "crop=trunc(iw/2)*2:trunc(ih/2)*2"];
    match recipe {
        FfmpegRecipe::RemuxFaststart { src, dst } => {
            ffmpeg_args(&ONLY_THIS_FILE, &[src], &[&COPY, &FASTSTART], dst)
        }
        FfmpegRecipe::MuxSubtitles {
            video,
            subtitles,
            dst,
        } => ffmpeg_args(
            &ONLY_THIS_FILE,
            &[video, subtitles],
            &[&BOTH_INPUTS, &COPY, &["-c:s", "mov_text"], &FASTSTART],
            dst,
        ),
        FfmpegRecipe::EmbedThumbnail {
            video,
            thumbnail,
            dst,
        } => ffmpeg_args(
            &ONLY_THIS_FILE,
            &[video, thumbnail],
            &[&BOTH_INPUTS, &COPY, &["-disposition:v:1", "attached_pic"]],
            dst,
        ),
        FfmpegRecipe::ExtractMp3 {
            src,
            dst,
            bitrate_kbps,
        } => {
            let bitrate = format!("{}k", bitrate_kbps.clamp(&64, &320));
            let audio = ["-vn", "-c:a", "libmp3lame", "-b:a", &bitrate];
            ffmpeg_args(&ONLY_THIS_FILE, &[src], &[&audio], dst)
        }
        FfmpegRecipe::ConvertMp4H264 {
            src,
            dst,
            video,
            copy_audio,
        } => {
            // Most players cannot show H.264 with 10 bits, which a 10-bit source would give.
            const EIGHT_BITS: [&str; 2] = ["-pix_fmt", "yuv420p"];
            let bits;
            let video: Vec<&str> = match video {
                H264::Copy => vec!["-c:v", "copy"],
                H264::X264 => vec!["-c:v", "libx264", "-preset", "medium", "-crf", "20"],
                H264::Encoder {
                    name,
                    bits_per_second,
                } => {
                    bits = bits_per_second.to_string();
                    vec!["-c:v", name, "-b:v", &bits]
                }
            };
            let encoded: [&[&str]; 2] = if video == ["-c:v", "copy"] {
                [&[], &[]]
            } else {
                [&EIGHT_BITS, &EVEN_SIDES]
            };
            let audio: &[&str] = if *copy_audio {
                &["-c:a", "copy"]
            } else {
                &["-c:a", "aac", "-b:a", "192k"]
            };
            let output = [&video, encoded[0], encoded[1], audio, &FASTSTART];
            ffmpeg_args(&ONLY_THIS_FILE, &[src], &output, dst)
        }
        FfmpegRecipe::Trim {
            src,
            dst,
            start_secs,
            duration_secs,
        } => {
            let start = start_secs.to_string();
            let duration = duration_secs.max(&1).to_string();
            let before = [&ONLY_THIS_FILE[..], &["-ss", &start]].concat();
            // FFmpeg refuses this option for other kinds of files.
            let mp4 = dst.extension().is_some_and(|ext| {
                ["mp4", "m4v", "m4a", "mov"]
                    .iter()
                    .any(|known| ext.eq_ignore_ascii_case(known))
            });
            let faststart: &[&str] = if mp4 { &FASTSTART } else { &[] };
            let output = [&["-t", &duration], &COPY[..], faststart];
            ffmpeg_args(&before, &[src], &output, dst)
        }
    }
}

/// `before` applies to the first input and `output` to the result. The `--` keeps a file name that
/// starts with `-` from being an option.
fn ffmpeg_args(
    before: &[&str],
    inputs: &[&PathBuf],
    output: &[&[&str]],
    dst: &Path,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-nostdin", "-y", "-progress", "pipe:1"]
        .iter()
        .chain(before)
        .map(OsString::from)
        .collect();
    for input in inputs {
        args.push("-i".into());
        args.push(input.as_os_str().to_owned());
    }
    args.extend(output.iter().copied().flatten().map(OsString::from));
    args.push("--".into());
    args.push(dst.as_os_str().to_owned());
    args
}

/// What `yt-dlp` says while it works, in the form that [`build_ytdlp_args`] asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YtDlpReport {
    /// Bytes of the file it loads now. Picture and sound can be two files, one after the other.
    Progress { done: u64, total: Option<u64> },
    /// Where the finished file is.
    Saved(PathBuf),
}

const PROGRESS_TEMPLATE: &str = "download:downdeck-progress:%(progress.downloaded_bytes)s/\
     %(progress.total_bytes,progress.total_bytes_estimate)s";
/// As JSON, which is ASCII: `yt-dlp` writes a path in the character set of the console otherwise.
const SAVED_TEMPLATE: &str = "after_move:downdeck-saved:%(filepath)j";

/// Reads one line of output. `None` for everything that is not a report.
pub fn parse_ytdlp_report(line: &str) -> Option<YtDlpReport> {
    let line = line.trim();
    if let Some(path) = line.strip_prefix("downdeck-saved:") {
        let path: PathBuf = serde_json::from_str(path).ok()?;
        return path.is_absolute().then_some(YtDlpReport::Saved(path));
    }
    let (done, total) = line.strip_prefix("downdeck-progress:")?.split_once('/')?;
    // An estimate has decimals. An unknown value is `NA`.
    let bytes = |text: &str| text.split('.').next()?.parse::<u64>().ok();
    Some(YtDlpReport::Progress {
        done: bytes(done)?,
        total: bytes(total).filter(|total| *total > 0),
    })
}

/// The microseconds of the output that are done, from one line of `FFmpeg -progress pipe:1`.
pub fn parse_ffmpeg_progress(line: &str) -> Option<u64> {
    line.trim().strip_prefix("out_time_us=")?.parse().ok()
}

/// Reads lines from `reader`, capping each retained line at `max_bytes` bytes
/// (discarding excess bytes until `\n`) so noisy subprocesses cannot cause OOM.
pub fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut kept = Vec::new();
    let mut total_read = 0usize;
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return if total_read == 0 {
                Ok(None)
            } else {
                Ok(Some(String::from_utf8_lossy(&kept).into_owned()))
            };
        }
        if let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            let chunk = &buf[..nl];
            let space = max_bytes.saturating_sub(kept.len());
            if space > 0 {
                let take = chunk.len().min(space);
                kept.extend_from_slice(&chunk[..take]);
            }
            reader.consume(nl + 1);
            if kept.last() == Some(&b'\r') {
                kept.pop();
            }
            return Ok(Some(String::from_utf8_lossy(&kept).into_owned()));
        }
        let len = buf.len();
        let space = max_bytes.saturating_sub(kept.len());
        if space > 0 {
            let take = len.min(space);
            kept.extend_from_slice(&buf[..take]);
        }
        total_read = total_read.saturating_add(len);
        reader.consume(len);
    }
}

/// Spawns `exe` with discrete `args`, wraps the full process tree in
/// [`ProcessTreeGuard`], streams bounded stdout lines (`<= 16 KiB`), and kills
/// the entire tree promptly when `cancel` fires (`< 1 s` SLO).
pub async fn run_process_tree_with_cancel(
    exe: &Path,
    args: &[OsString],
    cancel: CancellationToken,
    on_line: mpsc::Sender<String>,
) -> Result<ExitStatus, RunnerError> {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    run_command(cmd, cancel, on_line).await
}

/// A command that runs in `temp` and also uses it for temporary files.
pub(crate) fn prepare_command(
    exe: &Path,
    args: &[OsString],
    temp: &PrivateTempDir,
    clear_env: bool,
) -> Command {
    let mut cmd = Command::new(exe);
    if clear_env {
        cmd.env_clear();
    }
    cmd.args(args).current_dir(temp.path());
    let variables: &[&str] = if cfg!(windows) {
        &["TEMP", "TMP"]
    } else {
        &["TMPDIR"]
    };
    for name in variables {
        cmd.env(name, temp.path());
    }
    cmd
}

/// A command without a private folder, for a program that writes no temporary files.
pub(super) fn prepare_plain(exe: &Path, args: &[OsString]) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    cmd
}

/// Runs `cmd` as [`run_process_tree_with_cancel`] describes.
pub(crate) async fn run_command(
    cmd: Command,
    cancel: CancellationToken,
    on_line: mpsc::Sender<String>,
) -> Result<ExitStatus, RunnerError> {
    let (status, _) = run_child(cmd, cancel, Leftovers::Keep, forward_lines(on_line)).await?;
    Ok(status)
}

/// Passes the output on, line by line, until nobody listens any more.
fn forward_lines(on_line: mpsc::Sender<String>) -> impl FnOnce(ChildStdout) + Send + 'static {
    move |out| {
        let mut reader = BufReader::new(out);
        while let Ok(Some(line)) = read_bounded_line(&mut reader, MAX_PROGRESS_LINE_BYTES) {
            if on_line.blocking_send(line).is_err() {
                break;
            }
        }
    }
}

/// What happens to programs that the ended one had started and left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leftovers {
    /// They go on where the system allows it. A hook may start an app on purpose.
    Keep,
    /// They are ended, so that they cannot hold the output open.
    End,
}

/// Runs `cmd` as a process tree of its own until it ends or `cancel` ends all of it. `read` gets the
/// output on a thread of its own; its result is `None` when it is not done soon after the program.
pub(super) async fn run_child<T: Send + 'static>(
    mut cmd: Command,
    cancel: CancellationToken,
    leftovers: Leftovers,
    read: impl FnOnce(ChildStdout) -> T + Send + 'static,
) -> Result<(ExitStatus, Option<T>), RunnerError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_command_process_group(&mut cmd);
    let mut child = cmd.spawn().map_err(|error| start_error(&cmd, error))?;
    let guard = match ProcessTreeGuard::attach(&child) {
        Ok(guard) => guard,
        Err(error) => {
            // Nothing could stop it later.
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.into());
        }
    };
    let output = child
        .stdout
        .take()
        .map(|out| tokio::task::spawn_blocking(move || read(out)));
    let errors = child
        .stderr
        .take()
        .map(|err| tokio::task::spawn_blocking(move || read_tail(err)));

    let ended = tokio::task::spawn_blocking(move || {
        let status = wait_or_cancel(&mut child, &guard, &cancel)?;
        if leftovers == Leftovers::End {
            let _ = guard.terminate_tree();
        }
        Ok::<_, RunnerError>((status, guard))
    })
    .await
    .map_err(RunnerError::other)?;

    let grace = match leftovers {
        Leftovers::Keep => Duration::from_millis(250),
        Leftovers::End => Duration::from_secs(5),
    };
    let output = finished(output, grace).await;
    let errors = finished(errors, grace).await.unwrap_or_default();
    let (status, _guard) = ended?;
    if status.success() {
        return Ok((status, output));
    }
    let errors = String::from_utf8_lossy(&errors);
    Err(RunnerError::NonZeroExit(match errors.trim() {
        "" => status.to_string(),
        text => format!("{status}: {text}"),
    }))
}

fn start_error(cmd: &Command, error: std::io::Error) -> RunnerError {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        let name = Path::new(cmd.get_program()).file_name();
        RunnerError::NotExecutable(name.unwrap_or_default().to_string_lossy().into_owned())
    } else {
        RunnerError::Io(error)
    }
}

fn wait_or_cancel(
    child: &mut Child,
    guard: &ProcessTreeGuard,
    cancel: &CancellationToken,
) -> Result<ExitStatus, RunnerError> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if cancel.is_cancelled() {
            let _ = guard.terminate_tree();
            let _ = child.wait();
            return Err(RunnerError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The last [`MAX_STDERR_TAIL_BYTES`] of `source`, read to its end.
fn read_tail(mut source: impl Read) -> Vec<u8> {
    let mut tail = Vec::new();
    let mut chunk = [0u8; 1024];
    while let Ok(n @ 1..) = source.read(&mut chunk) {
        tail.extend_from_slice(&chunk[..n]);
        let excess = tail.len().saturating_sub(MAX_STDERR_TAIL_BYTES);
        tail.drain(..excess);
    }
    tail
}

async fn finished<T>(task: Option<JoinHandle<T>>, grace: Duration) -> Option<T> {
    tokio::time::timeout(grace, task?).await.ok()?.ok()
}

/// Verifies `yt-dlp`, the JavaScript runtime and `FFmpeg` as they are on disk now, and builds the
/// command line from what was verified. The runtime and `FFmpeg` in `opts` are replaced.
pub fn prepare_ytdlp(
    sidecars: &SidecarManager,
    opts: &YtDlpOptions,
) -> Result<(PathBuf, Vec<OsString>), RunnerError> {
    let ytdlp = sidecars.verify_before_exec(SidecarKind::YtDlp)?;
    let opts = YtDlpOptions {
        js_runtime: sidecars
            .verify_js_runtime()?
            .map(|runtime| JsRuntime::from_verified(&runtime))
            .transpose()?,
        verified_ffmpeg: Some(match sidecars.verify_before_exec(SidecarKind::Ffmpeg) {
            Ok(ffmpeg) => ffmpeg.exe_path,
            // Without a location `yt-dlp` starts any `ffmpeg` in the `PATH`. With one that does not
            // exist it goes on without FFmpeg.
            Err(SidecarError::NotInstalled(_)) => sidecars.data_dir().join(NO_FFMPEG),
            Err(changed) => return Err(changed.into()),
        }),
        ..opts.clone()
    };
    Ok((ytdlp.exe_path, build_ytdlp_args(&opts)?))
}

/// Verifies the sidecars again and starts `yt-dlp` at once, in a private folder that is removed
/// when it ends, however it ends.
pub async fn run_ytdlp(
    sidecars: &SidecarManager,
    opts: &YtDlpOptions,
    cancel: CancellationToken,
    on_line: mpsc::Sender<String>,
) -> Result<(), RunnerError> {
    let opts = opts.clone();
    let command = move |manager: &SidecarManager| prepare_ytdlp(manager, &opts);
    run_in_private_folder(sidecars, &cancel, command, forward_lines(on_line)).await?;
    Ok(())
}

/// Starts the `yt-dlp` command line that `prepare` returns after it has verified the programs, and
/// returns what `read` makes of the output. Dropping the future stops the program too.
pub(super) async fn run_in_private_folder<T: Send + 'static>(
    sidecars: &SidecarManager,
    cancel: &CancellationToken,
    prepare: impl FnOnce(&SidecarManager) -> Result<(PathBuf, Vec<OsString>), RunnerError>
    + Send
    + 'static,
    read: impl FnOnce(ChildStdout) -> T + Send + 'static,
) -> Result<Option<T>, RunnerError> {
    let manager = sidecars.clone();
    let stop = cancel.child_token();
    let (command, folder) = tokio::task::spawn_blocking(move || {
        let temp = PrivateTempDir::create(manager.data_dir())?;
        let (exe, args) = prepare(&manager)?;
        let mut command = prepare_command(&exe, &args, &temp, false);
        if args.iter().any(|arg| arg == "--proxy") {
            // These name hosts that `yt-dlp` and its FFmpeg would reach without the proxy.
            command.env_remove("NO_PROXY").env_remove("no_proxy");
        }
        Ok::<_, RunnerError>((
            command,
            RunFolder {
                temp: Some(temp),
                stop,
            },
        ))
    })
    .await
    .map_err(RunnerError::other)??;
    let has_runtime = command.get_args().any(|a| a == "--js-runtimes");
    let result = run_child(command, folder.stop.clone(), Leftovers::End, read).await;
    folder.remove().await;
    result
        .map(|(_, output)| output)
        .map_err(|error| explain(error, has_runtime))
}

/// The private folder of a running program. When the run is given up, the program is stopped first
/// and the folder is removed after that.
struct RunFolder {
    temp: Option<PrivateTempDir>,
    stop: CancellationToken,
}

impl RunFolder {
    async fn remove(mut self) {
        let temp = self.temp.take();
        let _ = tokio::task::spawn_blocking(move || drop(temp)).await;
    }
}

impl Drop for RunFolder {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(temp) = self.temp.take() {
            // This waits until the program has let go of its files, which must not block a task.
            std::thread::spawn(move || drop(temp));
        }
    }
}

/// The reason that `yt-dlp` gave, without what only its developers need.
fn explain(error: RunnerError, has_runtime: bool) -> RunnerError {
    let RunnerError::NonZeroExit(text) = error else {
        return error;
    };
    let reason = text
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("ERROR:"))
        .unwrap_or(&text);
    let reason = reason.split("; please report this issue").next();
    let reason = reason.unwrap_or_default().trim();
    RunnerError::YtDlp(if !has_runtime && text.contains("JavaScript runtime") {
        format!("{NO_RUNTIME_HINT} ({reason})")
    } else {
        format!("yt-dlp could not load this: {reason}")
    })
}

/// Name of a file that never exists.
const NO_FFMPEG: &str = "no-approved-ffmpeg";

const NO_RUNTIME_HINT: &str = "This site needs a JavaScript runtime: install Deno, or approve a \
     local Deno or Node, in Settings under Media & Sidecars";

/// Runs a verified `FFmpeg` with one of the recipes. [`parse_ffmpeg_progress`] reads its lines.
pub async fn run_ffmpeg_remux(
    verified: &VerifiedSidecar,
    recipe: &FfmpegRecipe,
    cancel: CancellationToken,
    on_line: mpsc::Sender<String>,
) -> Result<ExitStatus, RunnerError> {
    if verified.kind != SidecarKind::Ffmpeg {
        return Err(RunnerError::WrongSidecar(verified.kind));
    }
    let args = build_ffmpeg_remux_args(recipe);
    run_process_tree_with_cancel(&verified.exe_path, &args, cancel, on_line).await
}
