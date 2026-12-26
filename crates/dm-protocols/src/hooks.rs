//! What a transfer gets from the daemon: its speed limit, and somebody who wants to know how far
//! it is.

use std::sync::Arc;

use dm_core::error::NetError;
use dm_net::BandwidthPacer;
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio_util::sync::CancellationToken;

/// Gets the bytes that are there and the size, when it is known.
pub type Progress = Arc<dyn Fn(u64, Option<u64>) + Send + Sync>;

#[derive(Clone, Default)]
pub struct Hooks {
    pub pacer: Option<Arc<BandwidthPacer>>,
    pub progress: Option<Progress>,
}

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hooks")
            .field("pacer", &self.pacer)
            .field("progress", &self.progress.is_some())
            .finish()
    }
}

impl Hooks {
    pub(crate) fn report(&self, done: u64, total: Option<u64>) {
        if let Some(progress) = &self.progress {
            progress(done, total);
        }
    }

    /// The next piece, at the allowed speed. Empty at the end of the file. `None` when `cancel`
    /// came first, also while the server is silent.
    pub(crate) async fn read(
        &self,
        from: &mut (impl AsyncRead + Unpin),
        buf: &mut [u8],
        cancel: &CancellationToken,
    ) -> Option<Result<usize, NetError>> {
        let read = cancel.run_until_cancelled(from.read(buf)).await?;
        if let (Ok(bytes), Some(pacer)) = (&read, &self.pacer) {
            cancel.run_until_cancelled(pacer.take(*bytes)).await?;
        }
        Some(read.map_err(|err| NetError::Transport(err.to_string())))
    }
}

/// A connection can end like a file does. The size says which one it was.
pub(crate) fn check_end(done: u64, size: Option<u64>) -> Result<(), NetError> {
    match size {
        Some(size) if done < size => Err(NetError::Transport(format!(
            "the connection ended after {done} of {size} bytes"
        ))),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_read_keeps_to_the_limit_and_ends_when_it_is_cancelled() {
        let pacer = Arc::new(BandwidthPacer::default());
        pacer.set_limit(Some(1_000));
        let hooks = Hooks {
            pacer: Some(pacer),
            progress: None,
        };
        let cancel = CancellationToken::new();
        let started = tokio::time::Instant::now();
        let mut source: &[u8] = &[7; 5_000];
        let mut buf = [0; 1_000];
        while let Some(Ok(1..)) = hooks.read(&mut source, &mut buf, &cancel).await {}
        // The last piece is not waited for.
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(3_800), "{took:?}");

        let (mut silent, _other_end) = tokio::io::duplex(8);
        cancel.cancel();
        assert!(hooks.read(&mut silent, &mut buf, &cancel).await.is_none());
    }
}
