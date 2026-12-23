//! Whether the current connection is metered, asked of the operating system (feature `metered`,
//! enabled only by the daemon).
//!
//! | System | Source |
//! | :--- | :--- |
//! | Windows | `INetworkCostManager::GetCost` of the Network List Manager |
//! | Linux | the `Metered` property of NetworkManager on the system bus |
//! | macOS | `nw_path_monitor` of the Network framework |
//!
//! Asking sends no network traffic. A missing service, an error, a value nobody defined and an
//! answer later than [`QUERY_TIMEOUT`] are all errors here; callers treat them as "not metered".

use std::time::Duration;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
use windows as system;

/// Longest wait for one answer.
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(2);

/// Cost of the current connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionCost {
    Metered,
    Unmetered,
}

/// Why the system gave no usable answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MeteredError {
    #[error("the system service is unavailable: {0}")]
    Unavailable(String),
    #[error("the system does not know")]
    Undefined,
    #[error("no answer within {} s", QUERY_TIMEOUT.as_secs())]
    Timeout,
}

/// Asks the operating system about the current connection. Create one and keep it.
#[derive(Debug, Default)]
pub struct ConnectionCostMonitor(system::Monitor);

impl ConnectionCostMonitor {
    /// Costs nothing and cannot fail; the system is contacted by the first [`Self::query`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The cost right now. Needs a Tokio runtime with time enabled.
    ///
    /// # Errors
    /// [`MeteredError`] whenever the answer is anything but a clear yes or no.
    pub async fn query(&self) -> Result<ConnectionCost, MeteredError> {
        tokio::time::timeout(QUERY_TIMEOUT, self.0.query())
            .await
            .unwrap_or(Err(MeteredError::Timeout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The live call of spikes S7.6 (macOS) and S7.7 (Linux), and the Windows COM call. What the
    /// answer is depends on the machine; that one arrives in time, and again, does not.
    #[tokio::test]
    async fn the_real_system_answers_or_reports_an_error_in_time() {
        let monitor = ConnectionCostMonitor::new();
        for round in 0..5 {
            let started = std::time::Instant::now();
            let answer = monitor.query().await;
            let took = started.elapsed();
            println!("metered live probe {round}: {answer:?} in {took:?}");
            assert!(took < QUERY_TIMEOUT + Duration::from_secs(1), "{took:?}");
        }
        // Expected to have no answer: a server without NetworkManager, and Windows Server.
        if cfg!(target_os = "macos") || has_the_data_usage_service() {
            let answer = monitor.query().await;
            assert!(
                matches!(answer, Ok(_) | Err(MeteredError::Undefined)),
                "{answer:?}"
            );
        }
    }

    /// Windows answers through its Data Usage service, which Windows Server does not have. There
    /// the network list manager exists, but it has no `INetworkCostManager`.
    fn has_the_data_usage_service() -> bool {
        cfg!(windows)
            && std::process::Command::new("sc.exe")
                .args(["query", "DusmSvc"])
                .output()
                .is_ok_and(|out| out.status.success())
    }
}
