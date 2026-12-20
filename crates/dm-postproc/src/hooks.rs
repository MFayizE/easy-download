//! Shell-free `argv`-only user post-download hooks (`ADR-021`, `T21`).
//!
//! - Default strictly **OFF**.
//! - Substitutes `{file}`, `{dir}`, `{filename}`, `{sha256}`, `{blake3}` strictly
//!   as discrete `argv` elements (**never** invokes `sh -c` or `cmd.exe /c`!).
//! - Hard clamped timeout `1..=300 s` (default `60 s`) enforced with
//!   [`dm_platform::ProcessTreeGuard`].

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::media::runner::{RunnerError, run_process_tree_with_cancel};

pub const MIN_HOOK_TIMEOUT_SECS: u64 = 1;
pub const MAX_HOOK_TIMEOUT_SECS: u64 = 300;
pub const DEFAULT_HOOK_TIMEOUT_SECS: u64 = 60;
pub const MAX_HOOK_ARGS: usize = 64;

/// Configuration for an opt-in user post-download hook command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookConfig {
    pub enabled: bool,
    pub executable: PathBuf,
    #[serde(default)]
    pub args_template: Vec<String>,
    #[serde(default = "default_hook_timeout_secs")]
    pub timeout_secs: u64,
}

const fn default_hook_timeout_secs() -> u64 {
    DEFAULT_HOOK_TIMEOUT_SECS
}

impl Default for HookConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            executable: PathBuf::new(),
            args_template: Vec::new(),
            timeout_secs: DEFAULT_HOOK_TIMEOUT_SECS,
        }
    }
}

/// Template values substituted discretely into each `argv` element.
#[derive(Debug, Clone)]
pub struct HookContext<'a> {
    pub file: &'a Path,
    pub dir: &'a Path,
    pub filename: &'a str,
    pub sha256: Option<&'a str>,
    pub blake3: Option<&'a str>,
}

/// Result of running a user post-download hook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum HookResult {
    Skipped,
    Succeeded,
    Failed { detail: String },
    TimedOut { timeout_secs: u64 },
}

/// Substitutes placeholders inside each template element strictly as discrete
/// `OsString` arguments (zero shell parsing or escaping needed).
pub fn build_hook_args(
    template: &[String],
    ctx: &HookContext<'_>,
) -> Result<Vec<OsString>, String> {
    if template.len() > MAX_HOOK_ARGS {
        return Err(format!("hook args exceed maximum count ({MAX_HOOK_ARGS})"));
    }
    let file_str = ctx.file.to_string_lossy();
    let dir_str = ctx.dir.to_string_lossy();
    let sha_str = ctx.sha256.unwrap_or("");
    let b3_str = ctx.blake3.unwrap_or("");

    let mut out = Vec::with_capacity(template.len());
    for item in template {
        if item.contains('\0') {
            return Err("hook argument template contains NUL byte".to_owned());
        }
        let expanded = item
            .replace("{file}", &file_str)
            .replace("{dir}", &dir_str)
            .replace("{filename}", ctx.filename)
            .replace("{sha256}", sha_str)
            .replace("{blake3}", b3_str);
        out.push(OsString::from(expanded));
    }
    Ok(out)
}

/// Executes a configured hook command with clamped timeout and full process-tree kill.
pub async fn run_hook(
    config: &HookConfig,
    ctx: &HookContext<'_>,
    cancel: CancellationToken,
) -> HookResult {
    if !config.enabled {
        return HookResult::Skipped;
    }
    if config.executable.as_os_str().is_empty() || !config.executable.is_file() {
        return HookResult::Failed {
            detail: "hook executable is empty or does not exist".to_owned(),
        };
    }
    let args = match build_hook_args(&config.args_template, ctx) {
        Ok(a) => a,
        Err(detail) => return HookResult::Failed { detail },
    };
    let timeout_secs = config
        .timeout_secs
        .clamp(MIN_HOOK_TIMEOUT_SECS, MAX_HOOK_TIMEOUT_SECS);
    let timeout = Duration::from_secs(timeout_secs);
    let (tx, _rx) = tokio::sync::mpsc::channel::<String>(32);
    let child_cancel = cancel.child_token();

    match tokio::time::timeout(
        timeout,
        run_process_tree_with_cancel(&config.executable, &args, child_cancel.clone(), tx),
    )
    .await
    {
        Err(_) => {
            child_cancel.cancel();
            HookResult::TimedOut { timeout_secs }
        }
        Ok(Ok(_)) => HookResult::Succeeded,
        Ok(Err(RunnerError::Cancelled)) => HookResult::Failed {
            detail: "hook cancelled".to_owned(),
        },
        Ok(Err(e)) => HookResult::Failed {
            detail: e.to_string(),
        },
    }
}
