//! How `yt-dlp` is started (`T47`, `RF-4`). One test, because it changes the working directory of
//! the test process and starts scripts it has just written.
//!
//! The stand-in `yt-dlp` reports its arguments, working directory and temporary folder. The planted
//! `deno` and `ffmpeg` write a marker when something starts them by name, which is what the real
//! `yt-dlp` does when it is left to look for them. They are in the working directory and in the
//! `PATH`, so the test runs itself again with that `PATH`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use dm_postproc::media::runner::{RunnerError, YtDlpOptions, prepare_ytdlp, run_ytdlp};
use dm_postproc::sidecars::{SidecarError, SidecarKind, SidecarManager, SidecarVariant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Reports, starts `deno` by name if it was not told to use none, then does what the URL says.
#[cfg(windows)]
const YTDLP: &str = "@echo off\r\n\
    echo CWD=%CD%\r\n\
    echo TEMP=%TEMP%\r\n\
    set RUNTIMES=search\r\n\
    set FFMPEG=search\r\n\
    :next\r\n\
    if \"%~1\"==\"\" goto done\r\n\
    echo ARG=%~1\r\n\
    if \"%~1\"==\"--no-js-runtimes\" set RUNTIMES=\r\n\
    if \"%~1\"==\"--ffmpeg-location\" set FFMPEG=\r\n\
    set LAST=%~1\r\n\
    shift\r\n\
    goto next\r\n\
    :done\r\n\
    if defined RUNTIMES call deno.cmd\r\n\
    if defined FFMPEG call ffmpeg.cmd\r\n\
    echo x> \"%TEMP%\\unpacked\"\r\n\
    if \"%LAST%\"==\"https://e.test/fail\" (echo No supported JavaScript runtime could be found 1>&2 & exit 3)\r\n\
    if \"%LAST%\"==\"https://e.test/hang\" ping -n 60 127.0.0.1 >nul\r\n";
#[cfg(not(windows))]
const YTDLP: &str = "#!/bin/sh\n\
    echo \"CWD=$(pwd -P)\"\n\
    echo \"TEMP=$TMPDIR\"\n\
    runtimes=search\n\
    ffmpeg=search\n\
    for arg in \"$@\"; do\n\
      echo \"ARG=$arg\"\n\
      [ \"$arg\" = --no-js-runtimes ] && runtimes=\n\
      [ \"$arg\" = --ffmpeg-location ] && ffmpeg=\n\
      last=$arg\n\
    done\n\
    [ -n \"$runtimes\" ] && deno\n\
    [ -n \"$ffmpeg\" ] && ffmpeg\n\
    echo x > \"$TMPDIR/unpacked\"\n\
    case $last in\n\
      */fail) echo 'No supported JavaScript runtime could be found' >&2; exit 3;;\n\
      */hang) sleep 60;;\n\
    esac\n";

fn script(path: &Path, text: &str) -> PathBuf {
    std::fs::write(path, text).expect("script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }
    path.to_path_buf()
}

fn options(url: &str, folder: &Path) -> YtDlpOptions {
    YtDlpOptions {
        url: url.to_owned(),
        output_template: folder.join("video.mp4"),
        format_selector: None,
        allow_playlist: false,
        sponsorblock_remove: None,
        embed_subtitles: false,
        embed_chapters: false,
        embed_thumbnail: false,
        verified_ffmpeg: None,
        js_runtime: None,
        cookies_file: None,
        proxy: None,
    }
}

async fn run(
    manager: &SidecarManager,
    options: &YtDlpOptions,
    cancel: CancellationToken,
) -> (Result<(), RunnerError>, Vec<String>) {
    let (sender, mut lines) = mpsc::channel(64);
    let stop = cancel.clone();
    let reader = async move {
        let mut seen = Vec::new();
        while let Some(line) = lines.recv().await {
            // Only the test that waits forever cancels.
            if line == "ARG=https://e.test/hang" {
                stop.cancel();
            }
            seen.push(line);
        }
        seen
    };
    let (result, seen) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(run_ytdlp(manager, options, cancel, sender), reader)
    })
    .await
    .expect("the run ends");
    (result, seen)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ytdlp_gets_only_the_verified_runtime_and_a_private_folder() {
    const BED: &str = "DOWNDECK_TEST_M72_BED";
    let Some(bed) = std::env::var_os(BED).map(PathBuf::from) else {
        let bed = tempfile::tempdir().expect("bed");
        let mut path = vec![bed.path().join("downloads")];
        path.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let run = std::process::Command::new(std::env::current_exe().expect("this program"))
            .args([
                "--exact",
                "ytdlp_gets_only_the_verified_runtime_and_a_private_folder",
                "--nocapture",
            ])
            .env(BED, bed.path())
            .env("PATH", std::env::join_paths(path).expect("PATH"))
            .output()
            .expect("second run");
        let output = String::from_utf8_lossy(&run.stdout) + String::from_utf8_lossy(&run.stderr);
        assert!(
            run.status.success() && output.contains("1 passed"),
            "{output}"
        );
        return;
    };
    let root = bed.canonicalize().expect("canonical");
    let data = root.join("data");
    let tools = root.join("tools");
    let here = root.join("downloads");
    for folder in [&data, &tools, &here] {
        std::fs::create_dir(folder).expect("folder");
    }
    let suffix = if cfg!(windows) { ".cmd" } else { "" };
    let ytdlp = script(&tools.join(format!("yt-dlp{suffix}")), YTDLP);
    let deno = script(&tools.join("deno-verified"), "the approved runtime");

    // The planted runtime sits where the daemon runs, under every name that could be looked up.
    let marker = root.join("planted-was-started");
    let planted = if cfg!(windows) {
        format!("@echo x> \"{}\"\r\n", marker.display())
    } else {
        format!("#!/bin/sh\necho x > '{}'\n", marker.display())
    };
    for name in [
        "deno",
        "deno.exe",
        "deno.cmd",
        "node",
        "node.exe",
        "ffmpeg",
        "ffmpeg.cmd",
    ] {
        script(&here.join(name), &planted);
    }
    std::env::set_current_dir(&here).expect("working directory");

    let manager = SidecarManager::new(data.join("sidecars"));
    let approve = |kind, path: &Path, version: &str| {
        manager
            .approve_system_path(
                kind,
                path,
                SidecarVariant::Upstream,
                Some(version.to_owned()),
            )
            .expect("approve");
    };
    approve(SidecarKind::YtDlp, &ytdlp, "2026.12.12");
    let temp_is_empty = || {
        std::fs::read_dir(data.join("tmp"))
            .expect("tmp")
            .next()
            .is_none()
    };

    // Without a runtime nothing is looked up, and the failure says what to add.
    let (result, seen) = run(
        &manager,
        &options("https://e.test/fail", &here),
        CancellationToken::new(),
    )
    .await;
    let error = result.expect_err("exit code 3").to_string();
    assert!(error.contains("install Deno"), "{error}");
    assert!(!seen.contains(&"ARG=--js-runtimes".to_owned()));
    assert!(temp_is_empty(), "removed after a failure");

    // With one, its absolute path is passed.
    approve(SidecarKind::Deno, &deno, "2.9.9");
    let (result, seen) = run(
        &manager,
        &options("https://e.test/ok", &here),
        CancellationToken::new(),
    )
    .await;
    result.expect("exit code 0");
    let shown = |path: &Path| {
        let text = path.display().to_string();
        text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
    };
    let args: Vec<&str> = seen.iter().filter_map(|l| l.strip_prefix("ARG=")).collect();
    let runtime = format!("deno:{}", shown(&deno));
    // Nobody approved an FFmpeg, so the location is a file that does not exist.
    let none = manager.data_dir().join("no-approved-ffmpeg");
    assert!(!none.exists());
    assert_eq!(
        args,
        [
            "--no-config",
            "--no-exec",
            "--newline",
            "--progress",
            "--progress-template",
            "download:downdeck-progress:%(progress.downloaded_bytes)s/%(progress.total_bytes,progress.total_bytes_estimate)s",
            "--print",
            "after_move:downdeck-saved:%(filepath)j",
            "--no-js-runtimes",
            "--js-runtimes",
            &runtime,
            "--no-remote-components",
            "--no-playlist",
            "--playlist-items",
            "1",
            "--ffmpeg-location",
            &none.display().to_string(),
            "-o",
            &here.join("video.mp4").display().to_string(),
            "--",
            "https://e.test/ok",
        ]
    );
    let value = |name: &str| {
        let line = seen.iter().find_map(|l| l.strip_prefix(name));
        PathBuf::from(line.expect("reported"))
    };
    let folder = value("TEMP=");
    assert_eq!(value("CWD=").file_name(), folder.file_name());
    assert_eq!(
        folder.parent().and_then(Path::file_name),
        Some("tmp".as_ref())
    );
    assert!(!folder.exists() && temp_is_empty(), "removed after success");

    // Cancelling stops the program within a second or so and removes the folder as well.
    let (result, _) = run(
        &manager,
        &options("https://e.test/hang", &here),
        CancellationToken::new(),
    )
    .await;
    assert!(matches!(result, Err(RunnerError::Cancelled)), "{result:?}");
    assert!(temp_is_empty(), "removed after a cancellation");

    // A runtime changed after its approval stops the run before anything starts.
    std::fs::write(&deno, "something else").expect("replace");
    let url = options("https://e.test/ok", &here);
    let (result, seen) = run(&manager, &url, CancellationToken::new()).await;
    assert!(
        matches!(
            result,
            Err(RunnerError::Sidecar(SidecarError::TamperedBinary(
                SidecarKind::Deno,
                _
            )))
        ),
        "{result:?}"
    );
    assert!(seen.is_empty() && temp_is_empty());
    approve(SidecarKind::Deno, &deno, "2.8.0");
    assert!(matches!(
        prepare_ytdlp(&manager, &url),
        Err(RunnerError::Sidecar(SidecarError::BelowMinimum { .. }))
    ));

    // An approved FFmpeg is used by its path. A changed one stops the run; nothing replaces it.
    approve(SidecarKind::Deno, &deno, "2.9.9");
    let ffmpeg = script(&tools.join("ffmpeg-verified"), "the approved FFmpeg");
    approve(SidecarKind::Ffmpeg, &ffmpeg, "8.0");
    let (_, args) = prepare_ytdlp(&manager, &url).expect("approved");
    let at = args.iter().position(|a| a == "--ffmpeg-location");
    let given = Path::new(&args[at.expect("a location") + 1]);
    assert_eq!(given.file_name(), ffmpeg.file_name());
    // The guard stands before the address, after which nothing is an option.
    let guarded = YtDlpOptions {
        proxy: Some("http://127.0.0.1:9".to_owned()),
        ..url.clone()
    };
    let (_, args) = prepare_ytdlp(&manager, &guarded).expect("approved");
    let at = |arg: &str| args.iter().position(|a| a == arg).expect("an argument");
    assert_eq!(args[at("--proxy") + 1], "http://127.0.0.1:9");
    assert!(at("--proxy") < at("--"));
    std::fs::write(&ffmpeg, "something else").expect("replace");
    let (result, seen) = run(&manager, &url, CancellationToken::new()).await;
    assert!(
        matches!(
            result,
            Err(RunnerError::Sidecar(SidecarError::TamperedBinary(
                SidecarKind::Ffmpeg,
                _
            )))
        ),
        "{result:?}"
    );
    assert!(seen.is_empty() && temp_is_empty());

    assert!(!marker.exists(), "a planted program was started");

    // The version question: programs are asked, and only real answers at or above the minimum
    // are approved.
    let ask = |kind, path: PathBuf| {
        let manager = manager.clone();
        async move {
            manager
                .approve_local_program(
                    kind,
                    &path,
                    SidecarVariant::Upstream,
                    CancellationToken::new(),
                )
                .await
                .map(|(_, version)| version)
        }
    };
    #[cfg(windows)]
    {
        let refused = ask(SidecarKind::Deno, here.join("deno.cmd")).await;
        assert!(
            matches!(refused, Err(SidecarError::NotTheProgram(..))),
            "{refused:?}"
        );
        assert!(!marker.exists());
    }
    #[cfg(unix)]
    for (kind, answer, accepted) in [
        (SidecarKind::Deno, "deno 2.8.0 (stable)", false),
        (SidecarKind::Deno, "deno 2.8.1 (stable)", true),
        (SidecarKind::Node, "v21.7.3", false),
        (SidecarKind::Node, "v22.0.0", true),
        (SidecarKind::Node, "deno 2.9.9", false),
    ] {
        let program = script(
            &tools.join(format!("p{}", uuid::Uuid::now_v7())),
            &format!("#!/bin/sh\n[ -z \"$HOME\" ] && [ \"$1\" = --version ] && echo '{answer}'\n"),
        );
        let result = ask(kind, program).await;
        assert_eq!(result.is_ok(), accepted, "{answer}: {result:?}");
        assert!(temp_is_empty());
    }
}

/// What a volume mounted with `noexec` answers, here because the file has no execute bit.
#[cfg(unix)]
#[tokio::test]
async fn a_program_that_may_not_be_started_names_the_cause() {
    use std::os::unix::fs::PermissionsExt as _;
    let bed = tempfile::tempdir().expect("bed");
    let program = script(&bed.path().join("yt-dlp"), "#!/bin/sh\n");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).expect("mode");
    let (lines, _rest) = mpsc::channel(1);
    let error = dm_postproc::media::runner::run_process_tree_with_cancel(
        &program,
        &[],
        CancellationToken::new(),
        lines,
    )
    .await
    .expect_err("not executable")
    .to_string();
    assert!(
        error.contains("yt-dlp") && error.contains("noexec"),
        "{error}"
    );
}
