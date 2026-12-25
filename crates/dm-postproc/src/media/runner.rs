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
use std::process::{Command, ExitStatus, Stdio};

use dm_platform::{ProcessTreeGuard, configure_command_process_group};
use tokio::sync::mpsc;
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

/// Structured progress emitted by `yt-dlp` or `FFmpeg`.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaProgress {
    Percent { percent: f32, raw_line: String },
    OutTimeUs { microseconds: u64 },
    Line(String),
}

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

    fn argument(&self) -> OsString {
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
    /// Ephemeral Netscape `cookies.txt` inside the job's [`PrivateTempDir`] (wiped on exit).
    pub cookies_file: Option<PathBuf>,
}

/// One consented browser cookie written to an ephemeral Netscape `cookies.txt` for `yt-dlp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetscapeCookie {
    pub domain: String,
    pub include_subdomains: bool,
    pub path: String,
    pub secure: bool,
    pub expires: u64,
    pub name: String,
    pub value: String,
}

/// Writes consented cookies to an ephemeral `cookies.txt` inside `temp` (automatically deleted
/// when `temp` is dropped at job exit).
pub fn write_ephemeral_netscape_cookies(
    temp: &PrivateTempDir,
    cookies: &[NetscapeCookie],
) -> Result<PathBuf, RunnerError> {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for c in cookies {
        if [c.domain.as_str(), c.path.as_str(), c.name.as_str(), c.value.as_str()]
            .iter()
            .any(|s| s.bytes().any(|b| b <= 0x1F || b == 0x7F))
        {
            return Err(RunnerError::InvalidOption(
                "cookies",
                "cookie fields must not contain control characters".to_owned(),
            ));
        }
        let flag = if c.include_subdomains { "TRUE" } else { "FALSE" };
        let sec = if c.secure { "TRUE" } else { "FALSE" };
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            c.domain, flag, c.path, sec, c.expires, c.name, c.value
        ));
    }
    let path = temp.path().join("cookies.txt");
    std::fs::write(&path, out)?;
    Ok(path)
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
    /// Transcode to broadly compatible H.264/AAC MP4 with `+faststart`.
    ConvertMp4H264 { src: PathBuf, dst: PathBuf },
    /// Lossless stream-copy trim from `start_secs` for `duration_secs`.
    Trim {
        src: PathBuf,
        dst: PathBuf,
        start_secs: u64,
        duration_secs: u64,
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
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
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

fn validate_http_url(raw: &str) -> Result<(), RunnerError> {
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

/// Builds discrete hardened `argv` elements for `yt-dlp`.
pub fn build_ytdlp_args(opts: &YtDlpOptions) -> Result<Vec<OsString>, RunnerError> {
    validate_http_url(&opts.url)?;
    let mut args = vec![
        OsString::from("--no-config"),
        OsString::from("--no-exec"),
        OsString::from("--newline"),
        OsString::from("--progress"),
        // Clears the runtimes `yt-dlp` would look for by name, so it must come before the one it
        // may use.
        OsString::from("--no-js-runtimes"),
    ];
    if let Some(ref runtime) = opts.js_runtime {
        args.push(OsString::from("--js-runtimes"));
        args.push(runtime.argument());
    }
    args.push(OsString::from("--no-remote-components"));
    if opts.allow_playlist {
        args.push(OsString::from("--yes-playlist"));
    } else {
        args.push(OsString::from("--no-playlist"));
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

/// Builds discrete hardened `argv` elements for locked lossless `FFmpeg` recipes (`OD-4.1`).
pub fn build_ffmpeg_remux_args(recipe: &FfmpegRecipe) -> Vec<OsString> {
    match recipe {
        FfmpegRecipe::RemuxFaststart { src, dst } => vec![
            OsString::from("-nostdin"),
            OsString::from("-y"),
            OsString::from("-progress"),
            OsString::from("pipe:1"),
            OsString::from("-i"),
            src.as_os_str().to_os_string(),
            OsString::from("-c"),
            OsString::from("copy"),
            OsString::from("-movflags"),
            OsString::from("+faststart"),
            OsString::from("--"),
            dst.as_os_str().to_os_string(),
        ],
        FfmpegRecipe::MuxSubtitles {
            video,
            subtitles,
            dst,
        } => vec![
            OsString::from("-nostdin"),
            OsString::from("-y"),
            OsString::from("-progress"),
            OsString::from("pipe:1"),
            OsString::from("-i"),
            video.as_os_str().to_os_string(),
            OsString::from("-i"),
            subtitles.as_os_str().to_os_string(),
            OsString::from("-map"),
            OsString::from("0"),
            OsString::from("-map"),
            OsString::from("1"),
            OsString::from("-c"),
            OsString::from("copy"),
            OsString::from("-c:s"),
            OsString::from("mov_text"),
            OsString::from("-movflags"),
            OsString::from("+faststart"),
            OsString::from("--"),
            dst.as_os_str().to_os_string(),
        ],
        FfmpegRecipe::EmbedThumbnail {
            video,
            thumbnail,
            dst,
        } => vec![
            OsString::from("-nostdin"),
            OsString::from("-y"),
            OsString::from("-progress"),
            OsString::from("pipe:1"),
            OsString::from("-i"),
            video.as_os_str().to_os_string(),
            OsString::from("-i"),
            thumbnail.as_os_str().to_os_string(),
            OsString::from("-map"),
            OsString::from("0"),
            OsString::from("-map"),
            OsString::from("1"),
            OsString::from("-c"),
            OsString::from("copy"),
            OsString::from("-disposition:v:1"),
            OsString::from("attached_pic"),
            OsString::from("--"),
            dst.as_os_str().to_os_string(),
        ],
        FfmpegRecipe::ExtractMp3 {
            src,
            dst,
            bitrate_kbps,
        } => {
            let kbps = (*bitrate_kbps).clamp(64, 320);
            vec![
                OsString::from("-nostdin"),
                OsString::from("-y"),
                OsString::from("-progress"),
                OsString::from("pipe:1"),
                OsString::from("-i"),
                src.as_os_str().to_os_string(),
                OsString::from("-vn"),
                OsString::from("-c:a"),
                OsString::from("libmp3lame"),
                OsString::from("-b:a"),
                OsString::from(format!("{kbps}k")),
                OsString::from("--"),
                dst.as_os_str().to_os_string(),
            ]
        }
        FfmpegRecipe::ConvertMp4H264 { src, dst } => vec![
            OsString::from("-nostdin"),
            OsString::from("-y"),
            OsString::from("-progress"),
            OsString::from("pipe:1"),
            OsString::from("-i"),
            src.as_os_str().to_os_string(),
            OsString::from("-c:v"),
            OsString::from("libx264"),
            OsString::from("-preset"),
            OsString::from("medium"),
            OsString::from("-crf"),
            OsString::from("20"),
            OsString::from("-c:a"),
            OsString::from("aac"),
            OsString::from("-b:a"),
            OsString::from("192k"),
            OsString::from("-movflags"),
            OsString::from("+faststart"),
            OsString::from("--"),
            dst.as_os_str().to_os_string(),
        ],
        FfmpegRecipe::Trim {
            src,
            dst,
            start_secs,
            duration_secs,
        } => vec![
            OsString::from("-nostdin"),
            OsString::from("-y"),
            OsString::from("-progress"),
            OsString::from("pipe:1"),
            OsString::from("-ss"),
            OsString::from(start_secs.to_string()),
            OsString::from("-i"),
            src.as_os_str().to_os_string(),
            OsString::from("-t"),
            OsString::from((*duration_secs).max(1).to_string()),
            OsString::from("-c"),
            OsString::from("copy"),
            OsString::from("-movflags"),
            OsString::from("+faststart"),
            OsString::from("--"),
            dst.as_os_str().to_os_string(),
        ],
    }
}

/// Parses a single `yt-dlp` `--newline --progress` line into structured progress.
pub fn parse_ytdlp_progress(line: &str) -> Option<MediaProgress> {
    let rest = line.trim().strip_prefix("[download]")?.trim();
    let pct_token = rest.split_whitespace().next()?;
    let num = pct_token.strip_suffix('%')?;
    let percent = num.parse::<f32>().ok()?;
    if percent.is_finite() && (0.0..=100.0).contains(&percent) {
        Some(MediaProgress::Percent {
            percent,
            raw_line: line.chars().take(256).collect(),
        })
    } else {
        None
    }
}

/// Parses a single `FFmpeg` `-progress pipe:1` line (`out_time_us=...`).
pub fn parse_ffmpeg_progress(line: &str) -> Option<MediaProgress> {
    let val = line.trim().strip_prefix("out_time_us=")?;
    let microseconds = val.parse::<u64>().ok()?;
    Some(MediaProgress::OutTimeUs { microseconds })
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

/// Runs `cmd` as [`run_process_tree_with_cancel`] describes.
pub(crate) async fn run_command(
    mut cmd: Command,
    cancel: CancellationToken,
    on_line: mpsc::Sender<String>,
) -> Result<ExitStatus, RunnerError> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_command_process_group(&mut cmd);

    let mut child = cmd.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            let name = Path::new(cmd.get_program()).file_name();
            RunnerError::NotExecutable(name.unwrap_or_default().to_string_lossy().into_owned())
        } else {
            RunnerError::Io(error)
        }
    })?;
    let guard = ProcessTreeGuard::attach(&child)?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let reader_task = stdout.map(|out| {
        tokio::task::spawn_blocking(move || {
            let mut br = BufReader::new(out);
            while let Ok(Some(line)) = read_bounded_line(&mut br, MAX_PROGRESS_LINE_BYTES) {
                if on_line.blocking_send(line).is_err() {
                    break;
                }
            }
        })
    });

    let stderr_task = stderr.map(|mut err| {
        tokio::task::spawn_blocking(move || {
            let mut tail = Vec::new();
            let mut buf = [0u8; 1024];
            while let Ok(n) = err.read(&mut buf) {
                if n == 0 {
                    break;
                }
                tail.extend_from_slice(&buf[..n]);
                if tail.len() > MAX_STDERR_TAIL_BYTES {
                    let drop = tail.len() - MAX_STDERR_TAIL_BYTES;
                    tail.drain(..drop);
                }
            }
            tail
        })
    });

    let wait_task = tokio::task::spawn_blocking(move || {
        // Keep guard alive alongside child handle via poll loop.
        let _ = &guard;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok((status, guard)),
                Ok(None) => {
                    if cancel.is_cancelled() {
                        let _ = guard.terminate_tree();
                        let _ = child.wait();
                        return Err(RunnerError::Cancelled);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(e) => return Err(RunnerError::Io(e)),
            }
        }
    });

    let result = wait_task
        .await
        .map_err(|e| RunnerError::Io(std::io::Error::other(e.to_string())))?;

    if let Some(rt) = reader_task {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(250), rt).await;
    }
    let stderr_tail = if let Some(st) = stderr_task {
        tokio::time::timeout(std::time::Duration::from_millis(250), st)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    match result {
        Ok((status, _guard)) => {
            if status.success() {
                Ok(status)
            } else {
                let diag = String::from_utf8_lossy(&stderr_tail).trim().to_owned();
                if diag.is_empty() {
                    Err(RunnerError::NonZeroExit(status.to_string()))
                } else {
                    Err(RunnerError::NonZeroExit(format!("{status}: {diag}")))
                }
            }
        }
        Err(e) => Err(e),
    }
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
) -> Result<ExitStatus, RunnerError> {
    let (manager, options) = (sidecars.clone(), opts.clone());
    let stop = cancel.child_token();
    // Dropping this future must stop the program too, before its folder is removed.
    let stop_on_return = stop.clone().drop_guard();
    let (exe, args, temp) = tokio::task::spawn_blocking(move || {
        let temp = PrivateTempDir::create(manager.data_dir())?;
        let (exe, args) = prepare_ytdlp(&manager, &options)?;
        Ok::<_, RunnerError>((exe, args, temp))
    })
    .await
    .map_err(|e| RunnerError::Io(std::io::Error::other(e.to_string())))??;
    let has_runtime = args.iter().any(|a| a == "--js-runtimes");
    let command = prepare_command(&exe, &args, &temp, false);
    let result = run_command(command, stop, on_line).await;
    drop(stop_on_return);
    let _ = tokio::task::spawn_blocking(move || drop(temp)).await;
    match result {
        Err(RunnerError::NonZeroExit(message))
            if !has_runtime && message.contains("JavaScript runtime") =>
        {
            Err(RunnerError::NonZeroExit(format!(
                "{NO_RUNTIME_HINT} ({message})"
            )))
        }
        other => other,
    }
}

/// Name of a file that never exists.
const NO_FFMPEG: &str = "no-approved-ffmpeg";

const NO_RUNTIME_HINT: &str = "this site needs a JavaScript runtime: install Deno, or approve a \
     local Deno or Node, in Settings under Media & Sidecars";

/// Maximum JSON bytes read from `yt-dlp --dump-single-json` (`4 MiB`).
pub const MAX_PROBE_JSON_BYTES: usize = 4 * 1024 * 1024;

/// One human-friendly quality choice returned by [`probe_ytdlp_formats`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaProbeFormat {
    pub label: String,
    pub resolution: Option<String>,
    pub ext: String,
    pub format_selector: String,
    pub estimated_bytes: Option<u64>,
    pub bandwidth: Option<u64>,
    pub audio_only: bool,
}

/// Structured result of probing a video page with `yt-dlp --dump-single-json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaProbeResult {
    pub title: Option<String>,
    pub duration_ms: Option<u64>,
    pub is_live: bool,
    pub drm_protected: bool,
    pub formats: Vec<MediaProbeFormat>,
}

/// Builds hardened `argv` for `yt-dlp --dump-single-json` (metadata only, no download).
pub fn build_ytdlp_probe_args(
    url: &str,
    js_runtime: Option<&JsRuntime>,
) -> Result<Vec<OsString>, RunnerError> {
    validate_http_url(url)?;
    let mut args = vec![
        OsString::from("--no-config"),
        OsString::from("--no-exec"),
        OsString::from("--no-playlist"),
        OsString::from("--skip-download"),
        OsString::from("--dump-single-json"),
        OsString::from("--no-warnings"),
        OsString::from("--no-js-runtimes"),
    ];
    if let Some(runtime) = js_runtime {
        args.push(OsString::from("--js-runtimes"));
        args.push(runtime.argument());
    }
    args.push(OsString::from("--no-remote-components"));
    args.push(OsString::from("--"));
    args.push(OsString::from(url));
    Ok(args)
}

fn format_bytes_estimate(fmt: &serde_json::Value, duration_secs: Option<f64>) -> Option<u64> {
    if let Some(sz) = fmt
        .get("filesize")
        .and_then(serde_json::Value::as_u64)
        .filter(|&v| v > 0)
    {
        return Some(sz);
    }
    if let Some(sz) = fmt
        .get("filesize_approx")
        .and_then(serde_json::Value::as_u64)
        .filter(|&v| v > 0)
    {
        return Some(sz);
    }
    let tbr = fmt
        .get("tbr")
        .or_else(|| fmt.get("vbr"))
        .or_else(|| fmt.get("abr"))
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)?;
    let dur = duration_secs.filter(|d| d.is_finite() && *d > 0.0)?;
    let est = (tbr * 1000.0 / 8.0) * dur;
    if est.is_finite() && est > 0.0 && est < (u64::MAX as f64) {
        Some(est as u64)
    } else {
        None
    }
}

/// Parses `yt-dlp --dump-single-json` output into deduplicated, highest-first quality options.
pub fn parse_ytdlp_probe_json(raw: &[u8]) -> Result<MediaProbeResult, RunnerError> {
    let val: serde_json::Value = serde_json::from_slice(raw)
        .map_err(|e| RunnerError::NonZeroExit(format!("invalid yt-dlp metadata JSON: {e}")))?;
    let title = val
        .get("title")
        .and_then(serde_json::Value::as_str)
        .map(|s| {
            s.chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect::<String>()
                .trim()
                .to_owned()
        })
        .filter(|s| !s.is_empty());
    let duration_secs = val
        .get("duration")
        .and_then(serde_json::Value::as_f64)
        .filter(|d| d.is_finite() && *d >= 0.0);
    let duration_ms = duration_secs.map(|d| (d * 1000.0) as u64);
    let is_live = val
        .get("is_live")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    let Some(formats_arr) = val.get("formats").and_then(serde_json::Value::as_array) else {
        return Ok(MediaProbeResult {
            title,
            duration_ms,
            is_live,
            drm_protected: false,
            formats: Vec::new(),
        });
    };

    let mut saw_drm = false;
    let mut best_audio_bytes: Option<u64> = None;
    let mut best_audio_bw: Option<u64> = None;
    let mut best_audio_ext = "M4A".to_owned();
    let mut best_audio_score: u64 = 0;

    // Height -> (score, has_audio, bytes, bandwidth, width)
    let mut by_height: std::collections::BTreeMap<u32, (u64, bool, Option<u64>, Option<u64>, Option<u32>)> =
        std::collections::BTreeMap::new();

    for fmt in formats_arr {
        if fmt
            .get("has_drm")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
        {
            saw_drm = true;
            continue;
        }
        let vcodec = fmt
            .get("vcodec")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("none");
        let acodec = fmt
            .get("acodec")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("none");
        let ext = fmt
            .get("ext")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let bytes = format_bytes_estimate(fmt, duration_secs);
        let tbr_bps = fmt
            .get("tbr")
            .or_else(|| fmt.get("vbr"))
            .or_else(|| fmt.get("abr"))
            .and_then(serde_json::Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| (v * 1000.0) as u64);

        // Audio-only track
        if vcodec == "none" && acodec != "none" {
            let ext_bonus = if ext.eq_ignore_ascii_case("m4a") { 10_000_000 } else { 0 };
            let score = ext_bonus + tbr_bps.unwrap_or(0);
            if score >= best_audio_score {
                best_audio_score = score;
                best_audio_bytes = bytes;
                best_audio_bw = tbr_bps;
                if !ext.is_empty() && ext.len() <= 8 {
                    best_audio_ext = ext.to_ascii_uppercase();
                }
            }
            continue;
        }

        // Video track (either muxed or adaptive video-only)
        let Some(height) = fmt
            .get("height")
            .and_then(serde_json::Value::as_u64)
            .and_then(|h| u32::try_from(h).ok())
            .filter(|&h| h >= 144 && h <= 8640)
        else {
            continue;
        };
        if vcodec == "none" {
            continue;
        }
        let width = fmt
            .get("width")
            .and_then(serde_json::Value::as_u64)
            .and_then(|w| u32::try_from(w).ok());
        let has_audio = acodec != "none";
        let mp4_bonus = if ext.eq_ignore_ascii_case("mp4") { 100_000_000 } else { 0 };
        let score = mp4_bonus + tbr_bps.unwrap_or(0);
        let replace = by_height
            .get(&height)
            .is_none_or(|prev| score > prev.0);
        if replace {
            by_height.insert(height, (score, has_audio, bytes, tbr_bps, width));
        }
    }

    if by_height.is_empty() && best_audio_score == 0 && saw_drm {
        return Ok(MediaProbeResult {
            title,
            duration_ms,
            is_live,
            drm_protected: true,
            formats: Vec::new(),
        });
    }

    let mut formats = Vec::new();
    for (height, (_score, has_audio, bytes, bw, width)) in by_height.into_iter().rev().take(12) {
        let total_bytes = match (bytes, has_audio, best_audio_bytes) {
            (Some(v), false, Some(a)) => Some(v.saturating_add(a)),
            (Some(v), _, _) => Some(v),
            _ => None,
        };
        let label = if height >= 2160 {
            format!("4K ({height}p)")
        } else {
            format!("{height}p")
        };
        let resolution = Some(match width {
            Some(w) if w > 0 => format!("{w}x{height}"),
            _ => format!("{height}p"),
        });
        formats.push(MediaProbeFormat {
            label,
            resolution,
            ext: "MP4".to_owned(),
            format_selector: format!(
                "bestvideo[height<={height}][ext=mp4]+bestaudio[ext=m4a]/bestvideo[height<={height}]+bestaudio/best[height<={height}]"
            ),
            estimated_bytes: total_bytes,
            bandwidth: bw,
            audio_only: false,
        });
    }

    if best_audio_score > 0 || !formats.is_empty() {
        formats.push(MediaProbeFormat {
            label: "Audio only".to_owned(),
            resolution: None,
            ext: best_audio_ext,
            format_selector: "bestaudio[ext=m4a]/bestaudio/best".to_owned(),
            estimated_bytes: best_audio_bytes,
            bandwidth: best_audio_bw,
            audio_only: true,
        });
    }

    Ok(MediaProbeResult {
        title,
        duration_ms,
        is_live,
        drm_protected: false,
        formats,
    })
}

/// Probes available video/audio qualities for a page URL using verified `yt-dlp --dump-single-json`.
pub async fn probe_ytdlp_formats(
    sidecars: &SidecarManager,
    url: &str,
    cancel: CancellationToken,
) -> Result<MediaProbeResult, RunnerError> {
    let manager = sidecars.clone();
    let url_owned = url.to_owned();
    let stop = cancel.child_token();
    let stop_on_return = stop.clone().drop_guard();

    let (exe, args, temp) = tokio::task::spawn_blocking(move || {
        let ytdlp = manager.verify_before_exec(SidecarKind::YtDlp)?;
        let js_runtime = manager
            .verify_js_runtime()?
            .map(|r| JsRuntime::from_verified(&r))
            .transpose()?;
        let args = build_ytdlp_probe_args(&url_owned, js_runtime.as_ref())?;
        let temp = PrivateTempDir::create(manager.data_dir())?;
        Ok::<_, RunnerError>((ytdlp.exe_path, args, temp))
    })
    .await
    .map_err(|e| RunnerError::Io(std::io::Error::other(e.to_string())))??;

    let mut cmd = prepare_command(&exe, &args, &temp, false);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_command_process_group(&mut cmd);

    let mut child = cmd.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            let name = Path::new(cmd.get_program()).file_name();
            RunnerError::NotExecutable(name.unwrap_or_default().to_string_lossy().into_owned())
        } else {
            RunnerError::Io(error)
        }
    })?;
    let guard = ProcessTreeGuard::attach(&child)?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let stdout_task = stdout.map(|mut out| {
        tokio::task::spawn_blocking(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            while let Ok(n) = out.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                let space = MAX_PROBE_JSON_BYTES.saturating_sub(buf.len());
                if space > 0 {
                    buf.extend_from_slice(&chunk[..n.min(space)]);
                }
            }
            buf
        })
    });
    let stderr_task = stderr.map(|mut err| {
        tokio::task::spawn_blocking(move || {
            let mut tail = Vec::new();
            let mut chunk = [0u8; 1024];
            while let Ok(n) = err.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                tail.extend_from_slice(&chunk[..n]);
                if tail.len() > MAX_STDERR_TAIL_BYTES {
                    let excess = tail.len() - MAX_STDERR_TAIL_BYTES;
                    tail.drain(..excess);
                }
            }
            String::from_utf8_lossy(&tail).into_owned()
        })
    });

    let stop_wait = stop.clone();
    let wait_res = tokio::task::spawn_blocking(move || {
        let _ = &guard;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok((status, guard)),
                Ok(None) => {
                    if stop_wait.is_cancelled() {
                        let _ = guard.terminate_tree();
                        let _ = child.wait();
                        return Err(RunnerError::Cancelled);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(e) => return Err(RunnerError::Io(e)),
            }
        }
    })
    .await
    .map_err(|e| RunnerError::Io(std::io::Error::other(e.to_string())))?;

    drop(stop_on_return);
    let out_bytes = match stdout_task {
        Some(t) => t.await.unwrap_or_default(),
        None => Vec::new(),
    };
    let err_tail = match stderr_task {
        Some(t) => t.await.unwrap_or_default(),
        None => String::new(),
    };
    let _ = tokio::task::spawn_blocking(move || drop(temp)).await;

    let (status, _guard) = wait_res?;
    if !status.success() {
        let detail = err_tail.trim();
        let msg = if detail.is_empty() {
            format!("exit status {status}")
        } else {
            detail.to_owned()
        };
        return Err(RunnerError::NonZeroExit(msg));
    }

    parse_ytdlp_probe_json(&out_bytes)
}

/// Convenience helper invoking a verified `FFmpeg` sidecar with lossless recipes.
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

// Keep Read imported strictly where needed.
#[allow(dead_code)]
fn _assert_read_trait<R: Read>() {}
