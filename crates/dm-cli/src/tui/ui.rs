//! Renderer: `render(frame, &app)` draws the whole UI and nothing else, so it runs identically on
//! the crossterm backend and on `ratatui::backend::TestBackend`.
//!
//! **Security invariant (`T40`):** every string that came from the daemon reaches a `Span` / `Line`
//! / `Cell` only through [`safe`] (= [`sanitize_clamped`]). The few literals drawn directly are
//! compile-time constants of this file.

use std::ffi::OsStr;

use dm_protocol::v1::{DownloadState, DownloadSummary};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, TableState, Wrap};

use super::app::{Link, Mode, Origin, RowView, TuiApp};
use super::sanitize::sanitize_clamped;

/// Below this width the detail pane goes under the table and the table drops ETA / Size.
const WIDE: u16 = 100;
const BAR_CELLS: usize = 10;
/// The text mark of the brand kit. Only the help overlay shows it.
const LOGO: &str = include_str!("downdeck-ascii.txt");
/// The height at which the mark, all keys and the frame of the help overlay fit.
const HELP_WITH_LOGO: u16 = 24;

/// Every style of the UI that has a meaning. Nothing below names a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// The brand, progress and running downloads.
    pub accent: Style,
    /// Frames, labels and hints.
    pub chrome: Style,
    pub success: Style,
    pub warning: Style,
    pub danger: Style,
}

impl Theme {
    /// Cobalt on slate. The indexed colours have a contrast of at least 3:1 on light and on dark
    /// backgrounds, which the 16 basic colours do not promise.
    #[must_use]
    pub const fn downdeck() -> Self {
        const fn fg(index: u8) -> Style {
            Style::new().fg(Color::Indexed(index))
        }
        Self {
            accent: fg(33),
            chrome: fg(243),
            success: fg(28),
            warning: fg(136),
            danger: fg(196),
        }
    }

    /// No colour at all. Bold and reversed text and the labels carry the meaning.
    #[must_use]
    pub const fn no_color() -> Self {
        const PLAIN: Style = Style::new();
        Self {
            accent: PLAIN,
            chrome: PLAIN,
            success: PLAIN,
            warning: PLAIN,
            danger: PLAIN,
        }
    }

    /// The theme for a value of `NO_COLOR` (<https://no-color.org>): only a value that is not empty
    /// turns the colours off.
    #[must_use]
    pub fn for_no_color(value: Option<&OsStr>) -> Self {
        if value.is_some_and(|v| !v.is_empty()) {
            Self::no_color()
        } else {
            Self::downdeck()
        }
    }

    #[must_use]
    pub fn from_env() -> Self {
        Self::for_no_color(std::env::var_os("NO_COLOR").as_deref())
    }

    const fn state(&self, state: DownloadState) -> Style {
        match state {
            DownloadState::Completed => self.success,
            DownloadState::Failed | DownloadState::Cancelled => self.danger,
            DownloadState::Paused | DownloadState::AwaitingRefresh => self.warning,
            DownloadState::Queued => self.chrome,
            _ => self.accent,
        }
    }

    fn frame(&self) -> Block<'static> {
        Block::default()
            .borders(Borders::ALL)
            .border_style(self.chrome)
    }
}

/// Sanitizes untrusted text for display.
fn safe(raw: &str, max: usize) -> String {
    sanitize_clamped(raw, max)
}

fn kib(bytes: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.1} KiB", b / 1024.0)
    } else if b < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MiB", b / (1024.0 * 1024.0))
    } else {
        format!("{:.1} GiB", b / (1024.0 * 1024.0 * 1024.0))
    }
}

fn size_text(total: Option<u64>) -> String {
    total.map_or_else(|| "-".to_owned(), kib)
}

fn speed_text(bps: u64) -> String {
    if bps == 0 {
        "-".to_owned()
    } else {
        format!("{}/s", kib(bps))
    }
}

fn eta_text(eta: Option<u64>) -> String {
    match eta {
        None => "-".to_owned(),
        Some(s) if s < 60 => format!("{s}s"),
        Some(s) if s < 3600 => format!("{}m{:02}s", s / 60, s % 60),
        Some(s) => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

fn percent(row: &RowView) -> u64 {
    match row.summary.total_bytes {
        Some(t) if t > 0 => (row.summary.downloaded_bytes.saturating_mul(100) / t).min(100),
        _ => 0,
    }
}

fn bar(theme: &Theme, pct: u64) -> Line<'static> {
    let filled = usize::try_from(pct / 10)
        .unwrap_or(BAR_CELLS)
        .min(BAR_CELLS);
    Line::from(vec![
        Span::styled("\u{2588}".repeat(filled), theme.accent),
        Span::styled("\u{2591}".repeat(BAR_CELLS - filled), theme.chrome),
        Span::raw(format!(" {pct:>3}%")),
    ])
}

/// Fixed vocabulary: never daemon text.
const fn state_label(state: DownloadState) -> &'static str {
    match state {
        DownloadState::Queued => "Queued",
        DownloadState::Probing => "Probing",
        DownloadState::Running => "Running",
        DownloadState::Paused => "Paused",
        DownloadState::AwaitingRefresh => "Refresh?",
        DownloadState::Verifying => "Verifying",
        DownloadState::Finalizing => "Finalizing",
        DownloadState::Completed => "Done",
        DownloadState::Failed => "Failed",
        DownloadState::Cancelled => "Cancelled",
    }
}

/// Draws the whole UI.
pub fn render(frame: &mut Frame<'_>, app: &TuiApp) {
    let area = frame.area();
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(area);

    render_header(frame, header, app);
    if app.detail_open {
        let (table_area, detail_area) = if area.width >= WIDE {
            let [l, r] =
                Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)])
                    .areas(body);
            (l, r)
        } else {
            let [t, d] = Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(12.min(body.height / 2 + 2)),
            ])
            .areas(body);
            (t, d)
        };
        render_table(frame, table_area, app);
        render_detail(frame, detail_area, app);
    } else {
        render_table(frame, body, app);
    }
    render_footer(frame, footer, app);

    match &app.mode {
        Mode::Normal => {}
        Mode::AddUrl(input) => render_input(
            frame,
            area,
            &app.theme,
            "Add URL (http/https)",
            input,
            "Enter: add   Esc: cancel",
        ),
        Mode::Search(input) => render_input(
            frame,
            area,
            &app.theme,
            "Search history",
            input,
            "Enter: search   Esc: cancel",
        ),
        Mode::ConfirmDelete { name, .. } => render_confirm(frame, area, &app.theme, name),
        Mode::Help => render_help(frame, area, &app.theme),
    }
}

fn render_header(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let theme = &app.theme;
    let (origin, origin_style) = match &app.origin {
        Origin::Local => ("local".to_owned(), theme.success),
        Origin::Remote(host) => (format!("remote {}", safe(host, 60)), theme.warning),
    };
    let (link, link_style) = match app.link {
        Link::Live => ("live", theme.success),
        Link::Connecting => ("connecting", theme.warning),
        Link::Reconnecting => ("reconnecting", theme.danger),
    };
    let first = Line::from(vec![
        Span::styled("Downdeck", theme.accent.add_modifier(Modifier::BOLD)),
        Span::raw("  "),
        Span::styled(origin, origin_style),
        Span::raw(" \u{b7} "),
        Span::styled(link, link_style),
    ]);
    let count = |states: &[DownloadState]| {
        app.rows
            .iter()
            .filter(|r| states.contains(&r.summary.state))
            .count()
    };
    let active = count(&[
        DownloadState::Probing,
        DownloadState::Running,
        DownloadState::Verifying,
        DownloadState::Finalizing,
    ]);
    let second = Line::from(format!(
        "\u{2193} {}   active {}   queued {}   done {}   total {}",
        speed_text(app.global_bps),
        active,
        count(&[DownloadState::Queued]),
        count(&[DownloadState::Completed]),
        app.rows.len(),
    ));
    frame.render_widget(Paragraph::new(vec![first, second]), area);
}

fn render_table(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let wide = area.width >= 70;
    let title = if app.search_hits.is_some() {
        format!(" Search: {} ", safe(&app.search_query, 40))
    } else {
        " Downloads ".to_owned()
    };
    let block = app.theme.frame().title(title);

    let mut header = vec!["Name", "State", "Progress", "Speed"];
    if wide {
        header.extend(["ETA", "Size"]);
    }
    let header = Row::new(header.into_iter().map(Cell::from))
        .style(Style::new().add_modifier(Modifier::BOLD));

    let rows: Vec<Row<'_>> = app
        .visible()
        .iter()
        .map(|r| {
            let mut cells = vec![
                Cell::from(safe(&r.summary.filename, 120)),
                Cell::from(Span::styled(
                    state_label(r.summary.state),
                    app.theme.state(r.summary.state),
                )),
                Cell::from(bar(&app.theme, percent(r))),
                Cell::from(speed_text(r.speed_bps)),
            ];
            if wide {
                cells.push(Cell::from(eta_text(r.eta_secs)));
                cells.push(Cell::from(size_text(r.summary.total_bytes)));
            }
            Row::new(cells)
        })
        .collect();

    let widths: Vec<Constraint> = if wide {
        vec![
            Constraint::Fill(1),
            Constraint::Length(10),
            Constraint::Length(15),
            Constraint::Length(11),
            Constraint::Length(7),
            Constraint::Length(10),
        ]
    } else {
        vec![
            Constraint::Fill(1),
            Constraint::Length(10),
            Constraint::Length(15),
            Constraint::Length(9),
        ]
    };
    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
        .highlight_symbol("\u{25b6} ");
    let mut state = TableState::default();
    if !app.visible().is_empty() {
        state.select(Some(app.selected_index()));
    }
    frame.render_stateful_widget(table, area, &mut state);
    if app.visible().is_empty() {
        let msg = if app.search_hits.is_some() {
            "No downloads match your search."
        } else {
            "No downloads yet. Press a to add one."
        };
        let inner = Rect::new(area.x + 2, area.y + 2, area.width.saturating_sub(4), 1);
        if inner.width > 0 && area.height > 3 {
            frame.render_widget(Paragraph::new(msg), inner);
        }
    }
}

#[allow(clippy::too_many_lines)]
fn detail_lines(app: &TuiApp, summary: &DownloadSummary) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let kv = |k: &str, v: String| {
        Line::from(vec![
            Span::styled(format!("{k:<9}"), theme.chrome),
            Span::raw(v),
        ])
    };
    let mut lines = vec![
        kv("Name", safe(&summary.filename, 300)),
        kv("URL", safe(&summary.original_url, 300)),
    ];
    if let Some(d) = &app.detail {
        if let Some(u) = &d.final_url {
            lines.push(kv("Final URL", safe(u, 300)));
        }
        if let Some(h) = &summary.computed_blake3 {
            lines.push(kv("BLAKE3", safe(h, 80)));
        }
        if let Some(h) = &d.computed_sha256 {
            lines.push(kv("SHA-256", safe(h, 80)));
        }
        if !d.tags.is_empty() {
            let tags: Vec<String> = d.tags.iter().map(|t| safe(t, 40)).collect();
            lines.push(kv("Tags", tags.join(", ")));
        }
        if !d.notes.is_empty() {
            lines.push(kv("Notes", safe(&d.notes, 300)));
        }
        if let Some(e) = &d.error_message {
            lines.push(Line::from(vec![
                Span::styled(format!("{:<9}", "Error"), theme.danger),
                Span::raw(safe(e, 400)),
            ]));
        }
    }
    lines.push(kv(
        "Dest",
        safe(
            &summary
                .final_path
                .clone()
                .unwrap_or_else(|| summary.dest_dir.clone()),
            300,
        ),
    ));
    lines.push(kv("Category", safe(&summary.category, 60)));
    lines.push(kv(
        "Size",
        format!(
            "{} / {}",
            kib(summary.downloaded_bytes),
            size_text(summary.total_bytes)
        ),
    ));
    if let Some(code) = summary.error_code {
        lines.push(kv("Code", format!("{code:?}")));
    }
    lines.push(Line::raw(""));
    match &app.peers {
        None => lines.push(Line::styled("Peers: loading\u{2026}", theme.chrome)),
        Some(p) if !p.is_torrent => lines.push(Line::styled(
            "Peers: not a BitTorrent download",
            theme.chrome,
        )),
        Some(p) => {
            lines.push(Line::styled(
                format!(
                    "Peers: {}   from peers {}   from web seeds {}",
                    p.peer_count,
                    kib(p.bytes_from_peers),
                    kib(p.bytes_from_webseeds)
                ),
                Style::new().add_modifier(Modifier::BOLD),
            ));
            if p.peers_redacted {
                lines.push(Line::styled(
                    "Peer IPs are visible to local clients only.",
                    theme.warning,
                ));
            }
            for w in &p.webseeds {
                lines.push(Line::from(format!(
                    "  web seed {} \u{b7} {}{}",
                    safe(&w.host, 80),
                    kib(w.bytes_downloaded),
                    if w.evicted { " \u{b7} evicted" } else { "" }
                )));
            }
            for peer in &p.peers {
                lines.push(Line::from(format!(
                    "  {} \u{b7} {}{}",
                    safe(&peer.addr, 60),
                    kib(peer.bytes_downloaded),
                    if peer.evicted { " \u{b7} evicted" } else { "" }
                )));
            }
        }
    }
    lines
}

fn render_detail(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let block = app.theme.frame().title(" Details \u{b7} Peers ");
    let Some(row) = app.selected() else {
        frame.render_widget(Paragraph::new("Nothing selected.").block(block), area);
        return;
    };
    frame.render_widget(
        Paragraph::new(detail_lines(app, &row.summary))
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, app: &TuiApp) {
    let text = app.notice.as_ref().map_or_else(
        || {
            "j/k move  a add  / search  d details  p pause  r resume  c cancel  x delete  ? help  q quit"
                .to_owned()
        },
        |n| safe(n, 300),
    );
    let style = if app.notice.is_some() {
        app.theme.warning
    } else {
        app.theme.chrome
    };
    frame.render_widget(Paragraph::new(Line::styled(text, style)), area);
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

fn render_input(
    frame: &mut Frame<'_>,
    area: Rect,
    theme: &Theme,
    title: &str,
    input: &str,
    hint: &str,
) {
    let r = centered(area, 70, 5);
    frame.render_widget(Clear, r);
    let shown = safe(input, 200);
    let tail: String = {
        let n = shown.chars().count();
        let max = usize::from(r.width.saturating_sub(4));
        shown
            .chars()
            .skip(n.saturating_sub(max.saturating_sub(1)))
            .collect()
    };
    let lines = vec![
        Line::from(format!("{tail}\u{2588}")),
        Line::styled(hint.to_owned(), theme.chrome),
    ];
    frame.render_widget(
        Paragraph::new(lines).block(theme.frame().title(format!(" {title} "))),
        r,
    );
}

fn render_confirm(frame: &mut Frame<'_>, area: Rect, theme: &Theme, name: &str) {
    let r = centered(area, 60, 5);
    frame.render_widget(Clear, r);
    let lines = vec![
        Line::from(format!("Remove \"{}\" from the list?", safe(name, 40))),
        Line::styled("y: remove   n / Esc: cancel", theme.chrome),
    ];
    frame.render_widget(
        Paragraph::new(lines).block(theme.frame().title(" Confirm ")),
        r,
    );
}

fn render_help(frame: &mut Frame<'_>, area: Rect, theme: &Theme) {
    // On a smaller screen the keys are worth more than the mark.
    let logo = area.height >= HELP_WITH_LOGO;
    let r = centered(area, 56, if logo { HELP_WITH_LOGO } else { 13 });
    frame.render_widget(Clear, r);
    let rows = [
        "j / k, \u{2191} / \u{2193}    move",
        "g / G, Home / End   first / last",
        "d / Enter           details + peers",
        "a                   add a URL",
        "/                   search history",
        "p / r / c           pause / resume / cancel",
        "P / R               pause all / resume all",
        "x                   remove from the list",
        "Esc                 close pane / clear search",
        "?                   this help",
        "q / Ctrl+C          quit",
    ];
    let mut lines = Vec::new();
    if logo {
        let style = theme.accent.add_modifier(Modifier::BOLD);
        // Each line gets the same indent: centring them one by one would bend the mark.
        let width = LOGO.lines().map(str::len).max().unwrap_or(0);
        let indent = usize::from(r.width.saturating_sub(2)).saturating_sub(width) / 2;
        lines.extend(
            LOGO.lines()
                .map(|l| Line::styled(format!("{:indent$}{l}", ""), style)),
        );
        lines.push(Line::raw(""));
    }
    lines.extend(rows.into_iter().map(Line::from));
    frame.render_widget(
        Paragraph::new(lines).block(theme.frame().title(" Help \u{b7} any key closes ")),
        r,
    );
}
