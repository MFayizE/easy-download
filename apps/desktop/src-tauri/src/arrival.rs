//! New downloads: which ones are new, and when it is certain that they stay. The window that asks where
//! to save comes first, and the progress window follows it.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use dm_protocol::v1::{DownloadDetail, DownloadState};
use tauri::{AppHandle, Manager, Runtime};

use crate::commands::DownloadRow;
use crate::progress_window::{self, Why};
use crate::save_prompt;
use crate::state::AppState;

/// The browser may still take a download back that has just started.
const LOOK_INTERVAL: Duration = Duration::from_millis(500);
/// Without data until then, the download is slow but stays.
const LAST_LOOK: u32 = 16;
/// Older downloads than the app itself are not new, apart from the one it was started for.
const BEFORE_START_MS: i64 = 60_000;
const MAX_REMEMBERED: usize = 512;

/// Knows each download that has started since the app runs.
pub struct Arrivals {
    seen: Mutex<VecDeque<String>>,
    since: i64,
}

impl Default for Arrivals {
    fn default() -> Self {
        Self {
            seen: Mutex::default(),
            since: now_ms() - BEFORE_START_MS,
        }
    }
}

impl Arrivals {
    /// `true` once for each download.
    pub fn first_time(&self, id: &str) -> bool {
        self.seen.lock().is_ok_and(|mut seen| {
            if seen.iter().any(|known| known == id) {
                return false;
            }
            if seen.len() == MAX_REMEMBERED {
                seen.pop_front();
            }
            seen.push_back(id.to_owned());
            true
        })
    }

    #[must_use]
    pub fn is_new(&self, created_at: i64) -> bool {
        created_at >= self.since
    }
}

#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|age| i64::try_from(age.as_millis()).ok())
        .unwrap_or_default()
}

/// Follows the state changes of all downloads.
pub fn on_state<R: Runtime>(app: &AppHandle<R>, id: &str, to: DownloadState) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    match to {
        DownloadState::Running | DownloadState::Completed => {
            if state.arrivals.first_time(id) {
                arrive(app, id, state.ui.asks_where_to_save());
            } else if to == DownloadState::Running && progress_window::joins(app, &state, id) {
                arrive(app, id, false);
            }
        }
        // A link that leads nowhere fails before it runs. If the user tries it again, it is still new.
        DownloadState::Failed | DownloadState::AwaitingRefresh
            if !state.progress_window.holds(id) =>
        {
            arrive(app, id, false);
        }
        DownloadState::Cancelled => {
            save_prompt::forget(app, id);
            progress_window::forget(app, id);
        }
        _ => {}
    }
}

/// The app may have been started for a download that is already running by now.
pub fn on_resync<R: Runtime>(app: &AppHandle<R>, rows: &[DownloadRow]) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    for row in rows {
        if state.arrivals.is_new(row.created_at)
            && matches!(row.state, DownloadState::Running | DownloadState::Completed)
            && state.arrivals.first_time(&row.id)
        {
            arrive(app, &row.id, state.ui.asks_where_to_save());
        }
    }
}

fn arrive<R: Runtime>(app: &AppHandle<R>, id: &str, asks: bool) {
    let (app, id) = (app.clone(), id.to_owned());
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let Some(download) = settled(&state, &id).await else {
            return;
        };
        let is_new = state.arrivals.is_new(download.summary.created_at);
        if has_failed(&download) {
            if is_new {
                progress_window::open(&app, &download, Why::Started);
            }
        } else if asks && is_new && is_from_browser(&download) {
            // The progress window follows when this one is answered.
            save_prompt::open(&app, &download);
        } else {
            progress_window::open(&app, &download, Why::Started);
        }
    });
}

/// Waits until it is certain that the download stays. `None`: it does not, or it waits for something.
async fn settled(state: &AppState, id: &str) -> Option<DownloadDetail> {
    let mut last = None;
    for look in 1..=LAST_LOOK {
        tokio::time::sleep(LOOK_INTERVAL).await;
        let download = state.supervisor.client()?.get_download(id).await.ok()?;
        match download.summary.state {
            DownloadState::Completed => return Some(download),
            DownloadState::Running if stays(&download) || look == LAST_LOOK => {
                return Some(download);
            }
            DownloadState::Running | DownloadState::Verifying | DownloadState::Finalizing => {}
            // The user should see why nothing comes. The browser takes back what has no data yet.
            _ if has_failed(&download) && stays(&download) => return Some(download),
            _ => return None,
        }
        last = Some(download);
    }
    last
}

fn has_failed(download: &DownloadDetail) -> bool {
    matches!(
        download.summary.state,
        DownloadState::Failed | DownloadState::AwaitingRefresh
    )
}

/// The browser can take back only what has no data yet. It cannot take back a video, and yt-dlp needs a
/// while to read the page.
fn stays(download: &DownloadDetail) -> bool {
    let has = |wanted: &[&str]| {
        download
            .tags
            .iter()
            .any(|tag| wanted.contains(&tag.as_str()))
    };
    !is_from_browser(download) || download.summary.downloaded_bytes > 0 || has(&["media", "stream"])
}

fn is_from_browser(download: &DownloadDetail) -> bool {
    download.tags.iter().any(|tag| tag.starts_with("browser:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_download_is_new_once() {
        let arrivals = Arrivals::default();
        assert!(arrivals.first_time("a"));
        assert!(!arrivals.first_time("a"));
        for n in 0..=MAX_REMEMBERED {
            assert!(arrivals.first_time(&n.to_string()));
        }
        assert_eq!(arrivals.seen.lock().unwrap().len(), MAX_REMEMBERED);
        assert!(arrivals.is_new(now_ms()));
        assert!(!arrivals.is_new(now_ms() - 2 * BEFORE_START_MS));
    }
}
