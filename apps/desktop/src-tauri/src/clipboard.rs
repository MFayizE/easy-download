//! Rust-only opt-in desktop clipboard URL monitor (`arboard 3.7.0`, ZERO WebView exposure).
//!
//! Security & privacy invariants:
//! - Strictly **OFF** by default.
//! - Polls only while enabled AND the main window is visible; stops immediately
//!   when disabled or when destroyed to tray.
//! - Accepts ONLY a single trimmed valid `http://` or `https://` URL (`<= 8 KiB`,
//!   zero userinfo/credentials, zero multi-line text).
//! - Emits `"clipboard-url"` as a calm in-app toast prompt — **never** auto-enqueues!

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::validate::validate_url;
use crate::window::MAIN_LABEL;

/// Debounce / poll interval for the Rust-side clipboard watcher (`500 ms`).
pub const CLIPBOARD_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Strictly validates candidate clipboard text before prompting the user.
/// Rejects multi-line text, non-HTTP(S) schemes, credentials, control chars, or `> 8 KiB`.
#[must_use]
pub fn filter_clipboard_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 {
        return None;
    }
    if trimmed.contains(['\n', '\r']) || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let validated = validate_url(trimmed).ok()?;
    let parsed = url::Url::parse(&validated).ok()?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    Some(validated)
}

/// Manages a cancellable background Rust polling thread for clipboard URL detection.
///
/// The thread exits immediately (dropping `arboard::Clipboard`) whenever disabled **or**
/// parked on minimize-to-tray so tray-idle wakes `0` times per second.
pub struct ClipboardMonitor {
    enabled: Arc<AtomicBool>,
    parked: Arc<AtomicBool>,
    last_seen: Arc<Mutex<Option<String>>>,
    running: Arc<AtomicBool>,
    wake: Arc<(Mutex<u64>, Condvar)>,
}

impl Default for ClipboardMonitor {
    fn default() -> Self {
        Self::new(false)
    }
}

impl ClipboardMonitor {
    #[must_use]
    pub fn new(initial_enabled: bool) -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(initial_enabled)),
            parked: Arc::new(AtomicBool::new(false)),
            last_seen: Arc::new(Mutex::new(None)),
            running: Arc::new(AtomicBool::new(false)),
            wake: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn signal_wake(&self) {
        if let Ok(mut epoch) = self.wake.0.lock() {
            *epoch = epoch.wrapping_add(1);
            self.wake.1.notify_all();
        }
    }

    /// Stops the polling thread immediately (dropping `arboard::Clipboard`) while keeping the
    /// user's opt-in `enabled` preference intact for tray restore.
    pub fn park(&self) {
        self.parked.store(true, Ordering::SeqCst);
        self.signal_wake();
    }

    /// Unparks and restarts the polling thread when the main window is shown/recreated and the
    /// user opted into clipboard monitoring.
    pub fn resume_if_enabled<R: Runtime>(&self, app: &AppHandle<R>) {
        self.parked.store(false, Ordering::SeqCst);
        if self.enabled.load(Ordering::SeqCst) {
            self.ensure_task_started(app);
        }
    }

    pub fn set_enabled<R: Runtime>(&self, app: &AppHandle<R>, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
        if !enabled {
            if let Ok(mut g) = self.last_seen.lock() {
                *g = None;
            }
            self.signal_wake();
            return;
        }
        if !self.parked.load(Ordering::SeqCst) {
            self.ensure_task_started(app);
        }
    }

    fn ensure_task_started<R: Runtime>(&self, app: &AppHandle<R>) {
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let enabled = Arc::clone(&self.enabled);
        let parked = Arc::clone(&self.parked);
        let last_seen = Arc::clone(&self.last_seen);
        let running = Arc::clone(&self.running);
        let wake = Arc::clone(&self.wake);
        let handle = app.clone();

        std::thread::spawn(move || {
            let mut clipboard = arboard::Clipboard::new().ok();
            // Seed with current clipboard text so turning on the toggle doesn't immediately nag.
            if let Some(cb) = clipboard.as_mut()
                && let Ok(cur) = cb.get_text()
                && let Some(u) = filter_clipboard_url(&cur)
                && let Ok(mut g) = last_seen.lock()
            {
                *g = Some(u);
            }

            let mut last_gen = wake.0.lock().map_or(0, |g| *g);
            while enabled.load(Ordering::SeqCst) && !parked.load(Ordering::SeqCst) {
                if let Ok(guard) = wake.0.lock() {
                    let res = wake
                        .1
                        .wait_timeout_while(guard, CLIPBOARD_POLL_INTERVAL, |g| *g == last_gen);
                    if let Ok((g, _)) = res {
                        last_gen = *g;
                    }
                } else {
                    std::thread::sleep(CLIPBOARD_POLL_INTERVAL);
                }
                if !enabled.load(Ordering::SeqCst) || parked.load(Ordering::SeqCst) {
                    break;
                }
                let main_visible = handle
                    .get_webview_window(MAIN_LABEL)
                    .and_then(|w| w.is_visible().ok())
                    .unwrap_or(false);
                if !main_visible {
                    continue;
                }
                if clipboard.is_none() {
                    clipboard = arboard::Clipboard::new().ok();
                }
                let Some(cb) = clipboard.as_mut() else {
                    continue;
                };
                let Ok(text) = cb.get_text() else {
                    continue;
                };
                let Some(url) = filter_clipboard_url(&text) else {
                    continue;
                };
                let is_new = last_seen.lock().is_ok_and(|mut g| {
                    if g.as_deref() == Some(url.as_str()) {
                        false
                    } else {
                        *g = Some(url.clone());
                        true
                    }
                });
                if is_new {
                    let _ = handle.emit("clipboard-url", serde_json::json!({ "url": url }));
                }
            }
            drop(clipboard);
            running.store(false, Ordering::SeqCst);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::filter_clipboard_url;

    #[test]
    fn accepts_only_clean_single_http_or_https_urls() {
        assert_eq!(
            filter_clipboard_url("  https://example.com/archive.zip \n"),
            Some("https://example.com/archive.zip".to_owned())
        );
        assert_eq!(
            filter_clipboard_url("http://cdn.example.org/file.iso"),
            Some("http://cdn.example.org/file.iso".to_owned())
        );
        assert_eq!(filter_clipboard_url("not a url"), None);
        assert_eq!(filter_clipboard_url("file:///etc/passwd"), None);
        assert_eq!(filter_clipboard_url("javascript:alert(1)"), None);
        assert_eq!(
            filter_clipboard_url("https://user:pass@example.com/file.zip"),
            None
        );
        assert_eq!(
            filter_clipboard_url("https://a.example/1\nhttps://b.example/2"),
            None
        );
        assert_eq!(
            filter_clipboard_url(&format!("https://example.com/{}", "a".repeat(8200))),
            None
        );
    }
}
