use std::path::PathBuf;

use dm_platform::AppDirs;

use crate::error::IpcError;

/// Resolved local OS-secured IPC endpoint for `downdeck-daemon` and local clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcEndpoint {
    #[cfg(unix)]
    UnixSocket(PathBuf),
    #[cfg(windows)]
    NamedPipe(String),
}

impl IpcEndpoint {
    /// Derives the deterministic user-isolated local IPC endpoint from [`AppDirs`].
    pub fn from_app_dirs(dirs: &AppDirs) -> Result<Self, IpcError> {
        #[cfg(windows)]
        {
            let sid = dm_platform::windows::current_user_sid_string()?;
            Ok(Self::NamedPipe(dm_platform::windows_pipe_name(
                &sid, &dirs.mode,
            )))
        }
        #[cfg(unix)]
        {
            Ok(Self::UnixSocket(dm_platform::unix_socket_path(
                &dirs.run_dir,
                dm_platform::current_euid(),
            )))
        }
    }

    /// Returns the `<run_dir>/daemon.token` path paired with `dirs`.
    pub fn token_path(dirs: &AppDirs) -> PathBuf {
        dirs.token_path()
    }
}
