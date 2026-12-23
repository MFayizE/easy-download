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
}

/// Options controlling lossless `FFmpeg` remux recipes (`OD-4.1`).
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
         Streams that EASY DOWNLOAD saves by itself need no such program"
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
