//! Keeps the computer awake while something is loaded.

use std::sync::Arc;
use std::time::Duration;

use dm_platform::StayAwake;
use tokio_util::sync::CancellationToken;

use super::DownloadManager;

/// So long the request stays after the last transfer. The next one in the line starts at once.
const LINGER: Duration = Duration::from_secs(5);

/// Asks the system to stay awake, and gives the request back.
pub fn spawn_awake_watcher(
    manager: Arc<DownloadManager>,
    shutdown: CancellationToken,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut request: Option<StayAwake> = None;
        loop {
            let wanted = manager.keeps_awake();
            if wanted && request.is_none() {
                let begin = || StayAwake::begin("Downdeck is downloading");
                request = tokio::task::spawn_blocking(begin).await.ok().flatten();
            }
            let ending = !wanted && request.is_some();
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = manager.awake_wake.notified() => {}
                () = tokio::time::sleep(LINGER), if ending => request = None,
            }
        }
    })
}

impl DownloadManager {
    /// Something runs, or waits a moment after a network failure.
    fn keeps_awake(&self) -> bool {
        self.current_settings().keep_awake
            && (self.running.lock().is_ok_and(|running| !running.is_empty()) || self.tries_again())
    }
}
