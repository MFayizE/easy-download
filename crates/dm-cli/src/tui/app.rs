//! Pure TUI state: no terminal, no network. Key events go in, [`Action`]s (requests for the event
//! loop) come out; daemon data goes in through the `set_*` / [`TuiApp::apply_event`] methods. The
//! renderer ([`super::ui`]) reads this state and draws it onto any `ratatui` backend, which is what
//! makes the whole UI testable on `TestBackend`.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use dm_protocol::v1::{
    DownloadDetail, DownloadEvent, DownloadPeersResponse, DownloadState, DownloadStatsResponse,
    DownloadSummary,
};

use super::ui::Theme;

/// Longest URL accepted by the Add dialog.
pub const MAX_URL_CHARS: usize = 2048;
/// Longest search query.
pub const MAX_QUERY_CHARS: usize = 256;

/// Where the data comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The local OS-secured IPC daemon.
    Local,
    /// `--remote https://<host>`.
    Remote(String),
}

/// State of the live event stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Live,
    Reconnecting,
}

/// One table row: the daemon summary plus live telemetry patched from `ProgressBatch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowView {
    pub summary: DownloadSummary,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
}

impl RowView {
    #[must_use]
    pub const fn new(summary: DownloadSummary) -> Self {
        Self {
            summary,
            speed_bps: 0,
            eta_secs: None,
        }
    }
}

/// Input mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Normal,
    AddUrl(String),
    Search(String),
    ConfirmDelete { id: String, name: String },
    Help,
}

/// A request the event loop must carry out against the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Quit,
    Pause(String),
    Resume(String),
    Cancel(String),
    PauseAll,
    ResumeAll,
    Add(String),
    Delete(String),
    Search(String),
    ClearSearch,
    /// The detail pane opened / moved to this download: load its detail and peers.
    LoadDetail(String),
}

/// All state of the terminal UI.
#[derive(Debug, Clone)]
pub struct TuiApp {
    pub theme: Theme,
    pub origin: Origin,
    pub link: Link,
    pub rows: Vec<RowView>,
    /// `Some` while a search is active: the (live-patched) hits replace the list.
    pub search_hits: Option<Vec<RowView>>,
    pub search_query: String,
    pub stats: Option<DownloadStatsResponse>,
    pub global_bps: u64,
    pub selected_id: Option<String>,
    pub detail_open: bool,
    pub detail: Option<DownloadDetail>,
    pub peers: Option<DownloadPeersResponse>,
    pub mode: Mode,
    pub notice: Option<String>,
    pub should_quit: bool,
    /// Set by `Lagged` / a reconnect: the loop must reload the list.
    pub needs_resync: bool,
}

impl TuiApp {
    #[must_use]
    pub const fn new(origin: Origin) -> Self {
        Self {
            theme: Theme::downdeck(),
            origin,
            link: Link::Connecting,
            rows: Vec::new(),
            search_hits: None,
            search_query: String::new(),
            stats: None,
            global_bps: 0,
            selected_id: None,
            detail_open: false,
            detail: None,
            peers: None,
            mode: Mode::Normal,
            notice: None,
            should_quit: false,
            needs_resync: false,
        }
    }

    /// Rows currently shown (search hits when a search is active).
    #[must_use]
    pub fn visible(&self) -> &[RowView] {
        self.search_hits.as_deref().unwrap_or(&self.rows)
    }

    /// Index of the selected row inside [`Self::visible`] (`0` when nothing valid is selected).
    #[must_use]
    pub fn selected_index(&self) -> usize {
        self.selected_id
            .as_deref()
            .and_then(|id| self.visible().iter().position(|r| r.summary.id == id))
            .unwrap_or(0)
    }

    #[must_use]
    pub fn selected(&self) -> Option<&RowView> {
        self.visible().get(self.selected_index())
    }

    fn select_index(&mut self, idx: usize) -> Option<Action> {
        let len = self.visible().len();
        if len == 0 {
            self.selected_id = None;
            return None;
        }
        let id = self
            .visible()
            .get(idx.min(len - 1))
            .map(|r| r.summary.id.clone());
        let changed = id != self.selected_id;
        self.selected_id.clone_from(&id);
        if changed && self.detail_open {
            self.detail = None;
            self.peers = None;
            return id.map(Action::LoadDetail);
        }
        None
    }

    /// Keeps the selection valid after the list changed.
    fn fix_selection(&mut self) {
        let valid = self
            .selected_id
            .as_deref()
            .is_some_and(|id| self.visible().iter().any(|r| r.summary.id == id));
        if !valid {
            self.selected_id = self.visible().first().map(|r| r.summary.id.clone());
            self.detail = None;
            self.peers = None;
        }
    }

    // -------------------------------------------------------------------------------------
    // Daemon data
    // -------------------------------------------------------------------------------------

    /// Replaces the list (initial load, reconnect, `Lagged`), keeping live telemetry per id.
    pub fn set_rows(&mut self, rows: Vec<DownloadSummary>) {
        let old: std::collections::HashMap<&str, (u64, Option<u64>)> = self
            .rows
            .iter()
            .map(|r| (r.summary.id.as_str(), (r.speed_bps, r.eta_secs)))
            .collect();
        let new: Vec<RowView> = rows
            .into_iter()
            .map(|s| {
                let (speed_bps, eta_secs) = old.get(s.id.as_str()).copied().unwrap_or((0, None));
                RowView {
                    summary: s,
                    speed_bps,
                    eta_secs,
                }
            })
            .collect();
        self.rows = new;
        self.needs_resync = false;
        self.fix_selection();
    }

    pub fn set_stats(&mut self, stats: DownloadStatsResponse) {
        self.global_bps = stats.global_bps;
        self.stats = Some(stats);
    }

    pub fn set_search_hits(&mut self, hits: Vec<DownloadSummary>) {
        self.search_hits = Some(hits.into_iter().map(RowView::new).collect());
        self.fix_selection();
    }

    pub fn set_detail(&mut self, detail: DownloadDetail) {
        if self.selected_id.as_deref() == Some(detail.summary.id.as_str()) {
            self.detail = Some(detail);
        }
    }

    pub fn set_peers(&mut self, peers: DownloadPeersResponse) {
        if self.selected_id.as_deref() == Some(peers.id.as_str()) {
            self.peers = Some(peers);
        }
    }

    /// Applies one live event to the list.
    pub fn apply_event(&mut self, evt: &DownloadEvent) {
        match evt {
            DownloadEvent::ProgressBatch(batch) => {
                self.global_bps = batch.global_bps;
                for list in [Some(&mut self.rows), self.search_hits.as_mut()]
                    .into_iter()
                    .flatten()
                {
                    for item in &batch.items {
                        if let Some(row) = list.iter_mut().find(|r| r.summary.id == item.id) {
                            row.summary.downloaded_bytes = item.downloaded_bytes;
                            if item.total_bytes.is_some() {
                                row.summary.total_bytes = item.total_bytes;
                            }
                            row.speed_bps = item.speed_bps;
                            row.eta_secs = item.eta_secs;
                        }
                    }
                }
            }
            DownloadEvent::StateChanged { id, to, .. } => {
                let mut known = false;
                for list in [Some(&mut self.rows), self.search_hits.as_mut()]
                    .into_iter()
                    .flatten()
                {
                    if let Some(row) = list.iter_mut().find(|r| &r.summary.id == id) {
                        row.summary.state = *to;
                        if *to != DownloadState::Running {
                            row.speed_bps = 0;
                            row.eta_secs = None;
                        }
                        known = true;
                    }
                }
                if !known {
                    self.needs_resync = true; // a download this view has never seen
                }
            }
            DownloadEvent::Completed {
                id,
                final_path,
                total_bytes,
                ..
            } => {
                for list in [Some(&mut self.rows), self.search_hits.as_mut()]
                    .into_iter()
                    .flatten()
                {
                    if let Some(row) = list.iter_mut().find(|r| &r.summary.id == id) {
                        row.summary.state = DownloadState::Completed;
                        row.summary.downloaded_bytes = *total_bytes;
                        row.summary.total_bytes = Some(*total_bytes);
                        row.summary.final_path = Some(final_path.clone());
                        row.speed_bps = 0;
                        row.eta_secs = None;
                    }
                }
            }
            DownloadEvent::DownloadFailed { id, code, .. } => {
                for list in [Some(&mut self.rows), self.search_hits.as_mut()]
                    .into_iter()
                    .flatten()
                {
                    if let Some(row) = list.iter_mut().find(|r| &r.summary.id == id) {
                        row.summary.state = DownloadState::Failed;
                        row.summary.error_code = Some(*code);
                        row.speed_bps = 0;
                        row.eta_secs = None;
                    }
                }
            }
            DownloadEvent::Lagged { .. } => self.needs_resync = true,
            _ => {}
        }
    }

    // -------------------------------------------------------------------------------------
    // Keys
    // -------------------------------------------------------------------------------------

    /// Handles one key event; returns the daemon request it triggers, if any.
    pub fn handle_key(&mut self, key: KeyEvent) -> Option<Action> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        // Ctrl+C always quits, whatever the mode.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return Some(Action::Quit);
        }
        self.notice = None;
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => self.key_normal(key),
            Mode::AddUrl(input) => self.key_add(key, input),
            Mode::Search(input) => self.key_search(key, input),
            Mode::ConfirmDelete { id, name } => self.key_confirm(key, id, name),
            Mode::Help => None, // any key closes the overlay
        }
    }

    fn key_normal(&mut self, key: KeyEvent) -> Option<Action> {
        let len = self.visible().len();
        let cur = self.selected_index();
        match key.code {
            KeyCode::Char('q') => {
                self.should_quit = true;
                Some(Action::Quit)
            }
            KeyCode::Down | KeyCode::Char('j') => self.select_index(cur.saturating_add(1)),
            KeyCode::Up | KeyCode::Char('k') => self.select_index(cur.saturating_sub(1)),
            KeyCode::Home | KeyCode::Char('g') => self.select_index(0),
            KeyCode::End | KeyCode::Char('G') => self.select_index(len.saturating_sub(1)),
            KeyCode::PageDown => self.select_index(cur.saturating_add(10)),
            KeyCode::PageUp => self.select_index(cur.saturating_sub(10)),
            KeyCode::Enter | KeyCode::Char('d') => {
                self.detail_open = !self.detail_open;
                if self.detail_open {
                    self.detail = None;
                    self.peers = None;
                    self.selected()
                        .map(|r| Action::LoadDetail(r.summary.id.clone()))
                } else {
                    None
                }
            }
            KeyCode::Esc => {
                if self.detail_open {
                    self.detail_open = false;
                    None
                } else if self.search_hits.is_some() {
                    self.search_hits = None;
                    self.search_query.clear();
                    self.fix_selection();
                    Some(Action::ClearSearch)
                } else {
                    None
                }
            }
            KeyCode::Char('a') => {
                self.mode = Mode::AddUrl(String::new());
                None
            }
            KeyCode::Char('/') => {
                self.mode = Mode::Search(self.search_query.clone());
                None
            }
            KeyCode::Char('?') => {
                self.mode = Mode::Help;
                None
            }
            KeyCode::Char('x') => {
                if let Some(r) = self.selected() {
                    self.mode = Mode::ConfirmDelete {
                        id: r.summary.id.clone(),
                        name: r.summary.filename.clone(),
                    };
                }
                None
            }
            KeyCode::Char('p') => self.selected().map(|r| Action::Pause(r.summary.id.clone())),
            KeyCode::Char('r') => self
                .selected()
                .map(|r| Action::Resume(r.summary.id.clone())),
            KeyCode::Char('c') => self
                .selected()
                .map(|r| Action::Cancel(r.summary.id.clone())),
            KeyCode::Char('P') => Some(Action::PauseAll),
            KeyCode::Char('R') => Some(Action::ResumeAll),
            _ => None,
        }
    }

    fn key_add(&mut self, key: KeyEvent, mut input: String) -> Option<Action> {
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Enter => match validate_add_url(&input) {
                Ok(url) => Some(Action::Add(url)),
                Err(msg) => {
                    self.notice = Some(msg.to_owned());
                    self.mode = Mode::AddUrl(input);
                    None
                }
            },
            KeyCode::Backspace => {
                input.pop();
                self.mode = Mode::AddUrl(input);
                None
            }
            KeyCode::Char(c) if !c.is_control() => {
                if input.chars().count() < MAX_URL_CHARS {
                    input.push(c);
                }
                self.mode = Mode::AddUrl(input);
                None
            }
            _ => {
                self.mode = Mode::AddUrl(input);
                None
            }
        }
    }

    fn key_search(&mut self, key: KeyEvent, mut input: String) -> Option<Action> {
        match key.code {
            KeyCode::Esc => None,
            KeyCode::Enter => {
                let q = input.trim().to_owned();
                if q.is_empty() {
                    self.search_hits = None;
                    self.search_query.clear();
                    self.fix_selection();
                    Some(Action::ClearSearch)
                } else {
                    self.search_query.clone_from(&q);
                    Some(Action::Search(q))
                }
            }
            KeyCode::Backspace => {
                input.pop();
                self.mode = Mode::Search(input);
                None
            }
            KeyCode::Char(c) if !c.is_control() => {
                if input.chars().count() < MAX_QUERY_CHARS {
                    input.push(c);
                }
                self.mode = Mode::Search(input);
                None
            }
            _ => {
                self.mode = Mode::Search(input);
                None
            }
        }
    }

    fn key_confirm(&mut self, key: KeyEvent, id: String, name: String) -> Option<Action> {
        match key.code {
            KeyCode::Char('y' | 'Y') => Some(Action::Delete(id)),
            KeyCode::Char('n' | 'N') | KeyCode::Esc => None,
            _ => {
                self.mode = Mode::ConfirmDelete { id, name };
                None
            }
        }
    }
}

/// `http` / `https` only; returns the trimmed URL or a short message.
pub fn validate_add_url(raw: &str) -> Result<String, &'static str> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("Enter a URL.");
    }
    match url::Url::parse(t) {
        Ok(u) if (u.scheme() == "http" || u.scheme() == "https") && u.host_str().is_some() => {
            Ok(t.to_owned())
        }
        Ok(_) => Err("Only http:// and https:// URLs can be added here."),
        Err(_) => Err("That is not a valid URL."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_url_validation() {
        assert!(validate_add_url("https://example.com/a.bin").is_ok());
        assert!(validate_add_url(" http://example.com ").is_ok());
        for bad in [
            "",
            "ftp://example.com/x",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "not a url",
            "https://",
            "magnet:?xt=urn:btih:x",
        ] {
            assert!(validate_add_url(bad).is_err(), "{bad}");
        }
    }
}
