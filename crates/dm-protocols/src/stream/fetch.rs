//! Every request the engine makes, through `dm-net`: connect-time address checks, the redirect
//! limit and the downgrade rule are the ones ordinary downloads use. Caller headers go only to
//! the origin of the URL the user submitted.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use dm_core::error::NetError;
use dm_core::traits::{ByteChunkStream, RangeRequest};
use dm_net::meter::Work;
use dm_net::redirect::{origin_only_referrer, same_origin};
use dm_net::{SecureHttpTransport, TransferMeter};
use dm_protocol::Redacted;
use dm_protocol::v1::{Http3Mode, ProxySpec};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::aes::{Decryptor, Key};
use super::plan::{ByteRange, Resource};
use super::{StreamError, limits};

const ATTEMPTS: u32 = 5;
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Chunks that may wait for the disk.
const WRITE_QUEUE: usize = 16;

/// An extra check of every playlist and manifest, given its bytes and its URL. An error stops the
/// job before anything it names is requested.
pub type Screen = Arc<dyn Fn(&[u8], &Url) -> Result<(), StreamError> + Send + Sync>;

/// How requests of one job are made.
#[derive(Clone)]
pub struct RequestContext {
    pub transport: Arc<SecureHttpTransport>,
    /// The URL the user submitted; its origin is the only one that receives `headers`.
    pub origin: Url,
    pub headers: BTreeMap<String, Redacted<String>>,
    pub referrer: Option<String>,
    pub proxy: Option<ProxySpec>,
    pub allow_private_network: bool,
    pub http3_mode: Http3Mode,
    pub cancel: CancellationToken,
    pub screen: Option<Screen>,
    /// Told how segment downloads fare; nobody has to read it.
    pub meter: Arc<TransferMeter>,
}

/// A small response held in memory.
pub struct Document {
    pub body: Vec<u8>,
    /// After redirects; relative URLs inside `body` are resolved against it.
    pub url: Url,
}

impl RequestContext {
    /// Headers and referrer that may accompany a request to `url`.
    fn credentials_for(&self, url: &Url) -> (BTreeMap<String, Redacted<String>>, Option<String>) {
        if same_origin(&self.origin, url) {
            (self.headers.clone(), self.referrer.clone())
        } else {
            let referrer = self.referrer.as_deref().and_then(origin_only_referrer);
            (BTreeMap::new(), referrer)
        }
    }

    /// Fetches a playlist, manifest or key of at most `max` bytes.
    pub async fn document(&self, url: &Url, max: usize) -> Result<Document, StreamError> {
        retry(self, || async {
            let (headers, referrer) = self.credentials_for(url);
            let response = self
                .transport
                .get_bounded(
                    url.as_str(),
                    headers,
                    referrer.as_deref(),
                    self.proxy.as_ref(),
                    self.allow_private_network,
                    None,
                    max,
                    self.cancel.clone(),
                )
                .await?;
            status_error(response.status, response.retry_after_secs)?;
            let url = Url::parse(&response.final_url)
                .map_err(|_| StreamError::Url("malformed redirect target"))?;
            Ok(Document {
                body: response.body,
                url,
            })
        })
        .await
    }

    async fn open(&self, resource: &Resource) -> Result<Box<dyn ByteChunkStream>, StreamError> {
        let (headers, referrer) = self.credentials_for(&resource.url);
        let request = RangeRequest {
            url: resource.url.as_str().to_owned(),
            referrer_url: referrer,
            headers,
            proxy: self.proxy.clone(),
            allow_private_network: self.allow_private_network,
            http3_mode: self.http3_mode,
            range: resource.range.map(|r| (r.start, r.last())),
            if_range: None,
        };
        let stream = self
            .transport
            .open_range_stream_with_cancel(request, self.cancel.clone())
            .await?;
        // A server that ignores `Range` answers 200 with the whole file.
        if resource.range.is_some() && stream.status_code() != 206 {
            return Err(StreamError::Unsupported(
                "the server does not honour byte ranges".to_owned(),
            ));
        }
        Ok(stream)
    }

    /// Fetches an init section or index into memory, at most `max` bytes.
    pub async fn bytes(&self, resource: &Resource, max: usize) -> Result<Vec<u8>, StreamError> {
        let too_large = StreamError::Limit("init section or index too large");
        if resource.range.is_some_and(|r| r.length > max as u64) {
            return Err(too_large);
        }
        retry(self, || async {
            let mut stream = self.open(resource).await?;
            let mut body = Vec::new();
            while let Some(chunk) = next(&mut stream, &self.cancel).await? {
                if body.len() + chunk.len() > max {
                    return Err(StreamError::Limit("init section or index too large"));
                }
                body.extend_from_slice(&chunk);
            }
            check_length(resource.range, stream.content_length(), body.len() as u64)?;
            Ok(body)
        })
        .await
    }

    /// Streams one segment into `path`, decrypting on the way. The file appears under its final
    /// name only after its bytes are on disk. Returns the number of bytes received.
    ///
    /// `slot` is the caller's right to one connection. It is given back as soon as the response
    /// has arrived, so that another segment can start while this one is synced; a repeated
    /// attempt takes a new one from `slots`.
    pub async fn store(
        &self,
        resource: &Resource,
        encryption: Option<(&Key, [u8; 16])>,
        path: &Path,
        slots: &Arc<Semaphore>,
        slot: OwnedSemaphorePermit,
    ) -> Result<u64, StreamError> {
        let mut first = Some(slot);
        retry(self, || {
            let slot = first.take();
            async move {
                let slot = match slot {
                    Some(slot) => slot,
                    None => wait_for_slot(slots, &self.cancel).await?,
                };
                self.store_once(resource, encryption, path, slot).await
            }
        })
        .await
    }

    async fn store_once(
        &self,
        resource: &Resource,
        encryption: Option<(&Key, [u8; 16])>,
        path: &Path,
        slot: OwnedSemaphorePermit,
    ) -> Result<u64, StreamError> {
        let too_large = || StreamError::Limit("segment larger than 256 MiB");
        if resource
            .range
            .is_some_and(|r| r.length > limits::MAX_SEGMENT_BYTES)
        {
            return Err(too_large());
        }
        let decryptor = encryption
            .map(|(key, iv)| Decryptor::new(key, iv))
            .transpose()?;
        let pacer = self.transport.pacer();
        // A server would drop a connection that is opened and then not read for hours.
        self.cancel
            .run_until_cancelled(pacer.wait_while_on_hold())
            .await
            .ok_or(StreamError::Cancelled)?;
        let asked = Instant::now();
        let mut stream = self.open(resource).await?;
        self.meter.latency(asked.elapsed());
        let (sender, parts) = mpsc::channel(WRITE_QUEUE);
        let target = path.to_path_buf();
        let writer = tokio::task::spawn_blocking(move || write_segment(parts, decryptor, &target));
        let mut received = 0u64;
        let outcome = loop {
            let asked = Instant::now();
            match next(&mut stream, &self.cancel).await {
                Ok(Some(chunk)) => {
                    let mut work = Work {
                        bytes: chunk.len() as u64,
                        network: asked.elapsed(),
                        ..Work::default()
                    };
                    received += work.bytes;
                    if received > limits::MAX_SEGMENT_BYTES {
                        break Err(too_large());
                    }
                    let turn = pacer.take(chunk.len());
                    match self.cancel.run_until_cancelled(turn).await {
                        Some(waited) => work.limit = waited,
                        None => break Err(StreamError::Cancelled),
                    }
                    let queued = Instant::now();
                    if sender.send(Part::Data(chunk)).await.is_err() {
                        // The writer stopped; its own error explains why.
                        break Ok(());
                    }
                    work.disk = queued.elapsed();
                    self.meter.record(work);
                }
                Ok(None) => {
                    break check_length(resource.range, stream.content_length(), received);
                }
                Err(error) => break Err(error),
            }
        };
        // The connection goes back to the pool before its slot does.
        drop(stream);
        drop(slot);
        if outcome.is_ok() {
            let _ = sender.send(Part::End).await;
        }
        drop(sender);
        let written = writer
            .await
            .map_err(|_| StreamError::Media("the segment writer stopped"))?;
        outcome?;
        written?;
        Ok(received)
    }
}

/// A retry waits for a connection again, but not past a cancellation.
async fn wait_for_slot(
    slots: &Arc<Semaphore>,
    cancel: &CancellationToken,
) -> Result<OwnedSemaphorePermit, StreamError> {
    cancel
        .run_until_cancelled(Arc::clone(slots).acquire_owned())
        .await
        .and_then(Result::ok)
        .ok_or(StreamError::Cancelled)
}

enum Part {
    Data(Bytes),
    /// The response arrived completely; without it the file is discarded.
    End,
}

fn partial_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

fn write_segment(
    mut parts: mpsc::Receiver<Part>,
    mut decryptor: Option<Decryptor>,
    path: &Path,
) -> Result<(), StreamError> {
    let partial = partial_path(path);
    let mut file = File::create(&partial)?;
    let result = (|| {
        while let Some(part) = parts.blocking_recv() {
            match (part, &mut decryptor) {
                (Part::Data(data), Some(d)) => file.write_all(d.update(&data)?)?,
                (Part::Data(data), None) => file.write_all(&data)?,
                (Part::End, _) => {
                    if let Some(d) = decryptor.take() {
                        file.write_all(&d.finish()?)?;
                    }
                    file.sync_all()?;
                    return Ok(true);
                }
            }
        }
        Ok::<_, StreamError>(false)
    })();
    drop(file);
    match result {
        Ok(true) => Ok(std::fs::rename(&partial, path)?),
        other => {
            let _ = std::fs::remove_file(&partial);
            other.map(|_| ())
        }
    }
}

async fn next(
    stream: &mut Box<dyn ByteChunkStream>,
    cancel: &CancellationToken,
) -> Result<Option<Bytes>, StreamError> {
    match cancel.run_until_cancelled(stream.next_chunk()).await {
        None => Err(StreamError::Cancelled),
        Some(chunk) => Ok(chunk.transpose()?),
    }
}

fn check_length(
    range: Option<ByteRange>,
    declared: Option<u64>,
    received: u64,
) -> Result<(), StreamError> {
    match range.map(|r| r.length).or(declared) {
        Some(expected) if expected != received => Err(StreamError::Net(NetError::Transport(
            "response length does not match".to_owned(),
        ))),
        _ => Ok(()),
    }
}

fn status_error(status: u16, retry_after_secs: Option<u64>) -> Result<(), StreamError> {
    Err(StreamError::Net(match status {
        200..=299 => return Ok(()),
        401 | 403 => NetError::AuthExpired { status },
        429 | 503 => NetError::RateLimited {
            status,
            retry_after_secs,
        },
        _ => NetError::HttpStatus { status },
    }))
}

/// Repeats `attempt` while the network error is worth retrying.
async fn retry<T, F, Fut>(context: &RequestContext, mut attempt: F) -> Result<T, StreamError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, StreamError>>,
{
    let cancel = &context.cancel;
    let mut backoff = Duration::from_millis(500);
    let mut tries = 1;
    loop {
        if cancel.is_cancelled() {
            return Err(StreamError::Cancelled);
        }
        let error = match attempt().await {
            Ok(value) => return Ok(value),
            Err(error) => error,
        };
        let StreamError::Net(network) = &error else {
            return Err(error);
        };
        if cancel.is_cancelled() {
            return Err(StreamError::Cancelled);
        }
        if tries >= ATTEMPTS || !network.is_retryable() {
            return Err(error);
        }
        let wait = match network {
            NetError::RateLimited {
                retry_after_secs: Some(seconds),
                ..
            } => Duration::from_secs(*seconds),
            _ => backoff,
        }
        .min(MAX_BACKOFF);
        match network {
            NetError::RateLimited { status, .. } => context.meter.throttled(*status, wait),
            _ => context.meter.retried(),
        }
        if cancel
            .run_until_cancelled(tokio::time::sleep(wait))
            .await
            .is_none()
        {
            return Err(StreamError::Cancelled);
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
        tries += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_to_the_download_errors() {
        assert!(status_error(206, None).is_ok());
        assert!(matches!(
            status_error(403, None),
            Err(StreamError::Net(NetError::AuthExpired { status: 403 }))
        ));
        assert!(matches!(
            status_error(429, Some(3)),
            Err(StreamError::Net(NetError::RateLimited { .. }))
        ));
        assert!(matches!(
            status_error(404, None),
            Err(StreamError::Net(NetError::HttpStatus { status: 404 }))
        ));
    }

    #[tokio::test]
    async fn a_retry_waiting_for_a_slot_stops_when_cancelled() {
        let slots = Arc::new(Semaphore::new(1));
        let _busy = Arc::clone(&slots).acquire_owned().await;
        let cancel = CancellationToken::new();
        let waiting = wait_for_slot(&slots, &cancel);
        cancel.cancel();
        let outcome = tokio::time::timeout(Duration::from_secs(5), waiting).await;
        assert!(matches!(outcome, Ok(Err(StreamError::Cancelled))));
    }

    #[test]
    fn short_responses_are_refused() {
        let range = ByteRange::new(10, 5).ok();
        assert!(check_length(range, Some(5), 5).is_ok());
        assert!(check_length(range, None, 4).is_err());
        assert!(check_length(None, Some(5), 4).is_err());
        assert!(check_length(None, None, 4).is_ok());
    }

    #[test]
    fn a_segment_without_its_end_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| unreachable!("{e}"));
        let path = dir.path().join("s.seg");
        let (sender, receiver) = mpsc::channel(4);
        let _ = sender.try_send(Part::Data(Bytes::from_static(b"half")));
        drop(sender);
        assert!(write_segment(receiver, None, &path).is_ok());
        assert!(!path.exists() && !partial_path(&path).exists());

        let (sender, receiver) = mpsc::channel(4);
        let _ = sender.try_send(Part::Data(Bytes::from_static(b"whole")));
        let _ = sender.try_send(Part::End);
        assert!(write_segment(receiver, None, &path).is_ok());
        assert_eq!(std::fs::read(&path).ok().as_deref(), Some(&b"whole"[..]));
    }
}
