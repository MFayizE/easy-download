//! Opt-in local antivirus CLI integration (`ADR-021`, `T21`).
//!
//! - Default strictly **OFF**.
//! - Zero shell invocation: always discrete `argv` with `ProcessTreeGuard` +
//!   `120 s` hard timeout.
//! - Windows Defender (`MpCmdRun.exe -Scan -ScanType 3 -File <path>`):
//!   - exit `0` -> [`AvVerdict::Clean`]
//!   - exit `2` -> [`AvVerdict::WarningOrThreat`] (**honest warning — never assume clean!**)
//!   - other -> [`AvVerdict::Error`]
//! - ClamAV (`clamscan --no-summary -- <path>`):
//!   - exit `0` -> [`AvVerdict::Clean`]
//!   - exit `1` -> [`AvVerdict::ThreatDetected`]
//!   - `2` / other -> [`AvVerdict::Error`]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::media::runner::{MAX_STDERR_TAIL_BYTES, RunnerError, run_process_tree_with_cancel};

/// Hard timeout for local AV CLI scans (`120 s`).
pub const AV_SCAN_TIMEOUT: Duration = Duration::from_secs(120);

/// Local AV engine selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvEngine {
    Defender,
    ClamAv,
}

/// Configuration for opt-in local AV scanning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvConfig {
    pub enabled: bool,
    pub engine: AvEngine,
    /// Explicit approved path to `clamscan` / `clamdscan` (or `MpCmdRun.exe` override).
    pub executable: Option<PathBuf>,
}

impl Default for AvConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            engine: if cfg!(windows) {
                AvEngine::Defender
            } else {
                AvEngine::ClamAv
            },
            executable: None,
        }
    }
}

/// Structured outcome of a local AV scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AvVerdict {
    Clean,
    WarningOrThreat { engine: AvEngine, detail: String },
    ThreatDetected { engine: AvEngine, detail: String },
    Error { engine: AvEngine, detail: String },
}

impl AvVerdict {
    pub fn as_db_label(&self) -> String {
        match self {
            Self::Clean => "clean".to_owned(),
            Self::WarningOrThreat { .. } => "warning_or_threat".to_owned(),
            Self::ThreatDetected { .. } => "threat_detected".to_owned(),
            Self::Error { .. } => "error".to_owned(),
        }
    }
}

/// Output captured by [`AvProcessRunner`] (injectable for deterministic unit tests).
#[derive(Debug, Clone)]
pub struct AvCommandOutput {
    pub exit_code: Option<i32>,
    pub detail: String,
}

/// Abstraction over executing an AV CLI binary with discrete `argv`.
pub trait AvProcessRunner: Send + Sync {
    fn run<'a>(
        &'a self,
        exe: &'a Path,
        args: &'a [OsString],
        timeout: Duration,
        cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<AvCommandOutput, String>> + Send + 'a>,
    >;
}

/// Production [`AvProcessRunner`] using `dm_platform::ProcessTreeGuard`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemAvRunner;

impl AvProcessRunner for SystemAvRunner {
    fn run<'a>(
        &'a self,
        exe: &'a Path,
        args: &'a [OsString],
        timeout: Duration,
        cancel: CancellationToken,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<AvCommandOutput, String>> + Send + 'a>,
    > {
        Box::pin(async move {
            let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(64);
            let drain = tokio::spawn(async move {
                let mut lines = Vec::new();
                let mut bytes = 0usize;
                while let Some(line) = rx.recv().await {
                    if bytes < MAX_STDERR_TAIL_BYTES {
                        bytes = bytes.saturating_add(line.len());
                        lines.push(line);
                    }
                }
                lines.join(" | ")
            });
            let timed = tokio::time::timeout(
                timeout,
                run_process_tree_with_cancel(exe, args, cancel.clone(), tx),
            )
            .await;
            let stdout_tail = tokio::time::timeout(Duration::from_millis(200), drain)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();

            match timed {
                Err(_) => {
                    cancel.cancel();
                    Err(format!("AV scan timed out after {}s", timeout.as_secs()))
                }
                Ok(Ok(status)) => Ok(AvCommandOutput {
                    exit_code: status.code(),
                    detail: stdout_tail,
                }),
                Ok(Err(RunnerError::NonZeroExit(msg))) => {
                    let code = parse_exit_code(&msg);
                    let detail = if stdout_tail.is_empty() {
                        msg
                    } else {
                        stdout_tail
                    };
                    Ok(AvCommandOutput {
                        exit_code: code,
                        detail,
                    })
                }
                Ok(Err(e)) => Err(e.to_string()),
            }
        })
    }
}

fn parse_exit_code(status_str: &str) -> Option<i32> {
    // Handles Rust `ExitStatus::Display` (`exit code: 2` on Windows, `exit status: 1` on Unix).
    for prefix in ["exit code: ", "exit status: "] {
        if let Some(rest) = status_str.strip_prefix(prefix) {
            let num = rest.split([' ', ':']).next()?;
            return num.parse::<i32>().ok();
        }
    }
    None
}

/// Resolves the canonical Defender CLI path (`%ProgramFiles%\Windows Defender\MpCmdRun.exe`).
pub fn default_defender_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let pf = std::env::var_os("ProgramFiles")?;
        let candidate = PathBuf::from(pf)
            .join("Windows Defender")
            .join("MpCmdRun.exe");
        candidate.is_file().then_some(candidate)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Builds discrete shell-free `argv` elements for the selected AV engine.
pub fn build_av_args(engine: AvEngine, canonical_target: &Path) -> Vec<OsString> {
    match engine {
        AvEngine::Defender => vec![
            OsString::from("-Scan"),
            OsString::from("-ScanType"),
            OsString::from("3"),
            OsString::from("-File"),
            canonical_target.as_os_str().to_os_string(),
        ],
        AvEngine::ClamAv => vec![
            OsString::from("--no-summary"),
            OsString::from("--"),
            canonical_target.as_os_str().to_os_string(),
        ],
    }
}

/// Maps raw exit code + bounded detail strictly to [`AvVerdict`].
pub fn interpret_av_exit(engine: AvEngine, exit_code: Option<i32>, detail: &str) -> AvVerdict {
    let clipped: String = detail.chars().take(512).collect();
    match (engine, exit_code) {
        (_, Some(0)) => AvVerdict::Clean,
        // MpCmdRun returns exit 2 for threat detected OR warning/incomplete scan — never assume clean!
        (AvEngine::Defender, Some(2)) => AvVerdict::WarningOrThreat {
            engine,
            detail: if clipped.is_empty() {
                "Windows Defender returned exit code 2 (threat or scan warning)".to_owned()
            } else {
                clipped
            },
        },
        (AvEngine::ClamAv, Some(1)) => AvVerdict::ThreatDetected {
            engine,
            detail: if clipped.is_empty() {
                "ClamAV reported a threat (exit code 1)".to_owned()
            } else {
                clipped
            },
        },
        (_, code) => AvVerdict::Error {
            engine,
            detail: format!("AV scanner exited with {code:?}: {clipped}"),
        },
    }
}

/// Scans `target_file` using the configured local AV engine and [`AvProcessRunner`].
pub async fn scan_file_with_runner(
    config: &AvConfig,
    target_file: &Path,
    runner: &dyn AvProcessRunner,
    cancel: CancellationToken,
) -> AvVerdict {
    let Some(exe) = config.executable.clone().or_else(|| match config.engine {
        AvEngine::Defender => default_defender_path(),
        AvEngine::ClamAv => None,
    }) else {
        return AvVerdict::Error {
            engine: config.engine,
            detail: "AV executable path is not configured or not found".to_owned(),
        };
    };
    let canonical = match target_file.canonicalize() {
        Ok(p) => p,
        Err(e) => {
            return AvVerdict::Error {
                engine: config.engine,
                detail: format!("cannot canonicalize target file: {e}"),
            };
        }
    };
    let args = build_av_args(config.engine, &canonical);
    match runner.run(&exe, &args, AV_SCAN_TIMEOUT, cancel).await {
        Ok(out) => interpret_av_exit(config.engine, out.exit_code, &out.detail),
        Err(err) => AvVerdict::Error {
            engine: config.engine,
            detail: err,
        },
    }
}

/// Production convenience helper using [`SystemAvRunner`].
pub async fn scan_file(
    config: &AvConfig,
    target_file: &Path,
    cancel: CancellationToken,
) -> AvVerdict {
    scan_file_with_runner(config, target_file, &SystemAvRunner, cancel).await
}
