//! Phase 6 M6.4 (`4.1`-`4.4`): `downdeck tui`, `downdeck peers` and the terminal-escape sanitizer (`T40`).
//!
//! * the escape-injection proof renders hostile data onto `ratatui::backend::TestBackend` and
//!   inspects EVERY cell;
//! * key handling is tested on the pure state machine;
//! * `downdeck tui` refuses non-TTY use with exit `2`;
//! * `downdeck peers` and the TUI data path run against the real daemon, locally and over `--remote`
//!   with a pinned certificate (skipped with a loud message unless a remote-capable daemon exists,
//!   or `DOWNDECK_REQUIRE_REMOTE_E2E=1`, as in `remote_cli.rs`).

#![cfg(feature = "tui")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use common::DOWNDECK;
#[cfg(feature = "remote")]
use common::start_live;
use common::{downdeck, remote_daemon, run};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use dm_cli::tui::app::{Action, Link, Mode, Origin, TuiApp};
use dm_cli::tui::sanitize::{is_bidi_control, sanitize_terminal_text};
use dm_cli::tui::{load_snapshot, ui};
use dm_protocol::v1::{
    ChecksumAlgo, ChecksumSpec, DownloadDetail, DownloadPeersResponse, DownloadState,
    DownloadSummary, FilePresence, PeerInfoView, PriorityMode, WebSeedStatusView,
};
use proptest::prelude::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

// ---------------------------------------------------------------------------------------------
// Hostile data
// ---------------------------------------------------------------------------------------------

const OSC52: &str = "\u{1b}]52;c;cHduZWQ=\u{07}";
const OSC8: &str = "\u{1b}]8;;https://evil.example/phish\u{1b}\\click-me\u{1b}]8;;\u{1b}\\";
const CSI_CLEAR: &str = "\u{1b}[2J\u{1b}[H";
const C1_CSI: &str = "\u{9b}31m";
const BIDI: &str = "\u{202e}";

/// A field value stuffed with every injection class.
fn hostile(label: &str) -> String {
    format!("{label}{OSC52}{OSC8}{CSI_CLEAR}{C1_CSI}\0{BIDI}\u{7}\u{8}\u{7f}-tail")
}

fn summary(id: &str, name: &str, state: DownloadState) -> DownloadSummary {
    DownloadSummary {
        id: id.to_owned(),
        state,
        original_url: hostile("https://example.com/"),
        filename: name.to_owned(),
        dest_dir: hostile("/downloads/"),
        final_path: Some(hostile("/downloads/final-")),
        total_bytes: Some(1_000_000),
        downloaded_bytes: 420_000,
        category: hostile("Cat"),
        priority_mode: PriorityMode::NormalSegmented,
        file_presence: FilePresence::Present,
        computed_blake3: Some(hostile("blake3-")),
        error_code: None,
        created_at: 1,
        updated_at: 2,
        completed_at: None,
        pause_reason: None,
    }
}

fn detail_for(s: &DownloadSummary) -> DownloadDetail {
    DownloadDetail {
        summary: s.clone(),
        final_url: Some(hostile("https://cdn.example/")),
        referrer_url: Some(hostile("https://ref.example/")),
        source_title: Some(hostile("title-")),
        accept_ranges: true,
        etag: None,
        last_modified: None,
        content_type: None,
        expected_checksum: Some(ChecksumSpec {
            algo: ChecksumAlgo::Sha256,
            hex: "00".repeat(32),
        }),
        computed_sha256: Some(hostile("sha256-")),
        tags: vec![hostile("tag1-"), hostile("tag2-")],
        notes: hostile("notes-"),
        error_message: Some(hostile("error-")),
        protocol: None,
        motw_mechanism: None,
        handoff: None,
        postproc_status: Some(hostile("status-")),
        postproc_message: Some(hostile("message-")),
        signature: None,
        request_header_names: Vec::new(),
        segments: Vec::new(),
    }
}

fn hostile_app(origin: Origin, redacted: bool) -> TuiApp {
    let mut app = TuiApp::new(origin);
    app.link = Link::Live;
    let rows = vec![
        summary("a", &hostile("evil-name-"), DownloadState::Running),
        summary("b", &hostile("second-"), DownloadState::Failed),
        summary("c", "plain.bin", DownloadState::Completed),
    ];
    let first = rows[0].clone();
    app.set_rows(rows);
    app.detail_open = true;
    app.selected_id = Some("a".to_owned());
    app.set_detail(detail_for(&first));
    app.set_peers(DownloadPeersResponse {
        id: "a".to_owned(),
        is_torrent: true,
        peer_count: 2,
        peers: if redacted {
            Vec::new()
        } else {
            vec![
                PeerInfoView {
                    addr: hostile("203.0.113.7:"),
                    bytes_downloaded: 1,
                    evicted: false,
                },
                PeerInfoView {
                    addr: hostile("198.51.100.9:"),
                    bytes_downloaded: 2,
                    evicted: true,
                },
            ]
        },
        peers_redacted: redacted,
        bytes_from_peers: 3,
        bytes_from_webseeds: 4,
        webseeds: vec![WebSeedStatusView {
            host: hostile("mirror.example"),
            bytes_downloaded: 4,
            evicted: false,
        }],
    });
    app.notice = Some(hostile("notice-"));
    app
}

/// Renders `app` and returns the whole screen as text, panicking on any non-printable cell.
fn render_checked(app: &TuiApp, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal.draw(|f| ui::render(f, app)).expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let mut screen = String::new();
    for (i, cell) in buffer.content().iter().enumerate() {
        for c in cell.symbol().chars() {
            assert!(
                !c.is_control(),
                "cell {i} ({}x{}) holds control character {c:?}: {:?}",
                width,
                height,
                cell.symbol()
            );
            assert!(!is_bidi_control(c), "cell {i} holds a bidi control {c:?}");
        }
        screen.push_str(cell.symbol());
    }
    screen
}

fn assert_no_payload_leaked(screen: &str, what: &str) {
    // `click-me` is the visible LABEL between two OSC 8 sequences: it stays, the URL must not.
    for leaked in ["cHduZWQ", "evil.example", "phish", "\u{1b}"] {
        assert!(!screen.contains(leaked), "{what}: leaked `{leaked}`");
    }
}

// ---------------------------------------------------------------------------------------------
// T40: TestBackend escape-injection proof
// ---------------------------------------------------------------------------------------------

#[test]
fn hostile_daemon_strings_never_reach_a_terminal_cell_at_120x36_and_80x24() {
    for origin in [Origin::Local, Origin::Remote(hostile("nas.example"))] {
        for (redacted, size) in [
            (false, (120, 36)),
            (true, (120, 36)),
            (false, (80, 24)),
            (true, (80, 24)),
        ] {
            let app = hostile_app(origin.clone(), redacted);
            let screen = render_checked(&app, size.0, size.1);
            assert_no_payload_leaked(&screen, &format!("{origin:?} redacted={redacted} {size:?}"));
            // The sanitized remains of the payload ARE visible (the data is shown, just defanged).
            assert!(screen.contains("evil-name-"), "file name still shown");
        }
    }
}

#[test]
fn every_mode_and_overlay_stays_clean_on_both_terminal_sizes() {
    let hostile_name = hostile("victim-");
    for size in [(120u16, 36u16), (80, 24)] {
        let base = hostile_app(Origin::Remote("nas.example".to_owned()), true);
        for mode in [
            Mode::Normal,
            Mode::Help,
            Mode::AddUrl("https://example.com/typed".to_owned()),
            Mode::Search("query".to_owned()),
            Mode::ConfirmDelete {
                id: "a".to_owned(),
                name: hostile_name.clone(),
            },
        ] {
            let mut app = base.clone();
            app.mode = mode.clone();
            let screen = render_checked(&app, size.0, size.1);
            assert_no_payload_leaked(&screen, &format!("{mode:?} {size:?}"));
        }
        // Detail pane closed, search results shown, empty list.
        let mut app = base.clone();
        app.detail_open = false;
        app.set_search_hits(vec![summary("z", &hostile("hit-"), DownloadState::Paused)]);
        app.search_query = hostile("q-");
        assert_no_payload_leaked(&render_checked(&app, size.0, size.1), "search");
        let empty = TuiApp::new(Origin::Local);
        render_checked(&empty, size.0, size.1);
    }
}

#[test]
fn degenerate_terminal_sizes_do_not_panic() {
    let app = hostile_app(Origin::Local, false);
    for (w, h) in [(1, 1), (10, 3), (20, 5), (40, 10), (200, 60)] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| ui::render(f, &app)).unwrap();
    }
}

#[test]
fn the_screen_shows_the_state_the_user_needs() {
    let mut app = hostile_app(Origin::Remote("nas.example:8443".to_owned()), true);
    app.set_stats(dm_protocol::v1::DownloadStatsResponse {
        global_bps: 2_500_000,
        ..Default::default()
    });
    let screen = render_checked(&app, 120, 36);
    for needle in [
        "Downdeck",
        "remote nas.example:8443",
        "live",
        "active 1",
        "Running",
        "Failed",
        "Done",
        "42%",
        "Peers: 2",
        "visible to local clients only",
        "mirror.example",
    ] {
        assert!(screen.contains(needle), "missing `{needle}` in:\n{screen}");
    }
    let mut local = hostile_app(Origin::Local, false);
    local.link = Link::Reconnecting;
    let screen = render_checked(&local, 80, 24);
    assert!(
        screen.contains("local") && screen.contains("reconnecting"),
        "{screen}"
    );
}

// ---------------------------------------------------------------------------------------------
// Sanitizer properties
// ---------------------------------------------------------------------------------------------

const ESC_CHAR: char = '\u{1b}';
const BEL_CHAR: char = '\u{7}';

fn forbidden(c: char) -> bool {
    c.is_control() || is_bidi_control(c)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// ANY string: the output has no ESC/BEL/C0/C1/DEL and no bidi control.
    #[test]
    fn arbitrary_text_comes_out_without_controls_or_bidi(s in any::<String>()) {
        let out = sanitize_terminal_text(&s);
        prop_assert!(!out.chars().any(forbidden), "{out:?}");
        prop_assert!(out.chars().count() <= s.chars().count());
    }

    /// Strings dense in escape introducers, terminators, parameters and controls.
    #[test]
    fn escape_dense_text_is_neutralized(
        s in "[\\x00-\\x1f\\x7f-\\u{9f}\\u{202a}-\\u{202e}\\u{2066}-\\u{2069}\\u{200e}\\u{200f}\\u{061c}\\[\\]\\\\PX^_0-9;?a-zA-Z =]{0,96}"
    ) {
        let out = sanitize_terminal_text(&s);
        prop_assert!(!out.chars().any(forbidden), "{s:?} -> {out:?}");
        prop_assert!(!out.contains(ESC_CHAR));
        prop_assert!(!out.contains(BEL_CHAR));
        prop_assert_eq!(sanitize_terminal_text(&out), out);
    }

    /// An OSC (any payload) is removed WITH its payload, whichever terminator ends it.
    #[test]
    fn osc_payloads_never_survive(payload in "[A-Za-z0-9+/=;:. ]{0,120}", term in 0usize..3) {
        let end = ["\u{7}", "\u{1b}\\", "\u{9c}"][term];
        let out = sanitize_terminal_text(&format!("pre\u{1b}]52;c;{payload}{end}post"));
        prop_assert_eq!(out, "prepost");
    }

    /// CSI with arbitrary parameter / intermediate bytes is removed whole.
    #[test]
    fn csi_sequences_never_survive(params in "[0-9;?<=>]{0,20}", inter in "[ -/]{0,3}", fin in "[@-~]") {
        let out = sanitize_terminal_text(&format!("a\u{1b}[{params}{inter}{fin}b"));
        prop_assert_eq!(out, "ab");
    }

    /// Ordinary text (letters, digits, spaces, punctuation without ESC) is left alone.
    #[test]
    fn ordinary_text_is_preserved(s in "[A-Za-z0-9 ._()\\[\\]-]{0,80}") {
        prop_assert_eq!(sanitize_terminal_text(&s), s);
    }
}

// ---------------------------------------------------------------------------------------------
// Keys and modals
// ---------------------------------------------------------------------------------------------

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn three_rows() -> TuiApp {
    let mut app = TuiApp::new(Origin::Local);
    app.set_rows(vec![
        summary("a", "one.bin", DownloadState::Running),
        summary("b", "two.bin", DownloadState::Paused),
        summary("c", "three.bin", DownloadState::Completed),
    ]);
    app
}

#[test]
fn navigation_keys_move_the_selection_within_bounds() {
    let mut app = three_rows();
    assert_eq!(app.selected_id.as_deref(), Some("a"));
    app.handle_key(key('j'));
    assert_eq!(app.selected_id.as_deref(), Some("b"));
    app.handle_key(press(KeyCode::Down));
    app.handle_key(key('j'));
    assert_eq!(app.selected_id.as_deref(), Some("c"), "clamped at the end");
    app.handle_key(key('k'));
    assert_eq!(app.selected_id.as_deref(), Some("b"));
    app.handle_key(key('g'));
    assert_eq!(app.selected_id.as_deref(), Some("a"));
    app.handle_key(key('G'));
    assert_eq!(app.selected_id.as_deref(), Some("c"));
    app.handle_key(press(KeyCode::Home));
    assert_eq!(app.selected_id.as_deref(), Some("a"));
    app.handle_key(press(KeyCode::End));
    assert_eq!(app.selected_id.as_deref(), Some("c"));
    app.handle_key(press(KeyCode::Up));
    assert_eq!(app.selected_id.as_deref(), Some("b"));
}

#[test]
fn row_actions_target_the_selected_download() {
    let mut app = three_rows();
    app.handle_key(key('j'));
    assert_eq!(app.handle_key(key('p')), Some(Action::Pause("b".into())));
    assert_eq!(app.handle_key(key('r')), Some(Action::Resume("b".into())));
    assert_eq!(app.handle_key(key('c')), Some(Action::Cancel("b".into())));
    assert_eq!(app.handle_key(key('P')), Some(Action::PauseAll));
    assert_eq!(app.handle_key(key('R')), Some(Action::ResumeAll));
    let mut empty = TuiApp::new(Origin::Local);
    assert_eq!(empty.handle_key(key('p')), None, "nothing selected");
}

#[test]
fn detail_pane_toggles_and_requests_the_peers_of_the_selection() {
    let mut app = three_rows();
    assert_eq!(
        app.handle_key(key('d')),
        Some(Action::LoadDetail("a".into()))
    );
    assert!(app.detail_open);
    // Moving while the pane is open reloads for the new row.
    assert_eq!(
        app.handle_key(key('j')),
        Some(Action::LoadDetail("b".into()))
    );
    assert_eq!(app.handle_key(press(KeyCode::Enter)), None);
    assert!(!app.detail_open);
    app.handle_key(press(KeyCode::Enter));
    assert!(app.detail_open);
    app.handle_key(press(KeyCode::Esc));
    assert!(!app.detail_open);
}

#[test]
fn add_dialog_validates_http_and_https_only() {
    let mut app = three_rows();
    assert_eq!(app.handle_key(key('a')), None);
    assert!(matches!(app.mode, Mode::AddUrl(_)));
    for c in "ftp://example.com/x".chars() {
        app.handle_key(key(c));
    }
    assert_eq!(app.handle_key(press(KeyCode::Enter)), None);
    assert!(
        matches!(app.mode, Mode::AddUrl(_)),
        "stays open on a bad URL"
    );
    assert!(app.notice.as_deref().unwrap_or("").contains("http"));
    for _ in 0..19 {
        app.handle_key(press(KeyCode::Backspace));
    }
    for c in "https://example.com/file.iso".chars() {
        app.handle_key(key(c));
    }
    assert_eq!(
        app.handle_key(press(KeyCode::Enter)),
        Some(Action::Add("https://example.com/file.iso".into()))
    );
    assert_eq!(app.mode, Mode::Normal);
    // Esc cancels.
    app.handle_key(key('a'));
    app.handle_key(press(KeyCode::Esc));
    assert_eq!(app.mode, Mode::Normal);
}

#[test]
fn search_mode_runs_and_clears_a_search() {
    let mut app = three_rows();
    app.handle_key(key('/'));
    for c in "iso".chars() {
        app.handle_key(key(c));
    }
    assert_eq!(
        app.handle_key(press(KeyCode::Enter)),
        Some(Action::Search("iso".into()))
    );
    app.set_search_hits(vec![summary("z", "linux.iso", DownloadState::Completed)]);
    assert_eq!(app.visible().len(), 1);
    assert_eq!(
        app.handle_key(press(KeyCode::Esc)),
        Some(Action::ClearSearch)
    );
    assert_eq!(app.visible().len(), 3);
}

#[test]
fn delete_needs_a_confirmation() {
    let mut app = three_rows();
    app.handle_key(key('x'));
    assert!(matches!(app.mode, Mode::ConfirmDelete { .. }));
    assert_eq!(app.handle_key(key('n')), None);
    assert_eq!(app.mode, Mode::Normal);
    app.handle_key(key('x'));
    assert_eq!(
        app.handle_key(key('z')),
        None,
        "other keys keep the prompt open"
    );
    assert!(matches!(app.mode, Mode::ConfirmDelete { .. }));
    assert_eq!(app.handle_key(key('y')), Some(Action::Delete("a".into())));
    assert_eq!(app.mode, Mode::Normal);
}

#[test]
fn help_overlay_and_quit_keys() {
    let mut app = three_rows();
    app.handle_key(key('?'));
    assert_eq!(app.mode, Mode::Help);
    assert_eq!(
        app.handle_key(key('q')),
        None,
        "the first key only closes the help overlay"
    );
    assert_eq!(app.mode, Mode::Normal);
    assert!(!app.should_quit);
    assert_eq!(app.handle_key(key('q')), Some(Action::Quit));
    assert!(app.should_quit);

    let mut ctrl = three_rows();
    ctrl.handle_key(key('a'));
    let c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(
        ctrl.handle_key(c),
        Some(Action::Quit),
        "Ctrl+C quits even from a modal"
    );
}

#[test]
fn key_release_events_are_ignored() {
    let mut app = three_rows();
    let mut release = key('j');
    release.kind = KeyEventKind::Release;
    assert_eq!(app.handle_key(release), None);
    assert_eq!(app.selected_id.as_deref(), Some("a"));
}

#[test]
fn live_events_patch_rows_and_a_lag_requests_a_resync() {
    use dm_protocol::v1::{DownloadEvent, DownloadProgressItem, ProgressBatch, ProtocolKind};
    let mut app = three_rows();
    app.apply_event(&DownloadEvent::ProgressBatch(ProgressBatch {
        seq: 1,
        ts_ms: 1,
        global_bps: 5000,
        items: vec![DownloadProgressItem {
            id: "a".into(),
            downloaded_bytes: 900_000,
            total_bytes: Some(1_000_000),
            speed_bps: 1234,
            eta_secs: Some(7),
            active_workers: 2,
            protocol: ProtocolKind::H2,
            segments: Vec::new(),
        }],
    }));
    assert_eq!(app.global_bps, 5000);
    assert_eq!(app.rows[0].speed_bps, 1234);
    assert_eq!(app.rows[0].summary.downloaded_bytes, 900_000);
    app.apply_event(&DownloadEvent::StateChanged {
        id: "a".into(),
        from: DownloadState::Running,
        to: DownloadState::Paused,
        ts_ms: 2,
    });
    assert_eq!(app.rows[0].summary.state, DownloadState::Paused);
    assert_eq!(app.rows[0].speed_bps, 0);
    assert!(!app.needs_resync);
    app.apply_event(&DownloadEvent::StateChanged {
        id: "unknown".into(),
        from: DownloadState::Queued,
        to: DownloadState::Running,
        ts_ms: 3,
    });
    assert!(app.needs_resync, "an unknown id asks for a reload");
    app.needs_resync = false;
    app.apply_event(&DownloadEvent::Lagged { missed: 9 });
    assert!(app.needs_resync);
}

// ---------------------------------------------------------------------------------------------
// Non-TTY refusal
// ---------------------------------------------------------------------------------------------

#[test]
fn tui_refuses_to_run_without_a_terminal_and_emits_no_escape_bytes() {
    // stdin = null, stdout/stderr = pipes: neither is a TTY.
    let mut cmd = downdeck(&["tui"]);
    cmd.stdin(Stdio::null());
    let (out, all) = run(cmd);
    assert_eq!(out.status.code(), Some(2), "{all}");
    assert!(all.contains("interactive terminal"), "{all}");
    assert!(
        out.stdout.is_empty(),
        "nothing may be written to a pipe: {:?}",
        out.stdout
    );
    assert!(!out.stdout.contains(&0x1b) && !out.stderr.contains(&0x1b));

    // With --remote the refusal comes first too (no key needed, nothing dialed).
    let mut remote = downdeck(&["--remote", "https://127.0.0.1:1", "tui"]);
    remote.stdin(Stdio::null());
    let (out, all) = run(remote);
    assert_eq!(out.status.code(), Some(2), "{all}");
    assert!(all.contains("interactive terminal"), "{all}");
}

// ---------------------------------------------------------------------------------------------
// Live daemon: `downdeck peers`, and the TUI data path, locally and over --remote
// ---------------------------------------------------------------------------------------------

/// A tiny valid single-file torrent with a public web seed (the pieces hash is never checked at
/// enqueue time).
fn tiny_torrent(name: &str) -> Vec<u8> {
    let mut info = Vec::new();
    info.extend_from_slice(b"d6:lengthi16384e4:name");
    info.extend_from_slice(format!("{}:{name}", name.len()).as_bytes());
    info.extend_from_slice(b"12:piece lengthi16384e6:pieces20:");
    info.extend_from_slice(&[7u8; 20]);
    info.extend_from_slice(b"e");
    let mut out = Vec::new();
    out.extend_from_slice(b"d4:info");
    out.extend_from_slice(&info);
    let url = format!("https://example.com/{name}");
    out.extend_from_slice(format!("8:url-listl{}:{url}ee", url.len()).as_bytes());
    out
}

struct LocalDaemon {
    child: Child,
    portable: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for LocalDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl LocalDaemon {
    fn start(daemon: &Path) -> Self {
        let dir = tempfile::tempdir().expect("tmp");
        let portable = dir.path().join("portable");
        let child = Command::new(daemon)
            .arg("--portable")
            .arg(&portable)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn local daemon");
        let me = Self {
            child,
            portable,
            _dir: dir,
        };
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let (out, _) = run(me.cmd(&["status"]));
            if out.status.success() {
                return me;
            }
            assert!(Instant::now() < deadline, "local daemon never became ready");
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let p = self.portable.to_string_lossy().into_owned();
        let mut full = vec!["--portable", p.as_str(), "--no-autostart"];
        full.extend_from_slice(args);
        downdeck(&full)
    }
}

fn json_of(out: &std::process::Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("json: {e}: {}", String::from_utf8_lossy(&out.stdout)))
}

#[test]
fn peers_command_over_local_ipc_returns_the_unredacted_view() {
    let Some(daemon) = remote_daemon() else {
        return;
    };
    let d = LocalDaemon::start(&daemon);
    let tmp = tempfile::tempdir().unwrap();
    let torrent = tmp.path().join("t.torrent");
    std::fs::write(&torrent, tiny_torrent("local-peers.bin")).unwrap();

    // HTTP download: not a torrent.
    let (out, all) = run(d.cmd(&[
        "--json",
        "add",
        "https://example.com/local-http.bin",
        "--paused",
    ]));
    assert!(out.status.success(), "{all}");
    let http_id = json_of(&out)["id"].as_str().unwrap().to_owned();
    let (out, all) = run(d.cmd(&["--json", "peers", &http_id]));
    assert!(out.status.success(), "{all}");
    let v = json_of(&out);
    assert_eq!(v["is_torrent"], false);
    assert_eq!(v["peers_redacted"], false);
    let (out, _) = run(d.cmd(&["peers", &http_id]));
    assert!(String::from_utf8_lossy(&out.stdout).contains("not a BitTorrent download"));

    // Torrent: local callers are NOT redacted.
    let (out, all) = run(d.cmd(&["--json", "add", "--torrent", &torrent.to_string_lossy()]));
    assert!(out.status.success(), "{all}");
    let tor_id = json_of(&out)["id"].as_str().unwrap().to_owned();
    let (out, all) = run(d.cmd(&["--json", "peers", &tor_id]));
    assert!(out.status.success(), "{all}");
    let v = json_of(&out);
    assert_eq!(v["is_torrent"], true, "{v}");
    assert_eq!(v["peers_redacted"], false, "local IPC must not redact: {v}");
    let (out, all) = run(d.cmd(&["peers", &tor_id]));
    assert!(out.status.success(), "{all}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("visible to local clients only"));

    // Unknown id is a clean error.
    let (out, all) = run(d.cmd(&["peers", "00000000-0000-0000-0000-000000000000"]));
    assert_eq!(out.status.code(), Some(1), "{all}");
}

#[cfg(feature = "remote")]
#[test]
fn peers_command_over_remote_pinned_tls_is_redacted_and_the_tui_data_path_works() {
    let Some(daemon) = remote_daemon() else {
        return;
    };
    let live = start_live(&daemon, "control");
    let tmp = tempfile::tempdir().unwrap();
    let torrent = tmp.path().join("t.torrent");
    std::fs::write(&torrent, tiny_torrent("remote-peers.bin")).unwrap();

    let (out, all) = run(live.cmd(
        &[
            "--json",
            "add",
            "https://example.com/remote-http.bin",
            "--paused",
        ],
        true,
    ));
    assert!(out.status.success(), "{all}");
    let http_id = json_of(&out)["id"].as_str().unwrap().to_owned();
    let (out, all) = run(live.cmd(
        &["--json", "add", "--torrent", &torrent.to_string_lossy()],
        true,
    ));
    assert!(out.status.success(), "{all}");
    let tor_id = json_of(&out)["id"].as_str().unwrap().to_owned();

    let (out, all) = run(live.cmd(&["--json", "peers", &http_id], true));
    assert!(out.status.success(), "{all}");
    assert_eq!(json_of(&out)["is_torrent"], false);

    let (out, all) = run(live.cmd(&["--json", "peers", &tor_id], true));
    assert!(out.status.success(), "{all}");
    let v = json_of(&out);
    assert_eq!(v["is_torrent"], true, "{v}");
    assert_eq!(
        v["peers_redacted"], true,
        "remote callers are redacted: {v}"
    );
    assert_eq!(v["peers"].as_array().map(Vec::len), Some(0));
    let (out, all) = run(live.cmd(&["peers", &tor_id], true));
    assert!(out.status.success(), "{all}");
    assert!(all.contains("visible to local clients only"), "{all}");
    assert!(!all.contains(&live.key), "the key must never be printed");

    // The TUI data path over --remote (same IpcClient, pinned certificate) fills a real screen.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        use dm_ipc::{IpcClient, TlsPolicy};
        use dm_protocol::Redacted;
        let pin = live.pin.parse().expect("pin");
        let client = IpcClient::connect_remote(
            &live.url,
            Redacted::new(live.key.clone()),
            TlsPolicy::PinnedLeaf(pin),
        )
        .expect("client");
        let (rows, stats) = load_snapshot(&client)
            .await
            .expect("snapshot over --remote");
        assert!(rows.iter().any(|r| r.id == http_id) && rows.iter().any(|r| r.id == tor_id));
        let mut app = TuiApp::new(Origin::Remote(live.url.clone()));
        app.set_rows(rows);
        app.set_stats(stats);
        app.link = Link::Live;
        let peers = client.download_peers(&tor_id).await.expect("peers");
        assert!(peers.peers_redacted);
        app.selected_id = Some(tor_id.clone());
        app.detail_open = true;
        app.set_peers(peers);
        let screen = render_checked(&app, 120, 36);
        assert!(
            screen.contains("remote-peers.bin") || screen.contains("remote-peers"),
            "{screen}"
        );
        assert!(screen.contains("visible to local clients only"), "{screen}");
    });
}

#[test]
fn the_tui_data_path_over_local_ipc_fills_a_real_screen() {
    let Some(daemon) = remote_daemon() else {
        return;
    };
    let d = LocalDaemon::start(&daemon);
    let (out, all) = run(d.cmd(&[
        "--json",
        "add",
        "https://example.com/local-screen.bin",
        "--paused",
    ]));
    assert!(out.status.success(), "{all}");
    let id = json_of(&out)["id"].as_str().unwrap().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let dirs = dm_platform::resolve_app_dirs(Some(&d.portable), None).expect("dirs");
        let client = dm_ipc::IpcClient::from_app_dirs(&dirs).expect("client");
        let (rows, stats) = load_snapshot(&client).await.expect("snapshot");
        assert!(rows.iter().any(|r| r.id == id));
        let mut app = TuiApp::new(Origin::Local);
        app.set_rows(rows);
        app.set_stats(stats);
        app.link = Link::Live;
        let screen = render_checked(&app, 80, 24);
        assert!(screen.contains("local-screen"), "{screen}");
        assert!(screen.contains("Paused"), "{screen}");
    });
}

// ---------------------------------------------------------------------------------------------
// Real pseudo-terminal (Linux): the terminal is restored on quit
// ---------------------------------------------------------------------------------------------

#[cfg(target_os = "linux")]
#[test]
fn tui_in_a_real_pty_enters_and_leaves_the_alternate_screen_and_quits_on_q() {
    use std::io::Write as _;
    let Some(daemon) = remote_daemon() else {
        return;
    };
    if Command::new("script").arg("--version").output().is_err() {
        assert!(
            std::env::var("DOWNDECK_REQUIRE_REMOTE_E2E").as_deref() != Ok("1"),
            "`script` (util-linux) is required for the pty test"
        );
        eprintln!("SKIPPED pty test: `script` is not installed");
        return;
    }
    let d = LocalDaemon::start(&daemon);
    let inner = format!(
        // A pty created without a parent terminal has size 0x0: give it one first.
        "stty rows 36 cols 120; exec {DOWNDECK} --portable '{}' --no-autostart tui",
        d.portable.to_string_lossy()
    );
    let mut child = Command::new("script")
        .args(["-qefc", &inner, "/dev/null"])
        .env("TERM", "xterm-256color")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn script");
    // Collect the pty output concurrently (the pipe must never fill up).
    let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let reader = {
        use std::io::Read as _;
        let mut stdout = child.stdout.take().expect("stdout");
        let sink = std::sync::Arc::clone(&captured);
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        })
    };
    let snapshot = || String::from_utf8_lossy(&captured.lock().unwrap()).into_owned();
    // 1. Wait until the UI has actually drawn (it connected to the daemon and rendered).
    let drawn_by = Instant::now() + Duration::from_secs(20);
    while !snapshot().contains("Downdeck") {
        assert!(
            Instant::now() < drawn_by,
            "the TUI never drew its header; pty output so far: {:?}",
            snapshot()
        );
        assert!(
            child.try_wait().unwrap().is_none(),
            "the TUI exited early: {:?}",
            snapshot()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // 2. Press `q` (repeatedly: keystrokes typed before raw mode may be discarded) until it exits.
    let mut stdin = child.stdin.take().expect("stdin");
    let quit_by = Instant::now() + Duration::from_secs(20);
    let status = loop {
        let _ = stdin.write_all(b"q");
        let _ = stdin.flush();
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        assert!(
            Instant::now() < quit_by,
            "the TUI did not quit on `q`; pty output: {:?}",
            snapshot()
        );
        std::thread::sleep(Duration::from_millis(300));
    };
    drop(stdin);
    reader.join().unwrap();
    let screen = snapshot();
    assert!(status.success(), "exit {status:?}: {screen:?}");
    assert!(screen.contains("\u{1b}[?1049h"), "alternate screen entered");
    assert!(
        screen.contains("\u{1b}[?1049l"),
        "alternate screen left on quit"
    );
    assert!(screen.contains("Downdeck"), "the UI was drawn");
    let enter = screen.rfind("\u{1b}[?1049h").unwrap();
    let leave = screen.rfind("\u{1b}[?1049l").unwrap();
    assert!(leave > enter, "restore must come after the last enter");
}

#[test]
fn chunk_sanity_of_the_tiny_torrent_fixture() {
    let t = tiny_torrent("x.bin");
    assert!(t.starts_with(b"d4:infod6:lengthi16384e4:name5:x.bin"));
    assert!(t.ends_with(b"ee"));
}
