//! Terminal lifecycle (RAII guard + panic hook) and the live event loop.

use std::io::{self, IsTerminal as _, Stdout};
use std::sync::Arc;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossterm::cursor::Show;
use crossterm::event::{self, Event, KeyEvent};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use dm_ipc::{IpcClient, IpcError};
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadEvent, DownloadPeersResponse, DownloadStatsResponse,
    DownloadSummary, ListFilter, ResumeRequest,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};

use super::app::{Action, Link, Origin, TuiApp};
use super::sanitize::sanitize_clamped;
use super::ui;

/// Render cadence: at most 10 frames per second, however many events arrive.
const RENDER_INTERVAL: Duration = Duration::from_millis(100);
/// First / last reconnect delay of the event stream.
const BACKOFF_MIN: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(5);
/// Detail / peers refresh while the pane is open.
const DETAIL_REFRESH: Duration = Duration::from_secs(2);
/// Minimum spacing between list reloads triggered by `Lagged` / unknown ids.
const RESYNC_MIN_GAP: Duration = Duration::from_secs(1);
const PAGE: u32 = 500;
const MAX_ROWS: usize = 2_000;

/// Why the TUI could not start.
#[derive(Debug)]
pub enum TuiError {
    /// stdin or stdout is not an interactive terminal.
    NotATty,
    Terminal(io::Error),
}

impl std::fmt::Display for TuiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotATty => f.write_str(
                "`downdeck tui` needs an interactive terminal (stdin and stdout must both be a TTY); \
                 use `downdeck list --json` or `downdeck status --watch` in scripts and pipes",
            ),
            Self::Terminal(e) => write!(f, "terminal error: {e}"),
        }
    }
}

impl std::error::Error for TuiError {}

impl From<io::Error> for TuiError {
    fn from(e: io::Error) -> Self {
        Self::Terminal(e)
    }
}

/// Refuses to run unless stdin AND stdout are terminals: raw mode and escape sequences must never
/// be written into a pipe or a file.
pub fn require_tty() -> Result<(), TuiError> {
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        Ok(())
    } else {
        Err(TuiError::NotATty)
    }
}

// ---------------------------------------------------------------------------------------------
// Terminal guard
// ---------------------------------------------------------------------------------------------

/// Leaves raw mode and the alternate screen and re-shows the cursor. Idempotent and infallible on
/// purpose: it runs from `Drop`, from the panic hook and from error paths.
fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
}

static PANIC_HOOK: Once = Once::new();

/// Restores the terminal BEFORE the previous panic hook prints, so a panic message is readable and
/// the shell is never left in raw mode / the alternate screen.
fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal();
            previous(info);
        }));
    });
}

/// RAII owner of the terminal session: raw mode + alternate screen while alive, restored on drop
/// (normal exit, `?` early return, and - through the hook - panics).
pub struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    /// Enters raw mode and the alternate screen.
    pub fn enter() -> io::Result<Self> {
        install_panic_hook();
        enable_raw_mode()?;
        if let Err(e) = execute!(io::stdout(), EnterAlternateScreen) {
            restore_terminal();
            return Err(e);
        }
        match Terminal::new(CrosstermBackend::new(io::stdout())) {
            Ok(terminal) => Ok(Self { terminal }),
            Err(e) => {
                restore_terminal();
                Err(e)
            }
        }
    }

    pub fn draw(&mut self, app: &TuiApp) -> io::Result<()> {
        self.terminal.draw(|f| ui::render(f, app)).map(|_| ())
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
        let _ = self.terminal.show_cursor();
    }
}

// ---------------------------------------------------------------------------------------------
// Data
// ---------------------------------------------------------------------------------------------

/// Reloads the list (paged) and the stats - the one data path of both the loop and the tests.
pub async fn load_snapshot(
    client: &IpcClient,
) -> Result<(Vec<DownloadSummary>, DownloadStatsResponse), IpcError> {
    let mut rows = Vec::new();
    let mut cursor: Option<String> = None;
    while rows.len() < MAX_ROWS {
        let page = client
            .list_downloads(&ListFilter::default(), Some(PAGE), cursor.as_deref())
            .await?;
        rows.extend(page.items);
        match page.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    let stats = client.stats().await?;
    Ok((rows, stats))
}

/// Operator-facing text for an API failure (server text is sanitized; `403` is explained).
#[must_use]
pub fn user_message(err: &IpcError) -> String {
    match err {
        IpcError::Api { status: 403, .. } => {
            "Not allowed with this key (a read-only key cannot change anything)".to_owned()
        }
        IpcError::Unauthorized(_) => "The daemon rejected this session; check your key".to_owned(),
        IpcError::Api { message, .. } => sanitize_clamped(message, 160),
        other => sanitize_clamped(&other.to_string(), 160),
    }
}

enum Msg {
    Key(KeyEvent),
    Resize,
    Event(DownloadEvent),
    Link(Link),
    Snapshot(Vec<DownloadSummary>, DownloadStatsResponse),
    Detail(Box<DownloadDetail>),
    Peers(Box<DownloadPeersResponse>),
    SearchHits(Vec<DownloadSummary>),
    Notice(String),
    Resync,
}

// ---------------------------------------------------------------------------------------------
// Event loop
// ---------------------------------------------------------------------------------------------

/// Runs the TUI until the user quits. The caller has already checked [`require_tty`].
pub async fn run(client: IpcClient, origin: Origin) -> Result<(), TuiError> {
    let mut guard = TerminalGuard::enter()?;
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let stop = Arc::new(AtomicBool::new(false));

    // Keyboard: a plain thread (crossterm's reader blocks).
    let key_tx = tx.clone();
    let key_stop = Arc::clone(&stop);
    let key_thread = std::thread::spawn(move || {
        while !key_stop.load(Ordering::Relaxed) {
            if event::poll(Duration::from_millis(100)).unwrap_or(false) {
                let msg = match event::read() {
                    Ok(Event::Key(k)) => Msg::Key(k),
                    Ok(Event::Resize(..)) => Msg::Resize,
                    Ok(_) => continue,
                    Err(_) => break,
                };
                if key_tx.send(msg).is_err() {
                    break;
                }
            }
        }
    });

    let stream_task = tokio::spawn(event_stream(client.clone(), tx.clone()));
    let mut app = TuiApp::new(origin);
    app.theme = ui::Theme::from_env();
    let mut dirty = true;
    let mut last_resync = Instant::now()
        .checked_sub(RESYNC_MIN_GAP)
        .unwrap_or_else(Instant::now);
    let mut last_detail = Instant::now();
    let mut render_tick = tokio::time::interval(RENDER_INTERVAL);
    render_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let result = loop {
        tokio::select! {
            Some(msg) = rx.recv() => {
                dirty = true;
                match msg {
                    Msg::Key(k) => {
                        if let Some(action) = app.handle_key(k) {
                            if action == Action::Quit {
                                break Ok(());
                            }
                            execute_action(&client, &tx, action);
                        }
                    }
                    Msg::Resize => {}
                    Msg::Event(e) => app.apply_event(&e),
                    Msg::Link(l) => app.link = l,
                    Msg::Snapshot(rows, stats) => {
                        app.set_rows(rows);
                        app.set_stats(stats);
                    }
                    Msg::Detail(d) => app.set_detail(*d),
                    Msg::Peers(p) => app.set_peers(*p),
                    Msg::SearchHits(h) => app.set_search_hits(h),
                    Msg::Notice(n) => app.notice = Some(n),
                    Msg::Resync => app.needs_resync = true,
                }
            }
            _ = render_tick.tick() => {
                if app.needs_resync && last_resync.elapsed() >= RESYNC_MIN_GAP {
                    last_resync = Instant::now();
                    app.needs_resync = false;
                    spawn_resync(&client, &tx);
                }
                if app.detail_open && last_detail.elapsed() >= DETAIL_REFRESH {
                    last_detail = Instant::now();
                    if let Some(row) = app.selected() {
                        spawn_detail(&client, &tx, row.summary.id.clone());
                    }
                }
                if dirty {
                    dirty = false;
                    if let Err(e) = guard.draw(&app) {
                        break Err(TuiError::Terminal(e));
                    }
                }
            }
        }
    };

    stop.store(true, Ordering::Relaxed);
    stream_task.abort();
    drop(guard); // restore the terminal before anything else can print
    let _ = key_thread.join();
    result
}

fn spawn_resync(client: &IpcClient, tx: &mpsc::UnboundedSender<Msg>) {
    let (c, tx) = (client.clone(), tx.clone());
    tokio::spawn(async move {
        match load_snapshot(&c).await {
            Ok((rows, stats)) => {
                let _ = tx.send(Msg::Snapshot(rows, stats));
            }
            Err(e) => {
                let _ = tx.send(Msg::Notice(user_message(&e)));
            }
        }
    });
}

fn spawn_detail(client: &IpcClient, tx: &mpsc::UnboundedSender<Msg>, id: String) {
    let (c, tx) = (client.clone(), tx.clone());
    tokio::spawn(async move {
        if let Ok(d) = c.get_download(&id).await {
            let _ = tx.send(Msg::Detail(Box::new(d)));
        }
        if let Ok(p) = c.download_peers(&id).await {
            let _ = tx.send(Msg::Peers(Box::new(p)));
        }
    });
}

/// Carries out one user request against the daemon; failures become a footer notice.
fn execute_action(client: &IpcClient, tx: &mpsc::UnboundedSender<Msg>, action: Action) {
    let (c, tx) = (client.clone(), tx.clone());
    match action {
        Action::LoadDetail(id) => spawn_detail(&c, &tx, id),
        Action::ClearSearch => {
            let _ = tx.send(Msg::Resync);
        }
        Action::Search(q) => {
            tokio::spawn(async move {
                match c.search_history(&q, None, Some(200), None).await {
                    Ok(r) => {
                        let _ = tx.send(Msg::SearchHits(r.items));
                    }
                    Err(e) => {
                        let _ = tx.send(Msg::Notice(user_message(&e)));
                    }
                }
            });
        }
        Action::Quit => {}
        other => {
            tokio::spawn(async move {
                let (done, res): (&str, Result<(), IpcError>) = match other {
                    Action::Pause(id) => ("Paused", c.pause(&id).await),
                    Action::Resume(id) => {
                        ("Resumed", c.resume(&id, ResumeRequest::default()).await)
                    }
                    Action::Cancel(id) => {
                        ("Cancelled", c.cancel(&id, CancelRequest::default()).await)
                    }
                    Action::Delete(id) => ("Removed", c.delete_download(&id, false).await),
                    Action::PauseAll => ("Paused all", c.pause_all().await.map(|_| ())),
                    Action::ResumeAll => ("Resumed all", c.resume_all(false).await.map(|_| ())),
                    Action::Add(url) => ("Added", add_url(&c, url).await),
                    _ => return,
                };
                let msg = match res {
                    Ok(()) => Msg::Notice(done.to_owned()),
                    Err(e) => Msg::Notice(user_message(&e)),
                };
                let _ = tx.send(msg);
                let _ = tx.send(Msg::Resync);
            });
        }
    }
}

async fn add_url(client: &IpcClient, url: String) -> Result<(), IpcError> {
    use dm_protocol::v1::{EnqueueRequest, PriorityMode};
    let req = EnqueueRequest {
        url,
        referrer_url: None,
        source_title: None,
        headers: std::collections::BTreeMap::new(),
        dest_dir: None,
        filename: None,
        priority_mode: PriorityMode::NormalSegmented,
        expected_checksum: None,
        proxy: None,
        max_conns: None,
        max_bps: None,
        allow_private_network: false,
        start_paused: false,
        tags: Vec::new(),
        notes: None,
        allowed_hosts: None,
        idempotency_key: None,
        scheme: dm_protocol::v1::SchemeOptions::default(),
    };
    client.enqueue(&req).await.map(|_| ())
}

/// Live event stream with reconnect backoff (`250 ms .. 5 s`); every (re)connect asks the loop for
/// a full resync, as does a `Lagged` event (handled in [`TuiApp::apply_event`]).
async fn event_stream(client: IpcClient, tx: mpsc::UnboundedSender<Msg>) {
    let mut backoff = BACKOFF_MIN;
    loop {
        if let Ok(mut stream) = client.subscribe_events(Some(100)).await {
            backoff = BACKOFF_MIN;
            if tx.send(Msg::Link(Link::Live)).is_err() || tx.send(Msg::Resync).is_err() {
                return;
            }
            while let Ok(Some(evt)) = stream.next_event().await {
                if tx.send(Msg::Event(evt)).is_err() {
                    return;
                }
            }
        }
        if tx.send(Msg::Link(Link::Reconnecting)).is_err() {
            return;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}
