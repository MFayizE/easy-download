//! The one task that takes all decisions about a torrent: whom to call, whom to ask for which
//! block, who gets data from us, and when it is over.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dm_core::error::NetError;
use dm_core::traits::BoxFuture;
use dm_net::SecureHttpTransport;
use dm_net::connector::enforce_binding_policy;
use dm_platform::{NetworkBindingPolicy, NetworkInterface, OriginMetadata};
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep_until};
use tokio_util::sync::CancellationToken;

use super::discovery::{Discovery, Found};
use super::engine::{
    EffectiveDiscoveryPolicy, MAX_SNAPSHOT_PEERS, PeerSnap, PeerSnapshot, TorrentDownloadConfig,
    TorrentEngineError, TorrentPhase, WebSeedSnap, compute_effective_discovery, webseed_host,
};
use super::layout::{StagedProbe, StagingPadGuard, TorrentLayout, finalize_selected_files};
use super::magnet::{Fetch, MAX_FETCHES};
use super::metadata::{TorrentMetadata, sha1_bytes};
use super::picker::{Block, Picker, Received};
use super::session::{self, BLOCK_AT, Command, Event, GOODBYE, MAX_COMMANDS, Shared, What};
use super::tracker::{is_peer_ip_allowed, random_u32};
use super::webseed::{WebSeedClient, WebSeedError};
use super::wire::{BLOCK, Dialer, End, bit, bits_of, set_bit};

const MAX_CONNECTIONS: usize = 50;
const DIALS_PER_SECOND: usize = 5;
const MAX_KNOWN: usize = 500;
/// So many messages of connections wait at most.
const MAX_EVENTS: usize = 128;
/// More peers than this are not looked for in the DHT.
const ENOUGH_PEERS: usize = 30;
/// After so many failures in a row, a source is no hope any more. It may still be tried. A peer
/// that nobody can reach counts twice.
const MAX_PEER_FAILURES: u32 = 4;
const MAX_WEB_FAILURES: u32 = 4;
const TICK: Duration = Duration::from_millis(500);
const TICKS_PER_ROUND: u32 = 20;
const ROUNDS_PER_LUCK: u32 = 3;
const UPLOAD_SLOTS: usize = 4;
/// Memory for the pieces that are uploaded: each of these peers holds one.
const MAX_SHELVES: u64 = 64 * 1024 * 1024;
/// Blocks in flight for one peer.
const MIN_WINDOW: usize = 16;
const MAX_WINDOW: usize = 256;
/// Blocks that nobody asked for, in bytes, until the peer is given up.
const MAX_WASTE: u64 = 16 * 1024 * 1024;
const MAX_CHANGES: u32 = 100;
/// When all places are taken, a useless connection makes room after this time.
const USELESS_AFTER: Duration = Duration::from_secs(120);
const MAX_WEB_JOBS: usize = 8;
/// Threads that check and write pieces.
const MAX_WRITERS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Goal {
    Details,
    Download,
    Share,
}

/// How a run ended without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Done,
    /// Nothing is left that could name a peer or give a piece.
    Hopeless,
    /// A shared file is gone or changed.
    Damaged,
}

/// The files of a download while it runs.
pub(super) struct Disk {
    pub(super) layout: TorrentLayout,
    pad: Mutex<Option<StagingPadGuard>>,
}

impl Disk {
    pub(super) fn new(layout: TorrentLayout) -> Self {
        Self {
            layout,
            pad: Mutex::new(None),
        }
    }

    /// Writes a piece, if its hash is right.
    fn store(&self, index: u32, data: &[u8]) -> std::io::Result<bool> {
        let span = &self.layout.pieces[index as usize];
        if sha1_bytes(data) != span.expected_sha1 {
            return Ok(false);
        }
        let mut pad = self.pad.lock().unwrap_or_else(PoisonError::into_inner);
        self.layout
            .write_verified_piece(span.start, data, &mut pad)?;
        Ok(true)
    }

    pub(super) fn land(
        &self,
        origin: &OriginMetadata,
        overwrite: bool,
    ) -> Result<Vec<PathBuf>, dm_platform::PlatformError> {
        let mut pad = self.pad.lock().unwrap_or_else(PoisonError::into_inner);
        finalize_selected_files(&self.layout, origin, overwrite, &mut pad)
    }
}

/// What a run is about.
pub(super) struct Plan {
    pub(super) goal: Goal,
    pub(super) info_hash: [u8; 20],
    pub(super) is_private: bool,
    pub(super) trackers: Vec<String>,
    pub(super) dht_nodes: Vec<String>,
    pub(super) peers: Vec<SocketAddr>,
    /// `None` while there are only the details to fetch.
    pub(super) meta: Option<Arc<TorrentMetadata>>,
    pub(super) disk: Option<Arc<Disk>>,
    pub(super) files: Option<Arc<StagedProbe>>,
    /// One flag for each piece that is on the disk already.
    pub(super) stored: Vec<bool>,
}

struct Conn {
    link: u32,
    commands: mpsc::Sender<Command>,
    task: AbortHandle,
    since: Instant,
    facts: Facts,
    have: Vec<u8>,
    in_flight: HashSet<Block>,
    /// Since when the peer owes us a block.
    asked_at: Instant,
    window: usize,
    queue: usize,
    /// Blocks, and changes of the choking and the interest, in this second.
    blocks: usize,
    changes: u32,
    received: u64,
    wasted: u64,
    /// Received and uploaded since the last choosing.
    round: (u64, u64),
    /// The extension id and the size of the details.
    offer: Option<(u8, u32)>,
    fetch: Option<Fetch>,
}

#[allow(clippy::struct_excessive_bools)] // independent facts of the protocol
struct Facts {
    ready: bool,
    /// The peer does not answer requests.
    choked: bool,
    /// We told the peer that we want something.
    interested: bool,
    /// The peer wants something.
    asks: bool,
    /// The peer may ask us for blocks.
    served: bool,
    /// The peer did not give what we asked for in time.
    slow: bool,
    /// The connection did not take a command.
    deaf: bool,
}

impl Conn {
    fn tell(&mut self, command: Command) {
        self.facts.deaf |= self.commands.try_send(command).is_err();
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// An address that was named to us.
struct Known {
    failures: u32,
    next: Instant,
    banned: bool,
    /// Named by a tracker or by the user. Only those count for a private torrent.
    trusted: bool,
    bytes: u64,
    uploaded: u64,
}

struct Web {
    url: String,
    evicted: bool,
    failures: u32,
    next: Instant,
    busy: usize,
    bytes: u64,
}

impl Web {
    fn helps(&self) -> bool {
        !self.evicted && self.failures < MAX_WEB_FAILURES
    }
}

enum Job {
    /// The hash was checked. `web` is the web seed that gave the piece.
    Stored {
        index: u32,
        data: Vec<u8>,
        result: std::io::Result<bool>,
        web: Option<usize>,
    },
    Fetched {
        index: u32,
        web: usize,
        result: Result<Vec<u8>, WebSeedError>,
    },
    /// The kill switch was checked. The text says why it is triggered.
    Switch(Option<String>),
    /// Whether the shared files are still there.
    Files(bool),
}

pub(super) struct Swarm {
    goal: Goal,
    shared: Arc<Shared>,
    policy: EffectiveDiscoveryPolicy,
    binding: NetworkBindingPolicy,
    discovery: Discovery,
    meta: Option<Arc<TorrentMetadata>>,
    disk: Option<Arc<Disk>>,
    picker: Picker,
    snapshot: Option<watch::Sender<PeerSnapshot>>,
    known: HashMap<SocketAddr, Known>,
    conns: HashMap<SocketAddr, Conn>,
    sessions: JoinSet<()>,
    events: (mpsc::Sender<Event>, mpsc::Receiver<Event>),
    jobs: JoinSet<Job>,
    /// Loaded pieces that wait for a writer, each with the web seed that gave it.
    unwritten: VecDeque<(u32, Vec<u8>, Option<usize>)>,
    writers: usize,
    webs: Vec<Web>,
    web_client: WebSeedClient,
    max_web_jobs: usize,
    links: u32,
    /// Dials in the second that began then.
    dials: (Instant, usize),
    ticks: u32,
    lucky: Option<SocketAddr>,
    outcome: Option<Outcome>,
    total: u64,
    verified: u64,
    pub(super) details: Option<Vec<u8>>,
    pub(super) last_error: String,
    pub(super) blocked: Vec<String>,
    pub(super) poisoned: Vec<String>,
    pub(super) from_peers: u64,
    pub(super) from_webs: u64,
}

impl Swarm {
    #[allow(clippy::too_many_lines)] // one value for each field
    pub(super) fn new(
        transport: &SecureHttpTransport,
        cfg: &TorrentDownloadConfig,
        binding: NetworkBindingPolicy,
        nic: Option<NetworkInterface>,
        plan: Plan,
    ) -> Result<Self, NetError> {
        let now = Instant::now();
        let network = &cfg.network;
        let policy = compute_effective_discovery(plan.is_private, network);
        let pacer = cfg
            .pacer
            .clone()
            .unwrap_or_else(|| transport.shared_pacer());
        let web_client = WebSeedClient::new(
            transport.clone(),
            network.allow_private_network,
            network.proxy.clone(),
            network.http3_mode,
            Arc::clone(&pacer),
        );
        let (piece_len, length) = plan
            .meta
            .as_ref()
            .map_or((1, 0), |meta| (meta.piece_length, meta.total_length));
        let files = plan.files.as_deref();
        let spans = files.map_or(&[][..], |files| &files.pieces);
        let is_stored = |index: u32| plan.stored.get(index as usize).copied().unwrap_or(false);
        let needed: Vec<bool> = spans
            .iter()
            .map(|span| plan.goal == Goal::Download && span.needed && !is_stored(span.index))
            .collect();
        let total = files.map_or(0, StagedProbe::selected_size);
        let allowance = if plan.goal == Goal::Details {
            0
        } else {
            goal_of_ratio(cfg.seed_ratio, total).saturating_sub(cfg.uploaded_before)
        };
        let offered: Vec<bool> = spans
            .iter()
            .map(|span| {
                allowance > 0
                    && is_stored(span.index)
                    && files.is_some_and(|files| files.may_offer(span))
            })
            .collect();
        let left: u64 = spans
            .iter()
            .zip(&needed)
            .filter(|(_, needed)| **needed)
            .map(|(span, _)| span.length)
            .sum();
        let verified = spans
            .iter()
            .filter(|span| is_stored(span.index))
            .filter_map(|span| files.map(|files| files.selected_len(span)))
            .sum();
        let shared = Arc::new(Shared {
            info_hash: plan.info_hash,
            peer_id: generate_peer_id(),
            dialer: Dialer::new(transport, network, &binding, nic, cfg.peer_timeout)?,
            pacer,
            pex: policy.pex_enabled,
            offered: Mutex::new(bits_of(&offered)),
            allowance,
            uploaded: AtomicU64::new(0),
            downloaded: AtomicU64::new(0),
            // Unknown, but not nothing, while there are no details.
            left: AtomicU64::new(if plan.meta.is_some() { left } else { 1 }),
            wants_peers: AtomicBool::new(true),
            files: plan.files,
        });
        let first = usize::try_from(random_u32()).unwrap_or(0);
        let webs = plan.meta.iter().flat_map(|meta| &meta.webseeds);
        let webs = webs.filter(|_| plan.goal == Goal::Download).map(|url| Web {
            url: url.clone(),
            evicted: false,
            failures: 0,
            next: now,
            busy: 0,
            bytes: 0,
        });
        let dht_nodes = policy.dht_enabled.then_some(plan.dht_nodes);
        let mut swarm = Self {
            goal: plan.goal,
            discovery: Discovery::start(transport, &shared, network, plan.trackers, dht_nodes),
            policy,
            binding,
            disk: plan.disk,
            picker: Picker::new(piece_len, length, &needed, first),
            snapshot: cfg.snapshot.clone(),
            known: HashMap::new(),
            conns: HashMap::new(),
            sessions: JoinSet::new(),
            events: mpsc::channel(MAX_EVENTS),
            jobs: JoinSet::new(),
            unwritten: VecDeque::new(),
            writers: 0,
            webs: webs.collect(),
            meta: plan.meta,
            web_client,
            max_web_jobs: cfg.max_concurrency.clamp(1, MAX_WEB_JOBS),
            links: 0,
            dials: (now, 0),
            ticks: 0,
            lucky: None,
            outcome: None,
            total,
            verified,
            details: None,
            last_error: "no reachable peers or webseeds".to_owned(),
            blocked: Vec::new(),
            poisoned: Vec::new(),
            from_peers: 0,
            from_webs: 0,
            shared,
        };
        swarm.learn(plan.peers, true);
        Ok(swarm)
    }

    /// Runs until the goal is reached or nothing can help any more.
    pub(super) async fn run(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Outcome, TorrentEngineError> {
        let mut tick = interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let done = match self.goal {
                Goal::Details => self.details.is_some(),
                Goal::Download => self.picker.left() == 0,
                Goal::Share => self.shared.gave_enough(),
            };
            if done {
                return Ok(Outcome::Done);
            }
            if let Some(outcome) = self.outcome {
                return Ok(outcome);
            }
            tokio::select! {
                () = cancel.cancelled() => return Err(TorrentEngineError::Cancelled),
                Some(event) = self.events.1.recv() => self.on_event(event),
                Some(found) = self.discovery.found.recv() => self.on_found(found),
                Some(job) = self.jobs.join_next() => {
                    let job = job.map_err(|e| std::io::Error::other(format!("worker: {e}")))?;
                    self.on_job(job)?;
                }
                _ = tick.tick() => self.on_tick(),
            }
        }
    }

    /// Ends all connections and waits for pieces that are being written.
    pub(super) async fn stop(&mut self, result: Result<Outcome, &TorrentEngineError>) {
        // Who shared until the end lets its peers read the last blocks.
        if self.goal == Goal::Share && matches!(result, Ok(Outcome::Done)) {
            for conn in self.conns.values_mut() {
                conn.tell(Command::Bye);
            }
            let limit = Instant::now() + GOODBYE;
            loop {
                tokio::select! {
                    left = self.sessions.join_next() => if left.is_none() { break },
                    Some(event) = self.events.1.recv() => self.count_upload(&event),
                    () = sleep_until(limit) => break,
                }
            }
        }
        while let Ok(event) = self.events.1.try_recv() {
            self.count_upload(&event);
        }
        self.conns.clear();
        self.jobs.abort_all();
        while self.jobs.join_next().await.is_some() {}
        if !matches!(result, Err(TorrentEngineError::KillSwitch(_))) {
            let finished = self.goal == Goal::Download && result.is_ok_and(|o| o == Outcome::Done);
            self.discovery
                .end(if finished { "completed" } else { "stopped" });
        }
        self.publish();
    }

    pub(super) fn policy(&self) -> &EffectiveDiscoveryPolicy {
        &self.policy
    }

    pub(super) fn known(&self) -> usize {
        self.known.len()
    }

    pub(super) fn uploaded(&self) -> u64 {
        self.shared.uploaded.load(Ordering::Relaxed)
    }

    pub(super) fn first_left(&self) -> u32 {
        self.picker.first_left()
    }

    /// Peers for the next run, the best first. `only_trusted`: without those from PEX and DHT.
    pub(super) fn good_peers(&self, only_trusted: bool) -> Vec<SocketAddr> {
        let good = |known: &Known| !known.banned && (known.trusted || !only_trusted);
        let peers = self.known.iter().filter(|(_, known)| good(known));
        let peers = peers.map(|(addr, known)| (u64::from(known.failures), 0, *addr));
        sorted(peers.collect()).map(|(_, _, addr)| addr).collect()
    }

    // ---- Peers ----

    fn learn(&mut self, addrs: Vec<SocketAddr>, trusted: bool) {
        for addr in addrs {
            let addr = SocketAddr::new(addr.ip().to_canonical(), addr.port());
            if addr.port() == 0 || !is_peer_ip_allowed(addr.ip(), self.shared.dialer.allow_lan) {
                continue;
            }
            if let Some(known) = self.known.get_mut(&addr) {
                known.trusted |= trusted;
                continue;
            }
            if self.known.len() >= MAX_KNOWN {
                // One that never helped makes room.
                let conns = &self.conns;
                let useless = self.known.iter().find(|(addr, known)| {
                    known.failures > 0
                        && !known.banned
                        && known.bytes == 0
                        && !conns.contains_key(*addr)
                });
                let Some(useless) = useless.map(|(addr, _)| *addr) else {
                    break;
                };
                self.known.remove(&useless);
            }
            self.known.insert(
                addr,
                Known {
                    failures: 0,
                    next: Instant::now(),
                    banned: false,
                    trusted,
                    bytes: 0,
                    uploaded: 0,
                },
            );
        }
        self.dial();
    }

    fn dial(&mut self) {
        let now = Instant::now();
        if now >= self.dials.0 + Duration::from_secs(1) {
            self.dials = (now, 0);
        }
        while self.dials.1 < DIALS_PER_SECOND && self.conns.len() < MAX_CONNECTIONS {
            let conns = &self.conns;
            let next = self
                .known
                .iter()
                .filter(|(addr, known)| {
                    !known.banned && known.next <= now && !conns.contains_key(*addr)
                })
                .min_by_key(|(_, known)| (known.failures, known.next));
            let Some((&addr, _)) = next else {
                return;
            };
            self.dials.1 += 1;
            self.links = self.links.wrapping_add(1);
            let (commands, waiting) = mpsc::channel(MAX_COMMANDS);
            let session = session::run(
                Arc::clone(&self.shared),
                addr,
                self.links,
                (commands.clone(), waiting),
                self.events.0.clone(),
            );
            let task = spawn(&mut self.sessions, Box::pin(session));
            self.conns.insert(
                addr,
                Conn {
                    link: self.links,
                    commands,
                    task,
                    since: now,
                    facts: Facts {
                        ready: false,
                        choked: true,
                        interested: false,
                        asks: false,
                        served: false,
                        slow: false,
                        deaf: false,
                    },
                    have: Vec::new(),
                    in_flight: HashSet::new(),
                    asked_at: now,
                    window: MIN_WINDOW,
                    queue: MAX_WINDOW,
                    blocks: 0,
                    changes: 0,
                    received: 0,
                    wasted: 0,
                    round: (0, 0),
                    offer: None,
                    fetch: None,
                },
            );
        }
    }

    fn forget(&mut self, addr: SocketAddr) -> Option<Conn> {
        let mut conn = self.conns.remove(&addr)?;
        self.picker.release(addr, conn.in_flight.drain());
        self.picker.count(&conn.have, false);
        Some(conn)
    }

    /// Ends a connection. The peer may be called again later.
    fn close(&mut self, addr: SocketAddr, why: &str) {
        let Some(conn) = self.forget(addr) else {
            return;
        };
        tracing::debug!(peer = %addr, why, "peer connection ended");
        self.last_error = format!("peer {addr}: {why}");
        let others_help = self.others_help();
        if let Some(known) = self.known.get_mut(&addr) {
            let pause = if conn.received > 0 {
                known.failures = 0;
                2
            } else {
                known.failures += if conn.facts.ready { 1 } else { 2 };
                if others_help {
                    15 << (known.failures / 2).min(6)
                } else {
                    1
                }
            };
            known.next = Instant::now() + Duration::from_secs(pause);
        }
    }

    /// Ends a connection for good.
    fn evict(&mut self, addr: SocketAddr, why: &str) {
        tracing::warn!(peer = %addr, why, "evicting BitTorrent peer");
        self.last_error = format!("peer {addr} {why} (evicted)");
        if let Some(known) = self.known.get_mut(&addr) {
            known.banned = true;
        }
        self.forget(addr);
    }

    /// Whether something but the known peers can still help.
    fn others_help(&mut self) -> bool {
        self.discovery.helps() || self.webs.iter().any(Web::helps)
    }

    // ---- What happens ----

    fn on_found(&mut self, found: Found) {
        match found {
            Found::Peers(peers, trusted) => self.learn(peers, trusted),
            Found::Blocked(url) => push_unique(&mut self.blocked, url),
            Found::Failed(why) => self.last_error = why,
        }
    }

    fn on_event(&mut self, event: Event) {
        let from = event.from;
        let Some(conn) = self.conns.get_mut(&from) else {
            return;
        };
        if conn.link != event.link {
            return;
        }
        // Each of these makes us think about what comes next.
        if matches!(event.what, What::Choked(_) | What::Interested(_)) {
            conn.changes += 1;
            if conn.changes > MAX_CHANGES {
                return self.evict(from, "changes its mind all the time");
            }
        }
        match event.what {
            What::Ready(extended) => {
                conn.facts.ready = true;
                if self.goal == Goal::Details && !extended {
                    self.close(from, "cannot give the details");
                }
            }
            What::Extensions { details, queue } => {
                if let Some(queue) = queue {
                    conn.queue = (queue as usize).clamp(1, MAX_WINDOW);
                }
                if self.goal == Goal::Details && conn.offer.is_none() {
                    conn.offer = details;
                    if details.is_none() {
                        self.close(from, "does not have the details");
                    }
                    self.fetch_details();
                }
            }
            What::Pieces(have) => self.on_pieces(from, have),
            What::Have(piece) => {
                let at = piece as usize;
                let pieces = self.picker.pieces();
                if self.goal == Goal::Details {
                    return;
                }
                if at >= pieces {
                    return self.evict(from, "has a piece that does not exist");
                }
                conn.have.resize(pieces.div_ceil(8), 0);
                if !bit(&conn.have, at) {
                    set_bit(&mut conn.have, at, true);
                    if self.picker.count_one(piece) {
                        self.update_interest(from);
                        self.fill(from);
                    }
                }
            }
            What::Choked(choked) => {
                conn.facts.choked = choked;
                if choked {
                    // The peer forgets what it was asked for.
                    let blocks: Vec<_> = conn.in_flight.drain().collect();
                    self.picker.release(from, blocks.into_iter());
                } else {
                    self.fill(from);
                }
            }
            What::Interested(asks) => {
                conn.facts.asks = asks;
                self.choose_uploads(false);
            }
            What::Block {
                piece,
                begin,
                message,
            } => self.on_block(from, piece, begin, message.get(BLOCK_AT..).unwrap_or(&[])),
            What::Details(block, data) => self.on_details(from, block, data.as_deref()),
            What::Peers(peers) => self.learn(peers, false),
            What::Stalled => self.on_stall(from),
            What::Uploaded(len) => {
                conn.round.1 += u64::from(len);
                self.count_upload(&event);
                if self.shared.gave_enough() {
                    self.choose_uploads(false);
                }
            }
            What::Damaged(piece) => {
                set_bit(&mut self.shared.offered(), piece as usize, false);
                if self.goal == Goal::Share {
                    self.outcome = Some(Outcome::Damaged);
                }
            }
            What::Closed(End::Broken(why)) => self.evict(from, why),
            What::Closed(End::Gone(why)) => self.close(from, &why),
        }
    }

    fn count_upload(&mut self, event: &Event) {
        if let What::Uploaded(len) = event.what
            && let Some(known) = self.known.get_mut(&event.from)
        {
            known.uploaded += u64::from(len);
        }
    }

    fn on_pieces(&mut self, from: SocketAddr, have: Vec<u8>) {
        if self.goal == Goal::Details {
            return;
        }
        if have.len() != self.picker.pieces().div_ceil(8) {
            return self.evict(from, "sent a list of pieces with a wrong length");
        }
        let Some(conn) = self.conns.get_mut(&from) else {
            return;
        };
        if !conn.have.is_empty() {
            return self.evict(from, "sent its list of pieces too late");
        }
        self.picker.count(&have, true);
        conn.have = have;
        self.update_interest(from);
        self.fill(from);
    }

    fn on_block(&mut self, from: SocketAddr, piece: u32, begin: u32, data: &[u8]) {
        let Ok(received) = self.picker.receive(from, piece, begin, data) else {
            return self.evict(from, "sent a block that does not exist");
        };
        let Some(conn) = self.conns.get_mut(&from) else {
            return;
        };
        let block = Block {
            piece,
            begin,
            len: u32::try_from(data.len()).unwrap_or(0),
        };
        conn.in_flight.remove(&block);
        conn.asked_at = Instant::now();
        conn.facts.slow = false;
        conn.window = (conn.window + 1).min(conn.queue);
        conn.blocks += 1;
        if matches!(received, Received::Unwanted) {
            conn.wasted += u64::from(block.len);
            if conn.wasted > MAX_WASTE + conn.received {
                return self.evict(from, "sent blocks that nobody asked for");
            }
        } else {
            conn.received += u64::from(block.len);
            conn.round.0 += u64::from(block.len);
            for conn in self.conns.values_mut() {
                if conn.in_flight.remove(&block) {
                    conn.tell(Command::Cancel(block));
                }
            }
        }
        if let Received::Whole(data) = received {
            self.unwritten.push_back((piece, data, None));
            self.store_next();
        }
        self.fill(from);
    }

    fn on_stall(&mut self, from: SocketAddr) {
        let patience = self.shared.dialer.timeout * 4;
        let Some(conn) = self.conns.get_mut(&from) else {
            return;
        };
        if conn.asked_at.elapsed() < patience {
            return;
        }
        if self.goal == Goal::Details {
            if conn.fetch.is_some() || conn.offer.is_none() {
                self.close(from, "does not send the details");
            }
            return;
        }
        if conn.in_flight.is_empty() {
            return;
        }
        if conn.facts.slow {
            return self.close(from, "does not send what it was asked for");
        }
        // Others may load these blocks. The peer gets one more chance.
        conn.facts.slow = true;
        let blocks: Vec<_> = conn.in_flight.drain().collect();
        self.picker.release(from, blocks.into_iter());
        self.fill_idle();
    }

    fn on_job(&mut self, job: Job) -> Result<(), TorrentEngineError> {
        match job {
            Job::Stored {
                index,
                data,
                result,
                web,
            } => {
                self.writers -= 1;
                self.store_next();
                if result? {
                    self.on_stored(index, &data, web);
                } else if let Some(liar) = self.picker.refused(index, data) {
                    self.evict(liar, "gave a piece with a wrong SHA-1");
                }
                self.fill_idle();
            }
            Job::Fetched { index, web, result } => self.on_fetched(index, web, result),
            Job::Switch(Some(why)) => return Err(TorrentEngineError::KillSwitch(why)),
            Job::Files(false) => self.outcome = Some(Outcome::Damaged),
            Job::Switch(None) | Job::Files(true) => {}
        }
        self.use_webs();
        Ok(())
    }

    fn store_next(&mut self) {
        while self.writers < MAX_WRITERS
            && let Some(disk) = self.disk.clone()
            && let Some((index, data, web)) = self.unwritten.pop_front()
        {
            self.writers += 1;
            self.in_thread(Box::new(move || {
                let result = disk.store(index, &data);
                Job::Stored {
                    index,
                    data,
                    result,
                    web,
                }
            }));
        }
    }

    fn on_stored(&mut self, index: u32, data: &[u8], web: Option<usize>) {
        let len = data.len() as u64;
        let (givers, liars) = self.picker.stored(index, data);
        if let Some(web) = web.and_then(|web| self.webs.get_mut(web)) {
            web.bytes += len;
            self.from_webs += len;
            for conn in self.conns.values_mut() {
                let blocks: Vec<Block> = conn
                    .in_flight
                    .extract_if(|block| block.piece == index)
                    .collect();
                for block in blocks {
                    conn.tell(Command::Cancel(block));
                }
            }
        } else {
            self.from_peers += len;
        }
        for (giver, block) in givers.iter().zip(data.chunks(BLOCK as usize)) {
            if let Some(known) = giver.and_then(|giver| self.known.get_mut(&giver)) {
                known.bytes += block.len() as u64;
            }
        }
        for liar in liars {
            self.evict(liar, "gave wrong blocks");
        }
        self.shared.downloaded.fetch_add(len, Ordering::Relaxed);
        self.shared.left.fetch_sub(len, Ordering::Relaxed);
        let Some(files) = self.shared.files.clone() else {
            return;
        };
        let span = &files.pieces[index as usize];
        self.verified += files.selected_len(span);
        if self.shared.allowance > 0 && files.may_offer(span) {
            set_bit(&mut self.shared.offered(), index as usize, true);
            for conn in self.conns.values_mut() {
                conn.tell(Command::Have(index));
            }
        }
    }

    // ---- Asking ----

    fn update_interest(&mut self, addr: SocketAddr) {
        if let Some(conn) = self.conns.get_mut(&addr) {
            let wants = self.picker.wants(&conn.have);
            if conn.facts.interested != wants {
                conn.facts.interested = wants;
                conn.tell(Command::Interested(wants));
            }
        }
    }

    /// Asks a peer for as many blocks as it can use.
    fn fill(&mut self, addr: SocketAddr) {
        let Some(conn) = self.conns.get_mut(&addr) else {
            return;
        };
        let window = if conn.facts.slow { 1 } else { conn.window };
        let busy = conn.in_flight.len();
        if conn.facts.choked || !conn.facts.interested || busy * 4 > window * 3 {
            return;
        }
        if busy == 0 {
            conn.asked_at = Instant::now();
        }
        let room = window - busy;
        for block in self.picker.pick(addr, &conn.have, &conn.in_flight, room) {
            conn.in_flight.insert(block);
            conn.tell(Command::Ask(block));
        }
    }

    /// Peers without work may find some now. The others ask when their next block comes.
    fn fill_idle(&mut self) {
        let conns = self.conns.iter();
        let idle = conns.filter(|(_, conn)| conn.in_flight.is_empty() && !conn.facts.choked);
        let idle: Vec<_> = idle.map(|(addr, _)| *addr).collect();
        for addr in idle {
            self.fill(addr);
        }
    }

    fn use_webs(&mut self) {
        let now = Instant::now();
        while self.webs.iter().map(|web| web.busy).sum::<usize>() < self.max_web_jobs {
            let free = self.webs.iter_mut().enumerate();
            let Some((at, web)) = free
                .filter(|(_, web)| !web.evicted && web.next <= now)
                .min_by_key(|(_, web)| web.busy)
            else {
                return;
            };
            let Some(meta) = self.meta.clone() else {
                return;
            };
            let Some(index) = self.picker.pick_whole() else {
                return;
            };
            web.busy += 1;
            let (client, url) = (self.web_client.clone(), web.url.clone());
            let load = async move {
                let start = u64::from(index) * meta.piece_length;
                let len = (meta.total_length - start).min(meta.piece_length);
                let sha1 = meta.piece_hashes_v1[index as usize];
                let len = usize::try_from(len).unwrap_or(0);
                let result = client
                    .fetch_piece(
                        &url,
                        &meta,
                        index,
                        start,
                        len,
                        sha1,
                        CancellationToken::new(),
                    )
                    .await;
                Job::Fetched {
                    index,
                    web: at,
                    result,
                }
            };
            spawn(&mut self.jobs, Box::pin(load));
        }
    }

    fn on_fetched(&mut self, index: u32, at: usize, result: Result<Vec<u8>, WebSeedError>) {
        let needed = self.picker.whole(index, result.is_ok());
        let web = &mut self.webs[at];
        web.busy -= 1;
        let error = match result {
            Ok(data) => {
                web.failures = 0;
                if needed {
                    self.unwritten.push_back((index, data, Some(at)));
                    self.store_next();
                }
                return;
            }
            Err(error) => error,
        };
        self.last_error = error.to_string();
        match error {
            WebSeedError::HashMismatch { .. } => {
                tracing::warn!(piece = index, webseed = %web.url, "evicting poisoned web seed");
                web.evicted = true;
                push_unique(&mut self.poisoned, web.url.clone());
            }
            WebSeedError::SsrfBlocked(_) | WebSeedError::InvalidUrl(_) => {
                web.evicted = true;
                push_unique(&mut self.blocked, web.url.clone());
            }
            // Requests that fail together count once.
            _ if Instant::now() >= web.next => {
                let pause = 1 << web.failures.min(8);
                web.failures += 1;
                web.next = Instant::now() + Duration::from_secs(pause);
            }
            _ => {}
        }
    }

    // ---- Details of a magnet link ----

    fn fetch_details(&mut self) {
        let busy = self.conns.values().filter(|conn| conn.fetch.is_some());
        let mut free = MAX_FETCHES.saturating_sub(busy.count());
        let mut wrong = Vec::new();
        for (addr, conn) in &mut self.conns {
            if let Some((id, size)) = conn.offer
                && conn.fetch.is_none()
                && free > 0
            {
                conn.fetch = Fetch::new(id, size);
                if conn.fetch.is_none() {
                    wrong.push(*addr);
                    continue;
                }
                free -= 1;
                ask_details(conn);
            }
        }
        for addr in wrong {
            self.evict(addr, "offers details with an impossible size");
        }
    }

    fn on_details(&mut self, from: SocketAddr, block: u32, data: Option<&[u8]>) {
        let Some(conn) = self.conns.get_mut(&from) else {
            return;
        };
        let Some(fetch) = &mut conn.fetch else {
            return;
        };
        match data.map(|data| fetch.add(block, data)) {
            Some(Ok(())) if fetch.is_whole() => {
                let data = std::mem::take(&mut fetch.data);
                if sha1_bytes(&data) == self.shared.info_hash {
                    self.details = Some(data);
                } else {
                    self.evict(from, "gave details with another hash");
                }
            }
            Some(Ok(())) => ask_details(conn),
            Some(Err(())) => self.evict(from, "sent a wrong block of the details"),
            None => self.close(from, "refused to give the details"),
        }
        self.fetch_details();
    }

    // ---- Sharing ----

    /// Chooses who gets blocks: those that gave us the most, and one by chance.
    fn choose_uploads(&mut self, new_luck: bool) {
        if self.shared.allowance == 0 {
            return;
        }
        let mut asking: Vec<Rank> = Vec::new();
        if !self.shared.gave_enough() {
            let conns = self.conns.iter().filter(|(_, conn)| conn.facts.asks);
            asking.extend(conns.map(|(addr, conn)| (!conn.round.0, !conn.round.1, *addr)));
        }
        asking = sorted(asking).collect();
        let piece_len = self.meta.as_ref().map_or(1, |meta| meta.piece_length);
        let slots = usize::try_from(MAX_SHELVES / piece_len.max(1))
            .unwrap_or(UPLOAD_SLOTS)
            .clamp(1, UPLOAD_SLOTS);
        if asking.len() > slots {
            let rest = asking.split_off(slots - 1);
            let still = |lucky: &SocketAddr| !new_luck && rest.iter().any(|r| r.2 == *lucky);
            let by_chance = rest[random_u32() as usize % rest.len()].2;
            let lucky = self.lucky.filter(still).unwrap_or(by_chance);
            self.lucky = Some(lucky);
            asking.push((0, 0, lucky));
        }
        for (addr, conn) in &mut self.conns {
            let serve = asking.iter().any(|chosen| chosen.2 == *addr);
            if conn.facts.served != serve {
                conn.facts.served = serve;
                conn.tell(Command::Serve(serve));
            }
        }
    }

    // ---- Every half second ----

    fn on_tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        while self.sessions.try_join_next().is_some() {}
        if self.ticks.is_multiple_of(2) {
            self.each_second();
        }
        if self.ticks.is_multiple_of(TICKS_PER_ROUND) {
            self.choose_uploads(self.ticks.is_multiple_of(TICKS_PER_ROUND * ROUNDS_PER_LUCK));
            for conn in self.conns.values_mut() {
                conn.round = (0, 0);
            }
            if self.goal == Goal::Share
                && let Some(files) = self.shared.files.clone()
            {
                self.in_thread(Box::new(move || Job::Files(files.files_are_there())));
            }
        }
        self.end_useless();
        self.dial();
        self.use_webs();
        let all: Vec<_> = self.conns.keys().copied().collect();
        for addr in all {
            self.update_interest(addr);
            self.fill(addr);
        }
        let ready = self.conns.values().filter(|conn| conn.facts.ready).count();
        let wants = ready < ENOUGH_PEERS;
        self.shared.wants_peers.store(wants, Ordering::Relaxed);
        self.publish();
        // A piece may still be on its way to the disk.
        let hopeless = self.conns.is_empty()
            && self.jobs.is_empty()
            && self
                .known
                .values()
                .all(|known| known.banned || known.failures >= MAX_PEER_FAILURES)
            && !self.others_help();
        if hopeless {
            self.outcome = Some(Outcome::Hopeless);
        }
    }

    fn each_second(&mut self) {
        for conn in self.conns.values_mut() {
            // Enough blocks for two seconds. A fast peer grows its window with every block.
            conn.window = (conn.blocks * 2 + MIN_WINDOW).min(conn.queue);
            conn.blocks = 0;
            conn.changes = 0;
        }
        if self.binding.vpn_kill_switch && self.binding.bind_interface.is_some() {
            // The system lists its interfaces synchronously.
            let binding = self.binding.clone();
            self.in_thread(Box::new(move || {
                Job::Switch(
                    enforce_binding_policy(&binding)
                        .err()
                        .map(|e| e.to_string()),
                )
            }));
        }
    }

    /// Starts work that blocks.
    fn in_thread(&mut self, work: Box<dyn FnOnce() -> Job + Send>) {
        self.jobs.spawn_blocking(work);
    }

    fn end_useless(&mut self) {
        let pieces = self.picker.pieces();
        let share = self.goal == Goal::Share;
        let mut lost = Vec::new();
        let mut whole = Vec::new();
        for (addr, conn) in &self.conns {
            if conn.facts.deaf || conn.task.is_finished() {
                lost.push((*addr, conn.link));
            } else if share && !conn.have.is_empty() && (0..pieces).all(|at| bit(&conn.have, at)) {
                whole.push(*addr);
            }
        }
        if !lost.is_empty() {
            // Its last message may still wait here, and says whether the peer broke the rules.
            for _ in 0..MAX_EVENTS {
                let Ok(event) = self.events.1.try_recv() else {
                    break;
                };
                self.on_event(event);
            }
        }
        for (addr, link) in lost {
            if self.conns.get(&addr).is_some_and(|conn| conn.link == link) {
                self.close(addr, "the connection is stuck");
            }
        }
        // Two that have everything have nothing to say to each other.
        for addr in whole {
            self.forget(addr);
            if let Some(known) = self.known.get_mut(&addr) {
                known.failures = MAX_PEER_FAILURES;
                known.next = Instant::now() + Duration::from_mins(30);
            }
        }
        if self.conns.len() >= MAX_CONNECTIONS
            && self.known.values().any(|known| known.failures == 0)
        {
            let useless = self.conns.iter().find(|(_, conn)| {
                conn.received == 0 && !conn.facts.asks && conn.since.elapsed() > USELESS_AFTER
            });
            if let Some((&addr, _)) = useless {
                self.close(addr, "was of no use");
            }
        }
    }

    fn phase(&self, connected: usize) -> TorrentPhase {
        let loads = connected > 0 || self.webs.iter().any(|web| web.busy > 0);
        match self.goal {
            Goal::Share => TorrentPhase::Sharing,
            Goal::Details if loads => TorrentPhase::FetchingDetails,
            Goal::Download if loads || self.picker.left() == 0 => TorrentPhase::Downloading,
            _ => TorrentPhase::LookingForPeers,
        }
    }

    /// Publishes what the interface shows.
    fn publish(&self) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let connected = |addr| {
            let conn: Option<&Conn> = self.conns.get(addr);
            conn.is_some_and(|conn| conn.facts.ready)
        };
        // Most useful first.
        let peers = self.known.iter().map(|(addr, known)| {
            let useful = known.bytes + known.uploaded;
            (!useful, u64::from(!connected(addr)), *addr)
        });
        let peers = sorted(peers.collect()).take(MAX_SNAPSHOT_PEERS);
        let peers = peers.filter_map(|(_, idle, addr)| {
            let known = self.known.get(&addr)?;
            Some(PeerSnap {
                addr,
                bytes: known.bytes,
                uploaded: known.uploaded,
                connected: idle == 0,
                evicted: known.banned,
            })
        });
        let count = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
        let ready = self.conns.values().filter(|conn| conn.facts.ready).count();
        let webseeds = self.webs.iter().map(|web| WebSeedSnap {
            host: webseed_host(&web.url),
            bytes: web.bytes,
            evicted: web.evicted,
        });
        snapshot.send_replace(PeerSnapshot {
            phase: self.phase(ready),
            peer_count: count(self.known.len()),
            connected: count(ready),
            peers: peers.collect(),
            webseeds: webseeds.collect(),
            bytes_from_peers: self.from_peers,
            bytes_from_webseeds: self.from_webs,
            uploaded_bytes: self.uploaded(),
            verified_bytes: self.verified,
            total_bytes: self.total,
        });
    }
}

/// Starts a task. Boxed, so that all tasks share one compiled copy of the machinery around them.
pub(super) fn spawn<T: Send + 'static>(
    tasks: &mut JoinSet<T>,
    task: BoxFuture<'static, T>,
) -> AbortHandle {
    tasks.spawn(task)
}

/// Two numbers and an address. The smallest comes first, so `!number` puts the largest first.
type Rank = (u64, u64, SocketAddr);

fn sorted(mut ranks: Vec<Rank>) -> std::vec::IntoIter<Rank> {
    ranks.sort_unstable();
    ranks.into_iter()
}

fn ask_details(conn: &mut Conn) {
    let Some(fetch) = &mut conn.fetch else {
        return;
    };
    let id = fetch.id;
    conn.asked_at = Instant::now();
    for block in fetch.next() {
        conn.tell(Command::AskDetails(id, block));
    }
}

/// How many bytes `ratio` asks for. Without a sensible ratio, none.
#[must_use]
pub fn goal_of_ratio(ratio: f64, size: u64) -> u64 {
    if !ratio.is_finite() || ratio <= 0.0 {
        return 0;
    }
    // A float is precise enough here, and the conversion stops at the limits of the type.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let bytes = (size as f64 * ratio).ceil() as u64;
    bytes
}

fn generate_peer_id() -> [u8; 20] {
    let mut id = [0u8; 20];
    id[0..8].copy_from_slice(b"-EZ0100-");
    let _ = aws_lc_rs::rand::fill(&mut id[8..]);
    id
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}
