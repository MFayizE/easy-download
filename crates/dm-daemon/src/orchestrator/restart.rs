//! What the application has to know before it replaces this daemon with a newer one.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use dm_core::traits::MetadataStore as _;

use super::{DownloadManager, streams};
use crate::resume::ResumeKind;

/// The program file of this process, as it was at the start.
pub(super) struct Program {
    path: Option<PathBuf>,
    stamp: Option<(u64, SystemTime)>,
    by_hand: AtomicBool,
}

impl Program {
    pub(super) fn running() -> Self {
        Self::at(std::env::current_exe().ok())
    }

    fn at(path: Option<PathBuf>) -> Self {
        let mut program = Self {
            path,
            stamp: None,
            by_hand: AtomicBool::new(false),
        };
        program.stamp = program.look();
        program
    }

    pub(super) fn set_started_by_hand(&self) {
        self.by_hand.store(true, Ordering::Relaxed);
    }

    fn look(&self) -> Option<(u64, SystemTime)> {
        let meta = std::fs::metadata(self.path.as_ref()?).ok()?;
        Some((meta.len(), meta.modified().ok()?))
    }

    /// Another file lies there now. When there is none, an installation still runs.
    pub(super) fn is_replaced(&self) -> bool {
        let now = self.look();
        now.is_some() && now != self.stamp
    }
}

impl DownloadManager {
    /// Whether nothing is lost with a restart. A running download must be able to go on, and not
    /// need a login that the browser gave for it: that one is never stored.
    pub(super) async fn can_restart(&self) -> bool {
        if self.program.by_hand.load(Ordering::Relaxed) {
            return false;
        }
        let running: Vec<String> = self
            .running
            .lock()
            .map(|running| running.keys().cloned().collect())
            .unwrap_or_default();
        for id in running {
            let borrowed = self.ephemeral.lock().is_ok_and(|jobs| {
                jobs.get(&id)
                    .is_some_and(|job| !job.headers.is_empty() || job.proxy.is_some())
            });
            let scheme = self.store.get_download_scheme(&id).await.ok().flatten();
            let continues = scheme.is_some_and(|scheme| {
                scheme == streams::STREAM_SCHEME || ResumeKind::from_scheme(&scheme).is_some()
            });
            if borrowed
                || !continues
                    && self
                        .store
                        .get_download(&id)
                        .await
                        .is_ok_and(|detail| !detail.accept_ranges)
            {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::Program;

    #[test]
    fn another_program_file_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon");
        std::fs::write(&path, "old").unwrap();
        let program = Program::at(Some(path.clone()));
        assert!(!program.is_replaced());
        std::fs::rename(&path, dir.path().join("daemon.old")).unwrap();
        assert!(!program.is_replaced(), "the new one is not there yet");
        std::fs::write(&path, "newer").unwrap();
        assert!(program.is_replaced());
        assert!(!Program::at(None).is_replaced());
    }
}
