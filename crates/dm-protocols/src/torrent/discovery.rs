//! Where peers come from: every tracker again and again at its interval, and the DHT. Peers that
//! other peers name (PEX) come through their connections.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dm_core::traits::BoxFuture;
use dm_net::SecureHttpTransport;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;

use super::dht::Search;
use super::engine::TorrentNetworkPolicy;
use super::session::Shared;
use super::swarm::spawn;
use super::tracker::{
    TrackerAnnounceRequest, TrackerError, announce_http_tracker, announce_udp_tracker_with_resolver,
};

/// We accept no connections, but trackers refuse port 0. Nothing answers on port 1.
const NO_PORT: u16 = 1;
/// The tracker says how long to wait, within these limits in seconds.
const MIN_PAUSE: u64 = 5;
const MAX_PAUSE: u64 = 1800;
/// After a failure: this many seconds, then twice as many each time.
const RETRY_PAUSE: u64 = 15;
const ANNOUNCE_LIMIT: Duration = Duration::from_secs(60);
const GOODBYE_LIMIT: Duration = Duration::from_secs(5);

pub(super) enum Found {
    /// `true`: from a tracker.
    Peers(Vec<SocketAddr>, bool),
    /// A tracker whose address is not allowed.
    Blocked(String),
    Failed(String),
}

pub(super) struct Discovery {
    pub(super) found: mpsc::Receiver<Found>,
    tasks: JoinSet<()>,
    goodbye: watch::Sender<Option<&'static str>>,
}

impl Discovery {
    pub(super) fn start(
        transport: &SecureHttpTransport,
        shared: &Arc<Shared>,
        network: &TorrentNetworkPolicy,
        trackers: Vec<String>,
        dht_nodes: Option<Vec<String>>,
    ) -> Self {
        let (tell, found) = mpsc::channel(32);
        let (goodbye, _) = watch::channel(None);
        let way = Arc::new((transport.clone(), network.clone()));
        let mut tasks = JoinSet::new();
        for url in trackers {
            if url.starts_with("udp://") && !network.allows_udp() {
                continue;
            }
            let tracker = Tracker {
                way: Arc::clone(&way),
                shared: Arc::clone(shared),
                url,
            };
            let watch = tracker.watch(tell.clone(), goodbye.subscribe());
            spawn(&mut tasks, Box::pin(watch));
        }
        if let Some(nodes) = dht_nodes {
            let search = Search::new(Arc::clone(shared), nodes);
            let watch = async move {
                tokio::select! {
                    () = tell.closed() => {}
                    () = search.watch(tell.clone()) => {}
                }
            };
            spawn(&mut tasks, Box::pin(watch));
        }
        Self {
            found,
            tasks,
            goodbye,
        }
    }

    /// Whether something may still name peers.
    pub(super) fn helps(&mut self) -> bool {
        while self.tasks.try_join_next().is_some() {}
        !self.tasks.is_empty() || !self.found.is_empty()
    }

    /// Tells the trackers that know us that we are done, without waiting for them.
    pub(super) fn end(&mut self, event: &'static str) {
        self.found.close();
        self.goodbye.send_replace(Some(event));
        self.tasks.detach_all();
    }
}

/// Peers, and how many seconds to wait.
type Answer = Result<(Vec<SocketAddr>, Option<u64>), TrackerError>;

struct Tracker {
    way: Arc<(SecureHttpTransport, TorrentNetworkPolicy)>,
    shared: Arc<Shared>,
    url: String,
}

impl Tracker {
    fn announce(&self, event: Option<&'static str>) -> BoxFuture<'_, Answer> {
        let (transport, network) = &*self.way;
        let request = TrackerAnnounceRequest {
            url: self.url.clone(),
            info_hash: self.shared.info_hash,
            peer_id: self.shared.peer_id,
            port: NO_PORT,
            uploaded: self.shared.uploaded.load(Ordering::Relaxed),
            downloaded: self.shared.downloaded.load(Ordering::Relaxed),
            left: self.shared.left.load(Ordering::Relaxed),
            event,
            allow_private_network: network.allow_private_network,
            allow_lan_peers: network.allow_lan_peers,
            proxy: network.proxy.clone(),
            http3_mode: network.http3_mode,
            nic: self.shared.dialer.nic.clone(),
        };
        // The task is aborted instead.
        let cancel = CancellationToken::new();
        Box::pin(async move {
            if self.url.starts_with("udp://") {
                let resolver = self.shared.dialer.resolver.as_ref();
                announce_udp_tracker_with_resolver(resolver, &request, cancel).await
            } else {
                announce_http_tracker(transport, &request, cancel).await
            }
        })
    }

    async fn watch(
        self,
        tell: mpsc::Sender<Found>,
        mut goodbye: watch::Receiver<Option<&'static str>>,
    ) {
        let mut known = false;
        let mut failures = 0u32;
        loop {
            let event = (!known).then_some("started");
            let answer = tokio::select! {
                answer = timeout(ANNOUNCE_LIMIT, self.announce(event)) => answer
                    .unwrap_or_else(|_| Err(TrackerError::Failure("no answer".to_owned()))),
                () = tell.closed(), if !known => return,
            };
            let (news, pause) = match answer {
                Ok((peers, interval)) => {
                    known = true;
                    failures = 0;
                    let pause = interval.unwrap_or(MAX_PAUSE).clamp(MIN_PAUSE, MAX_PAUSE);
                    (Found::Peers(peers, true), pause)
                }
                Err(TrackerError::SsrfBlocked(_)) => {
                    let _ = tell.send(Found::Blocked(self.url)).await;
                    return;
                }
                Err(TrackerError::InvalidUrl(_)) => return,
                Err(error) => {
                    tracing::debug!(tracker = %self.url, %error, "tracker announce failed");
                    let pause = (RETRY_PAUSE << failures.min(7)).min(MAX_PAUSE);
                    failures += 1;
                    (Found::Failed(error.to_string()), pause)
                }
            };
            let _ = tell.send(news).await;
            tokio::select! {
                () = sleep(Duration::from_secs(pause)) => {}
                event = asked_to_end(&mut goodbye) => {
                    if known {
                        let _ = timeout(GOODBYE_LIMIT, self.announce(event)).await;
                    }
                    return;
                }
            }
        }
    }
}

async fn asked_to_end(goodbye: &mut watch::Receiver<Option<&'static str>>) -> Option<&'static str> {
    goodbye
        .wait_for(Option::is_some)
        .await
        .ok()
        .and_then(|event| *event)
}
