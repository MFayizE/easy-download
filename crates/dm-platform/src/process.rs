//! OS process-tree guard ensuring child AND grandchild subprocesses terminate
//! cleanly on cancellation or drop (`ADR-019`, `< 1 s` cancel SLO).
//!
//! - **Windows:** Assigns spawned child to a Win32 Job Object configured with
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. `terminate_tree()` invokes
//!   `TerminateJobObject`.
//! - **Unix:** Spawns child in its own process group (`setpgid(0, 0)`).
//!   `terminate_tree()` sends `SIGKILL` to `-pgid`.

use std::process::Child;

use crate::error::PlatformError;

/// The programs that started this process, the nearest first, at most `levels`. A hint and no proof:
/// a parent that has ended is not found, or another process has its number. On macOS and Linux only the
/// direct parent is looked up.
#[must_use]
pub fn parent_programs(levels: usize) -> Vec<std::path::PathBuf> {
    #[cfg(windows)]
    {
        crate::windows::parent_programs(levels)
    }
    #[cfg(target_os = "linux")]
    {
        let link = format!("/proc/{}/exe", std::os::unix::process::parent_id());
        std::fs::read_link(link).into_iter().take(levels).collect()
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::program_of(std::os::unix::process::parent_id())
            .into_iter()
            .take(levels)
            .collect()
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        let _ = levels;
        Vec::new()
    }
}

/// RAII handle binding a spawned subprocess tree for deterministic termination.
#[derive(Debug)]
pub struct ProcessTreeGuard {
    #[cfg(windows)]
    job: WinJobHandle,
    #[cfg(unix)]
    pgid: i32,
}

#[cfg(windows)]
#[derive(Debug)]
struct WinJobHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
// SAFETY: A Win32 Job Object `HANDLE` is thread-safe and may be moved between threads.
unsafe impl Send for WinJobHandle {}

#[cfg(windows)]
// SAFETY: `TerminateJobObject` / `CloseHandle` synchronization is handled by the kernel / `&mut self`.
unsafe impl Sync for WinJobHandle {}

#[cfg(windows)]
impl Drop for WinJobHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a valid owned Job Object handle created by `CreateJobObjectW`.
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

impl ProcessTreeGuard {
    /// Attaches an already-spawned [`Child`] into a process-tree guard.
    ///
    /// On Unix, callers MUST configure `CommandExt::process_group(0)` before
    /// spawning so `child.id()` equals the group leader's PGID.
    pub fn attach(child: &Child) -> Result<Self, PlatformError> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle as _;
            use windows_sys::Win32::System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            };

            // SAFETY: Creating an anonymous Job Object with null attributes and name is always valid.
            let raw_job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw_job.is_null() {
                return Err(PlatformError::Io(std::io::Error::last_os_error()));
            }
            let job = WinJobHandle(raw_job);

            // SAFETY: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` is a C POD struct valid when zeroed.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let info_len =
                u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                    .map_err(|_| {
                        PlatformError::InvalidInput("job info struct overflow".to_owned())
                    })?;
            // SAFETY: `job.0` is a valid Job Object handle and `info` matches `JobObjectExtendedLimitInformation`.
            let set_ok = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast::<core::ffi::c_void>(),
                    info_len,
                )
            };
            if set_ok == 0 {
                return Err(PlatformError::Io(std::io::Error::last_os_error()));
            }

            let proc_handle = child.as_raw_handle();
            // SAFETY: `job.0` is valid and `proc_handle` is the live owned handle of `child`.
            let assign_ok = unsafe { AssignProcessToJobObject(job.0, proc_handle) };
            if assign_ok == 0 {
                return Err(PlatformError::Io(std::io::Error::last_os_error()));
            }

            Ok(Self { job })
        }
        #[cfg(unix)]
        {
            let pgid = i32::try_from(child.id())
                .map_err(|_| PlatformError::InvalidInput("child pid exceeds i32".to_owned()))?;
            Ok(Self { pgid })
        }
    }

    /// Terminates every process belonging to this tree immediately.
    pub fn terminate_tree(&self) -> Result<(), PlatformError> {
        #[cfg(windows)]
        {
            // SAFETY: `self.job.0` is a valid owned Job Object handle.
            let ok = unsafe {
                windows_sys::Win32::System::JobObjects::TerminateJobObject(self.job.0, 1)
            };
            if ok == 0 {
                let err = std::io::Error::last_os_error();
                // Ignore if already exited / access denied after exit.
                if err.raw_os_error() != Some(5) {
                    return Err(PlatformError::Io(err));
                }
            }
            Ok(())
        }
        #[cfg(unix)]
        {
            if self.pgid <= 0 {
                return Ok(());
            }
            // SAFETY: Sending `SIGKILL` to `-self.pgid` targets only the child's own process group.
            let rc = unsafe { libc::kill(-self.pgid, libc::SIGKILL) };
            if rc != 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::ESRCH) {
                    return Err(PlatformError::Io(err));
                }
            }
            Ok(())
        }
    }
}

/// Applies platform-appropriate process-group isolation to `cmd` prior to spawn.
pub fn configure_command_process_group(cmd: &mut std::process::Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

/// Explicit user-confirmed OS power action (only called after `60 s` cancelable countdown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemPowerAction {
    Sleep,
    Shutdown,
}

/// Triggers an OS Sleep or Shutdown strictly via discrete `argv` (zero shell).
/// Never called automatically unless the user armed a session power action AND the
/// `60 s` countdown elapsed without cancellation.
pub fn trigger_system_power_action(action: SystemPowerAction) -> Result<(), PlatformError> {
    let (exe, args): (&str, &[&str]) = match (std::env::consts::OS, action) {
        ("windows", SystemPowerAction::Shutdown) => ("shutdown.exe", &["/s", "/t", "0"]),
        ("windows", SystemPowerAction::Sleep) => {
            ("rundll32.exe", &["powrprof.dll,SetSuspendState", "0,1,0"])
        }
        ("macos", SystemPowerAction::Sleep) => ("pmset", &["sleepnow"]),
        ("macos", SystemPowerAction::Shutdown) => ("shutdown", &["-h", "now"]),
        (_, SystemPowerAction::Sleep) => ("systemctl", &["suspend"]),
        (_, SystemPowerAction::Shutdown) => ("systemctl", &["poweroff"]),
    };
    let status = std::process::Command::new(exe)
        .args(args)
        .status()
        .map_err(|e| {
            PlatformError::Io(std::io::Error::other(format!("power action failed: {e}")))
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(PlatformError::Io(std::io::Error::other(format!(
            "power action `{exe}` exited with {status}"
        ))))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_program_that_started_the_tests_is_found() {
        let programs = super::parent_programs(1);
        assert_eq!(programs.len(), 1);
        assert!(programs[0].is_absolute(), "{programs:?}");
        assert_eq!(super::parent_programs(0).len(), 0);
    }
}
