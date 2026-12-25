//! Coalescer of the OS notifications, for silent mode and for the time in which the main window is
//! closed or another program is in front (docs/design/MASTER.md §5.5).
//!
//! Coalesces bursts of `Completed`, `DownloadFailed`, and `SmartRefreshRequired` events to at most
//! **1 notification per 2 seconds** (rolling up bursts into e.g. `"12 downloads completed"`).
//! Never raises, restores, or focuses any application window.

use std::time::{Duration, Instant};

/// Minimum interval between emitted OS notifications (`2 s`).
pub const COALESCE_WINDOW: Duration = Duration::from_secs(2);

/// Events that are worth a notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotifyKind {
    Completed { filename: String },
    Failed { filename: String, reason: String },
    RefreshRequired { filename: String },
    PasswordRequired { filename: String },
}

/// Ready-to-display coalesced OS notification payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationMessage {
    pub title: String,
    pub body: String,
}

/// The sentence for the user, without the technical part after "Details:".
#[must_use]
pub fn short_reason(message: &str) -> &str {
    message.split(" Details: ").next().unwrap_or(message)
}

/// Stateful rate-limiter guaranteeing `<= 1` OS notification per [`COALESCE_WINDOW`].
#[derive(Debug, Default)]
pub struct NotificationCoalescer {
    last_sent: Option<Instant>,
    completed_count: u32,
    failed_count: u32,
    refresh_count: u32,
    password_count: u32,
    last_completed_name: Option<String>,
    last_failed_name: Option<String>,
    last_refresh_name: Option<String>,
    last_password_name: Option<String>,
}

impl NotificationCoalescer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a notification-eligible event and immediately returns a message if the coalescing
    /// window has elapsed since the last emission (or if none has ever been emitted).
    pub fn record(&mut self, kind: NotifyKind, now: Instant) -> Option<NotificationMessage> {
        match kind {
            NotifyKind::Completed { filename } => {
                self.completed_count = self.completed_count.saturating_add(1);
                self.last_completed_name = Some(filename);
            }
            NotifyKind::Failed { filename, reason } => {
                self.failed_count = self.failed_count.saturating_add(1);
                self.last_failed_name = Some(if reason.is_empty() {
                    filename
                } else {
                    format!("{filename}\n{reason}")
                });
            }
            NotifyKind::RefreshRequired { filename } => {
                self.refresh_count = self.refresh_count.saturating_add(1);
                self.last_refresh_name = Some(filename);
            }
            NotifyKind::PasswordRequired { filename } => {
                self.password_count = self.password_count.saturating_add(1);
                self.last_password_name = Some(filename);
            }
        }
        self.flush_if_due(now)
    }

    /// Emits a rollup notification if pending events exist and `COALESCE_WINDOW` has elapsed.
    pub fn flush_if_due(&mut self, now: Instant) -> Option<NotificationMessage> {
        let total = self.pending_total();
        if total == 0 {
            return None;
        }
        if let Some(last) = self.last_sent
            && now.saturating_duration_since(last) < COALESCE_WINDOW
        {
            return None;
        }
        self.last_sent = Some(now);
        Some(self.drain_message())
    }

    #[must_use]
    pub const fn pending_total(&self) -> u32 {
        self.completed_count
            .saturating_add(self.failed_count)
            .saturating_add(self.refresh_count)
            .saturating_add(self.password_count)
    }

    fn drain_message(&mut self) -> NotificationMessage {
        let c = std::mem::take(&mut self.completed_count);
        let f = std::mem::take(&mut self.failed_count);
        let r = std::mem::take(&mut self.refresh_count);
        let p = std::mem::take(&mut self.password_count);
        let c_name = self.last_completed_name.take();
        let f_name = self.last_failed_name.take();
        let r_name = self.last_refresh_name.take();
        let p_name = self.last_password_name.take();

        if c > 0 && f == 0 && r == 0 && p == 0 {
            if c == 1 {
                return NotificationMessage {
                    title: "Download completed".to_owned(),
                    body: c_name.unwrap_or_else(|| "1 download finished".to_owned()),
                };
            }
            return NotificationMessage {
                title: "Downloads completed".to_owned(),
                body: format!("{c} downloads completed"),
            };
        }
        if f > 0 && c == 0 && r == 0 && p == 0 {
            if f == 1 {
                return NotificationMessage {
                    title: "Download failed".to_owned(),
                    body: f_name.unwrap_or_else(|| "1 download failed".to_owned()),
                };
            }
            return NotificationMessage {
                title: "Downloads failed".to_owned(),
                body: format!("{f} downloads failed"),
            };
        }
        if r > 0 && c == 0 && f == 0 && p == 0 {
            if r == 1 {
                return NotificationMessage {
                    title: "A download needs a new link".to_owned(),
                    body: r_name.unwrap_or_else(|| "1 download needs a new link".to_owned()),
                };
            }
            return NotificationMessage {
                title: "Downloads need a new link".to_owned(),
                body: format!("{r} downloads need a new link"),
            };
        }
        if p == 1 && c == 0 && f == 0 && r == 0 {
            return NotificationMessage {
                title: "An archive needs its password".to_owned(),
                body: p_name.unwrap_or_else(|| "1 archive needs a password".to_owned()),
            };
        }

        let mut parts = Vec::new();
        if c > 0 {
            parts.push(format!("{c} completed"));
        }
        if f > 0 {
            parts.push(format!("{f} failed"));
        }
        if r > 0 {
            parts.push(format!("{r} need a new link"));
        }
        if p > 0 {
            parts.push(format!("{p} need a password"));
        }
        NotificationMessage {
            title: "Downdeck".to_owned(),
            body: parts.join(" · "),
        }
    }
}

/// Sends an OS-native notification strictly from Rust (`tauri-plugin-notification` is never
/// exposed to the WebView). Never raises or focuses any window.
pub fn send_os_notification<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    msg: &NotificationMessage,
) {
    use tauri_plugin_notification::NotificationExt as _;
    let _ = app
        .notification()
        .builder()
        .title(&msg.title)
        .body(&msg.body)
        .show();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_burst_to_at_most_one_notification_per_two_seconds() {
        let mut c = NotificationCoalescer::new();
        let t0 = Instant::now();

        let first = c.record(
            NotifyKind::Completed {
                filename: "a.iso".into(),
            },
            t0,
        );
        assert_eq!(
            first,
            Some(NotificationMessage {
                title: "Download completed".into(),
                body: "a.iso".into(),
            })
        );

        // Next 12 completions within 1.5 s must coalesce and NOT fire early.
        for i in 0..12 {
            let msg = c.record(
                NotifyKind::Completed {
                    filename: format!("f{i}.bin"),
                },
                t0 + Duration::from_millis(100 * (i + 1)),
            );
            assert!(msg.is_none(), "must suppress inside 2 s window (i={i})");
        }
        assert_eq!(c.pending_total(), 12);

        // Still suppressed at 1999 ms.
        assert!(c.flush_if_due(t0 + Duration::from_millis(1999)).is_none());

        // Flushes at 2000 ms as a single rollup.
        let rollup = c.flush_if_due(t0 + Duration::from_secs(2)).expect("rollup");
        assert_eq!(rollup.body, "12 downloads completed");
        assert_eq!(c.pending_total(), 0);
    }

    #[test]
    fn an_archive_with_a_password_is_named() {
        let mut c = NotificationCoalescer::new();
        let t0 = Instant::now();
        let filename = || "photos.zip".to_owned();
        let asked = c.record(
            NotifyKind::PasswordRequired {
                filename: filename(),
            },
            t0,
        );
        assert_eq!(asked.map(|m| m.body).as_deref(), Some("photos.zip"));

        for kind in [
            NotifyKind::Completed {
                filename: filename(),
            },
            NotifyKind::PasswordRequired {
                filename: filename(),
            },
        ] {
            assert_eq!(c.record(kind, t0), None);
        }
        let both = c.flush_if_due(t0 + COALESCE_WINDOW).map(|m| m.body);
        assert_eq!(both.as_deref(), Some("1 completed · 1 need a password"));
    }

    #[test]
    fn a_failure_says_why() {
        let reason =
            short_reason("The server does not answer. Details: connect timeout").to_owned();
        assert_eq!(reason, "The server does not answer.");
        let message = NotificationCoalescer::new().record(
            NotifyKind::Failed {
                filename: "a.iso".into(),
                reason,
            },
            Instant::now(),
        );
        assert_eq!(
            message.map(|m| m.body).as_deref(),
            Some("a.iso\nThe server does not answer.")
        );
    }

    #[test]
    fn mixed_events_produce_combined_summary() {
        let mut c = NotificationCoalescer::new();
        let t0 = Instant::now();
        let _ = c.record(
            NotifyKind::Completed {
                filename: "ok.bin".into(),
            },
            t0,
        );
        let _ = c.record(
            NotifyKind::Failed {
                filename: "bad.bin".into(),
                reason: "The drive is full".into(),
            },
            t0 + Duration::from_millis(200),
        );
        let _ = c.record(
            NotifyKind::RefreshRequired {
                filename: "exp.bin".into(),
            },
            t0 + Duration::from_millis(400),
        );
        let msg = c.flush_if_due(t0 + Duration::from_secs(2)).expect("mixed");
        assert_eq!(msg.body, "1 failed · 1 need a new link");
    }
}
