//! Shows how far the new downloads are, in one small window. It opens by itself when a download starts
//! while the user works in another program, and it never takes the focus.

use std::sync::Mutex;

use dm_protocol::v1::{DownloadDetail, DownloadState};
use serde::{Deserialize, Serialize};
use tauri::window::{ProgressBarState, ProgressBarStatus};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::arrival::now_ms;
use crate::commands::{
    CommandError, DownloadDetailView, DownloadRow, SegmentViewDto, StatsView, stats_impl,
    with_client,
};
use crate::state::AppState;
use crate::ui_state::ThemePref;

/// Tells the window that its list has changed.
pub const CHANGED_EVENT: &str = "progress-window-changed";
/// A download that waited longer in its queue does not open the window any more.
const FRESH_MS: i64 = 60_000;
/// The oldest ones leave the window first. The list has them all.
const MAX_SHOWN: usize = 50;
const MAX_TITLE_CHARS: usize = 160;

#[derive(Default)]
struct Lists {
    /// The newest one is the first.
    shown: Vec<String>,
    /// When the user closed the window. What was there by then does not open it again.
    closed_at: i64,
}

#[derive(Default)]
pub struct ProgressWindow {
    lists: Mutex<Lists>,
}

/// Why the window should show a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Started,
    /// The user has just said where to save it.
    Answered,
}

impl ProgressWindow {
    fn with<T: Default>(&self, change: impl FnOnce(&mut Lists) -> T) -> T {
        self.lists
            .lock()
            .map(|mut l| change(&mut l))
            .unwrap_or_default()
    }

    #[must_use]
    pub fn holds(&self, id: &str) -> bool {
        self.with(|lists| lists.shown.iter().any(|shown| shown == id))
    }

    fn ids(&self) -> Vec<String> {
        self.with(|lists| lists.shown.clone())
    }

    fn add(&self, id: &str) {
        self.with(|lists| {
            if !lists.shown.iter().any(|shown| shown == id) {
                lists.shown.insert(0, id.to_owned());
                lists.shown.truncate(MAX_SHOWN);
            }
        });
    }

    /// `true` when it was the last one.
    fn remove(&self, id: &str) -> bool {
        self.with(|lists| {
            let before = lists.shown.len();
            lists.shown.retain(|shown| shown != id);
            before > 0 && lists.shown.is_empty()
        })
    }

    pub fn closed(&self) {
        self.with(|lists| {
            lists.shown.clear();
            lists.closed_at = now_ms();
        });
    }

    /// Whether a download of this age may open the window by itself.
    fn is_fresh(&self, created_at: i64) -> bool {
        self.with(|lists| created_at > lists.closed_at && now_ms() - created_at < FRESH_MS)
    }
}

/// Whether an older download that goes on belongs in the window, because it is open anyway.
pub fn joins<R: Runtime>(app: &AppHandle<R>, state: &AppState, id: &str) -> bool {
    crate::window::progress_window(app).is_some() && !state.progress_window.holds(id)
}

/// Shows this download, and opens the window if nothing speaks against it.
pub fn open<R: Runtime>(app: &AppHandle<R>, download: &DownloadDetail, why: Why) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let summary = &download.summary;
    // The app itself loads updates, and says so where the user asked for them.
    if !state.ui.shows_progress() || download.tags.iter().any(|tag| tag == "updater") {
        return;
    }
    let is_open = crate::window::progress_window(app).is_some();
    if !is_open {
        let done = summary.state == DownloadState::Completed;
        if (done && state.ui.closes_progress_when_done())
            || (why == Why::Started && !state.progress_window.is_fresh(summary.created_at))
            || crate::window::user_works_in_main_window(&state)
        {
            return;
        }
    }
    state.progress_window.add(&summary.id);
    if is_open {
        let _ = app.emit(CHANGED_EVENT, ());
        crate::window::raise_progress_window(app);
    } else if crate::window::create_progress_window(app).is_err() {
        state.progress_window.closed();
    }
}

/// Goes on with the downloads that the window for the folder has let go.
pub fn follow<R: Runtime>(app: &AppHandle<R>, ids: Vec<String>) {
    if ids.is_empty() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for id in ids {
            let Some(client) = app
                .try_state::<AppState>()
                .and_then(|state| state.supervisor.client())
            else {
                return;
            };
            if let Ok(download) = client.get_download(&id).await
                && download.summary.state != DownloadState::Cancelled
            {
                open(&app, &download, Why::Answered);
            }
        }
    });
}

/// Takes a download out of the window, which closes after the last one.
pub fn forget<R: Runtime>(app: &AppHandle<R>, id: &str) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if state.progress_window.remove(id) {
        crate::window::destroy_progress_window(app);
    } else {
        let _ = app.emit(CHANGED_EVENT, ());
    }
}

/// A download as the window shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEntryView {
    pub row: DownloadRow,
    /// It can go on after a break. Otherwise it starts again.
    pub accept_ranges: bool,
    /// What is done with the complete file, or what became of it.
    pub postproc_status: Option<String>,
    pub postproc_message: Option<String>,
    pub segments: Vec<SegmentViewDto>,
}

impl From<DownloadDetail> for ProgressEntryView {
    fn from(download: DownloadDetail) -> Self {
        let detail = DownloadDetailView::from(download);
        Self {
            row: detail.summary,
            accept_ranges: detail.accept_ranges,
            postproc_status: detail.postproc_status,
            postproc_message: detail.postproc_message,
            segments: detail.segments,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressWindowView {
    pub items: Vec<ProgressEntryView>,
    /// Of all downloads, also of those that are not in the window.
    pub stats: StatsView,
    pub close_when_done: bool,
    /// The window opens by itself.
    pub shows: bool,
    pub theme: ThemePref,
}

/// What the window shows. Downloads that are gone meanwhile leave the list.
pub async fn view(state: &AppState) -> Result<ProgressWindowView, CommandError> {
    let mut items = Vec::new();
    for id in state.progress_window.ids() {
        let found = with_client(&state.supervisor, |c| {
            let id = id.clone();
            async move { c.get_download(&id).await }
        });
        match found.await {
            Ok(download) => items.push(download.into()),
            Err(CommandError::Api { status: 404, .. }) => {
                state.progress_window.remove(&id);
            }
            Err(error) => return Err(error),
        }
    }
    let preferences = state.ui.preferences();
    Ok(ProgressWindowView {
        items,
        stats: stats_impl(&state.supervisor).await?,
        close_when_done: preferences.close_progress_when_done,
        shows: preferences.show_progress,
        theme: preferences.theme,
    })
}

/// How the whole window stands, for the task bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Standing {
    Running,
    Paused,
    Failed,
    #[default]
    Done,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ArrangeProgressArgs {
    /// The height of what the window holds, in logical pixels.
    pub height: f64,
    pub title: String,
    /// Absent: not known.
    pub percent: Option<u8>,
    pub standing: Standing,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProgressOptionsArgs {
    pub close_when_done: Option<bool>,
    pub show: Option<bool>,
}

/// The title comes from file names, which can hold anything.
#[must_use]
pub fn clean_title(title: &str) -> String {
    title
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE_CHARS)
        .collect()
}

#[must_use]
pub fn task_bar(percent: Option<u8>, standing: Standing) -> ProgressBarState {
    let status = match standing {
        Standing::Done => ProgressBarStatus::None,
        Standing::Paused => ProgressBarStatus::Paused,
        Standing::Failed => ProgressBarStatus::Error,
        Standing::Running if percent.is_none() => ProgressBarStatus::Indeterminate,
        Standing::Running => ProgressBarStatus::Normal,
    };
    ProgressBarState {
        status: Some(status),
        progress: percent.map(|p| u64::from(p.min(100))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_download_comes_first_and_the_last_one_closes_the_window() {
        let window = ProgressWindow::default();
        assert!(!window.remove("a"), "it was not there");
        window.add("a");
        window.add("b");
        window.add("a");
        assert_eq!(window.ids(), ["b", "a"]);
        assert!(!window.remove("a"));
        assert!(window.remove("b"));

        for n in 0..=MAX_SHOWN {
            window.add(&n.to_string());
        }
        assert_eq!(window.ids().len(), MAX_SHOWN);
        assert!(!window.holds("0"), "the oldest one gave way");
    }

    #[test]
    fn only_a_new_download_opens_the_window_again() {
        let window = ProgressWindow::default();
        let now = now_ms();
        assert!(window.is_fresh(now));
        assert!(
            !window.is_fresh(now - 2 * FRESH_MS),
            "it waited in its queue"
        );
        window.add("a");
        window.closed();
        assert_eq!(window.ids(), [""; 0]);
        assert!(
            !window.is_fresh(now),
            "it was there when the user closed it"
        );
        assert!(window.is_fresh(now_ms() + 1));
    }

    #[test]
    fn the_task_bar_shows_only_what_is_known() {
        let bar = |percent, standing| {
            let bar = task_bar(percent, standing);
            (format!("{:?}", bar.status), bar.progress)
        };
        let some = |name: &str| format!("Some({name})");
        assert_eq!(bar(Some(43), Standing::Running), (some("Normal"), Some(43)));
        assert_eq!(bar(None, Standing::Running), (some("Indeterminate"), None));
        assert_eq!(bar(Some(200), Standing::Paused).1, Some(100));
        assert_eq!(bar(Some(9), Standing::Failed).0, some("Error"));
        assert_eq!(bar(None, Standing::Done), (some("None"), None));
    }

    #[test]
    fn a_title_is_one_short_line() {
        assert_eq!(clean_title("43% a\nb\u{7}.iso"), "43% ab.iso");
        assert_eq!(clean_title(&"x".repeat(900)).len(), MAX_TITLE_CHARS);
    }
}
