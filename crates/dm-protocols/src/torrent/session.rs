//! The life of one peer connection: one half reads what the peer says and reports it to the
//! engine, the other half writes what the engine wants and the blocks that the peer may have.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dm_net::BandwidthPacer;
use librqbit_peer_protocol::{MY_EXTENDED_UT_METADATA, MY_EXTENDED_UT_PEX};
use tokio::io::{AsyncWriteExt as _, BufReader};
use tokio::net::tcp::{ReadHalf, WriteHalf};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout};

use super::layout::StagedProbe;
use super::picker::Block;
use super::tracker::{parse_compact_v4, parse_compact_v6};
use super::wire::{
    BITFIELD, BLOCK, CANCEL, CHOKE, Dialer, EXTENDED, End, HAVE, INTERESTED, NOT_INTERESTED, PIECE,
    REQUEST, UNCHOKE, bit, bytes, decode, field, handshake, number, put, read_message,
    whole_number,
};

/// Commands that may wait for a connection. A peer that is slower than that is given up.
pub(super) const MAX_COMMANDS: usize = 1024;
/// Requests of a peer that may wait.
const MAX_REQUESTS: usize = 250;
/// BEP 11: a peer names others about once a minute.
const PEX_PAUSE: Duration = Duration::from_secs(20);
const MAX_PEX_PEERS: usize = 100;
const KEEP_ALIVE: Duration = Duration::from_secs(90);
/// A peer that says nothing at all for this long is gone.
const SILENCE: Duration = Duration::from_secs(150);
const WRITE_LIMIT: Duration = Duration::from_secs(60);
/// How long a peer may take to read the last blocks.
pub(super) const GOODBYE: Duration = Duration::from_secs(3);
/// Bytes that a peer may make us read from the disk without taking them.
const MAX_IDLE_READS: u64 = 128 * 1024 * 1024;

/// What all connections of one torrent share.
pub(super) struct Shared {
    pub(super) info_hash: [u8; 20],
    pub(super) peer_id: [u8; 20],
    pub(super) dialer: Dialer,
    pub(super) pacer: Arc<BandwidthPacer>,
    /// Peers may name other peers. Never for a private torrent (BEP 27).
    pub(super) pex: bool,
    /// Where stored pieces are read from. `None` while only the details are fetched.
    pub(super) files: Option<Arc<StagedProbe>>,
    /// The pieces that others may have, one bit each.
    pub(super) offered: Mutex<Vec<u8>>,
    /// How much may be uploaded in this run. With 0 nobody is unchoked.
    pub(super) allowance: u64,
    pub(super) uploaded: AtomicU64,
    pub(super) downloaded: AtomicU64,
    pub(super) left: AtomicU64,
    pub(super) wants_peers: AtomicBool,
}

impl Shared {
    pub(super) fn offered(&self) -> MutexGuard<'_, Vec<u8>> {
        self.offered.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the share ratio is reached. Without a ratio it always is.
    pub(super) fn gave_enough(&self) -> bool {
        self.uploaded.load(Ordering::Relaxed) >= self.allowance
    }
}

/// What a connection is told.
#[derive(Debug)]
pub(super) enum Command {
    Interested(bool),
    /// Whether the peer may ask for blocks.
    Serve(bool),
    Have(u32),
    Ask(Block),
    Cancel(Block),
    /// The extension id that the peer chose, and a block of the details.
    AskDetails(u8, u32),
    /// The peer asks for a block, or does not want it any more.
    Asked(Block),
    Unasked(Block),
    /// Send what is left and end.
    Bye,
}

/// What a connection reports.
#[derive(Debug)]
pub(super) struct Event {
    pub(super) from: SocketAddr,
    /// Tells apart two connections to the same address.
    pub(super) link: u32,
    pub(super) what: What,
}

#[derive(Debug)]
pub(super) enum What {
    /// The handshake is done. `true`: the peer knows extended messages.
    Ready(bool),
    Extensions {
        /// The id for `ut_metadata` and the size of the details.
        details: Option<(u8, u32)>,
        /// How many requests the peer keeps.
        queue: Option<u32>,
    },
    Pieces(Vec<u8>),
    Have(u32),
    Choked(bool),
    Interested(bool),
    Block {
        piece: u32,
        begin: u32,
        /// The whole message. The block starts at [`BLOCK_AT`].
        message: Vec<u8>,
    },
    /// A block of the details, or a refusal.
    Details(u32, Option<Vec<u8>>),
    Peers(Vec<SocketAddr>),
    /// The peer sent no block for a while.
    Stalled,
    Uploaded(u32),
    /// A stored piece cannot be read, or its hash is wrong now.
    Damaged(u32),
    Closed(End),
}

pub(super) const BLOCK_AT: usize = 9;

struct Reports {
    from: SocketAddr,
    link: u32,
    events: mpsc::Sender<Event>,
}

impl Reports {
    async fn send(&self, what: What) {
        let (from, link) = (self.from, self.link);
        // Without an engine, this task is about to be aborted.
        let _ = self.events.send(Event { from, link, what }).await;
    }
}

/// Runs a connection from dialling to its end, which is always the last event.
pub(super) async fn run(
    shared: Arc<Shared>,
    from: SocketAddr,
    link: u32,
    commands: (mpsc::Sender<Command>, mpsc::Receiver<Command>),
    events: mpsc::Sender<Event>,
) {
    let reports = Reports { from, link, events };
    let end = match talk(&shared, commands, &reports).await {
        Ok(()) => End::Gone("done".to_owned()),
        Err(end) => end,
    };
    reports.send(What::Closed(end)).await;
}

async fn talk(
    shared: &Shared,
    (own, mut commands): (mpsc::Sender<Command>, mpsc::Receiver<Command>),
    reports: &Reports,
) -> Result<(), End> {
    let mut stream = shared.dialer.dial(reports.from).await.map_err(End::gone)?;
    let greeting = handshake(&mut stream, shared.info_hash, shared.peer_id);
    let extended = timeout(shared.dialer.timeout, greeting)
        .await
        .map_err(|_| End::gone("no handshake in time"))??;
    reports.send(What::Ready(extended)).await;

    let (from, to) = stream.split();
    let first = first_messages(shared, extended);
    let reading = read(shared, from, &own, reports);
    let writing = write(shared, to, &mut commands, first, reports);
    tokio::pin!(reading, writing);
    tokio::select! {
        end = &mut reading => end,
        end = &mut writing => {
            end?;
            // The connection is closed only when the peer has read everything, or it is lost.
            let _ = timeout(GOODBYE, reading).await;
            Ok(())
        }
    }
}

/// Our pieces, if we share them, and our extensions.
fn first_messages(shared: &Shared, extended: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if shared.allowance > 0 {
        let offered = shared.offered();
        if offered.iter().any(|byte| *byte != 0) {
            put(&mut out, BITFIELD, &[], &offered);
        }
    }
    if extended {
        let details = if shared.files.is_none() {
            format!("11:ut_metadatai{MY_EXTENDED_UT_METADATA}e")
        } else {
            String::new()
        };
        let pex = if shared.pex {
            format!("6:ut_pexi{MY_EXTENDED_UT_PEX}e")
        } else {
            String::new()
        };
        let hello = format!("\0d1:md{details}{pex}e4:reqqi{MAX_REQUESTS}ee");
        put(&mut out, EXTENDED, &[], hello.as_bytes());
    }
    out
}

async fn read(
    shared: &Shared,
    from: ReadHalf<'_>,
    own: &mpsc::Sender<Command>,
    reports: &Reports,
) -> Result<(), End> {
    let mut from = BufReader::with_capacity(4 * BLOCK as usize, from);
    let patience = shared.dialer.timeout * 4;
    let mut message = Vec::new();
    let mut named: Option<Instant> = None;
    // The last message, and the last block or answer of the engine to a stall.
    let (mut heard, mut fed) = (Instant::now(), Instant::now());
    loop {
        let more = {
            let next = read_message(&mut from, &mut message);
            tokio::pin!(next);
            loop {
                tokio::select! {
                    biased;
                    more = &mut next => break more?,
                    () = sleep_until(fed + patience) => {
                        if heard.elapsed() > SILENCE {
                            return Err(End::gone("the peer is silent"));
                        }
                        fed = Instant::now();
                        reports.send(What::Stalled).await;
                    }
                }
            }
        };
        heard = Instant::now();
        let Some((&id, body)) = message.split_first().filter(|_| more) else {
            continue;
        };
        let what = match (id, body.len()) {
            (CHOKE | UNCHOKE, 0) => What::Choked(id == CHOKE),
            (INTERESTED | NOT_INTERESTED, 0) => What::Interested(id == INTERESTED),
            (HAVE, 4) => What::Have(number(body, 0)),
            (BITFIELD, _) => What::Pieces(body.to_vec()),
            (REQUEST | CANCEL, 12) => {
                let block = Block {
                    piece: number(body, 0),
                    begin: number(body, 4),
                    len: number(body, 8),
                };
                if !exists(shared, block) {
                    return Err(End::Broken("asked for a block that does not exist"));
                }
                // A peer that asks faster than we answer is not heard.
                let _ = own.try_send(if id == REQUEST {
                    Command::Asked(block)
                } else {
                    Command::Unasked(block)
                });
                continue;
            }
            (PIECE, 9..) => {
                // While this waits for the speed limit, the peer is not blamed for its silence.
                shared.pacer.take(body.len() - 8).await;
                What::Block {
                    piece: number(body, 0),
                    begin: number(body, 4),
                    message: std::mem::take(&mut message),
                }
            }
            (EXTENDED, 1..) => {
                let may_name = shared.pex && named.is_none_or(|at| at.elapsed() >= PEX_PAUSE);
                let Some(what) = extension(shared, body, may_name) else {
                    continue;
                };
                if matches!(what, What::Peers(_)) {
                    named = Some(heard);
                }
                what
            }
            (CHOKE..=CANCEL, _) => {
                return Err(End::Broken("sent a message with a wrong length"));
            }
            // Messages of extensions that we did not offer.
            _ => continue,
        };
        let progress = matches!(what, What::Block { .. } | What::Details(..));
        reports.send(what).await;
        if progress {
            fed = Instant::now();
        }
    }
}

/// Whether the torrent has this block and it is not larger than usual.
fn exists(shared: &Shared, block: Block) -> bool {
    let Some(files) = &shared.files else {
        return false;
    };
    let piece = files.pieces.get(block.piece as usize);
    (1..=BLOCK).contains(&block.len)
        && piece.is_some_and(|p| u64::from(block.begin) + u64::from(block.len) <= p.length)
}

/// An extended message (BEP 10). What cannot be read is left out.
fn extension(shared: &Shared, body: &[u8], may_name: bool) -> Option<What> {
    let (&id, data) = body.split_first()?;
    match id {
        0 => {
            let (hello, _) = decode(data)?;
            let id = field(&hello, "m").and_then(|ids| field(ids, "ut_metadata"));
            Some(What::Extensions {
                details: whole_number(id)
                    .filter(|id| *id != 0)
                    .zip(whole_number(field(&hello, "metadata_size"))),
                queue: whole_number(field(&hello, "reqq")),
            })
        }
        MY_EXTENDED_UT_METADATA if shared.files.is_none() => {
            let (head, rest) = decode(data)?;
            let block = match whole_number(field(&head, "msg_type")) {
                Some(1u32) => Some(rest.to_vec()),
                Some(2) => None,
                _ => return None,
            };
            Some(What::Details(whole_number(field(&head, "piece"))?, block))
        }
        MY_EXTENDED_UT_PEX if may_name => {
            let (pex, _) = decode(data)?;
            let mut peers = Vec::new();
            let allow_lan = shared.dialer.allow_lan;
            parse_compact_v4(bytes(field(&pex, "added")), allow_lan, &mut peers);
            parse_compact_v6(bytes(field(&pex, "added6")), allow_lan, &mut peers);
            peers.truncate(MAX_PEX_PEERS);
            Some(What::Peers(peers))
        }
        _ => None,
    }
}

async fn write(
    shared: &Shared,
    mut to: WriteHalf<'_>,
    commands: &mut mpsc::Receiver<Command>,
    mut out: Vec<u8>,
    reports: &Reports,
) -> Result<(), End> {
    let mut asked: VecDeque<Block> = VecDeque::new();
    let mut shelf = Shelf::default();
    let mut serving = false;
    let mut bye = false;
    while !bye {
        let command = if out.is_empty() && asked.is_empty() {
            if let Ok(command) = timeout(KEEP_ALIVE, commands.recv()).await {
                if command.is_none() {
                    return Ok(());
                }
                command
            } else {
                out.extend_from_slice(&[0; 4]);
                None
            }
        } else {
            commands.try_recv().ok()
        };
        let mut given = 0;
        if let Some(command) = command {
            match command {
                Command::Interested(true) => put(&mut out, INTERESTED, &[], &[]),
                Command::Interested(false) => put(&mut out, NOT_INTERESTED, &[], &[]),
                Command::Serve(yes) => {
                    serving = yes;
                    if !yes {
                        asked.clear();
                        shelf.piece = None;
                    }
                    put(&mut out, if yes { UNCHOKE } else { CHOKE }, &[], &[]);
                }
                Command::Have(piece) => put(&mut out, HAVE, &[piece], &[]),
                Command::Ask(b) => put(&mut out, REQUEST, &[b.piece, b.begin, b.len], &[]),
                Command::Cancel(b) => put(&mut out, CANCEL, &[b.piece, b.begin, b.len], &[]),
                Command::AskDetails(id, block) => {
                    let question = format!("d8:msg_typei0e5:piecei{block}ee");
                    put(
                        &mut out,
                        EXTENDED,
                        &[],
                        &[&[id], question.as_bytes()].concat(),
                    );
                }
                Command::Asked(block) => {
                    if serving && asked.len() < MAX_REQUESTS {
                        asked.push_back(block);
                    }
                }
                Command::Unasked(block) => asked.retain(|other| *other != block),
                Command::Bye => bye = true,
            }
            // Small messages that wait already go out together.
            if !bye && out.len() < 4096 {
                continue;
            }
        } else if out.is_empty()
            && let Some(block) = asked.pop_front()
            && shelf.put_block(shared, block, &mut out, reports).await?
        {
            given = block.len;
        }
        if !out.is_empty() {
            timeout(WRITE_LIMIT, to.write_all(&out))
                .await
                .map_err(|_| End::gone("the peer does not read"))?
                .map_err(End::gone)?;
            out.clear();
        }
        if given > 0 {
            shared
                .uploaded
                .fetch_add(u64::from(given), Ordering::Relaxed);
            reports.send(What::Uploaded(given)).await;
        }
    }
    to.shutdown().await.map_err(End::gone)
}

/// The piece that is given to a peer. It is read as a whole, because only the hash of a whole
/// piece tells whether the file is still the right one.
#[derive(Default)]
struct Shelf {
    piece: Option<(u32, Vec<u8>)>,
    read: u64,
    given: u64,
}

impl Shelf {
    /// Appends a block that a peer asked for. `false`: the peer does not get it.
    async fn put_block(
        &mut self,
        shared: &Shared,
        block: Block,
        out: &mut Vec<u8>,
        reports: &Reports,
    ) -> Result<bool, End> {
        let index = block.piece as usize;
        let Some(files) = &shared.files else {
            return Ok(false);
        };
        if shared.gave_enough() || !bit(&shared.offered(), index) {
            return Ok(false);
        }
        if self
            .piece
            .as_ref()
            .is_none_or(|(held, _)| *held != block.piece)
        {
            self.piece = None;
            self.read += files.pieces[index].length;
            if self.read > MAX_IDLE_READS + 8 * self.given {
                return Err(End::gone("asks for blocks in a wasteful order"));
            }
            let files = Arc::clone(files);
            let read = tokio::task::spawn_blocking(move || files.read(&files.pieces[index])).await;
            let Some(data) = read.ok().flatten() else {
                reports.send(What::Damaged(block.piece)).await;
                return Ok(false);
            };
            self.piece = Some((block.piece, data));
        }
        let (begin, len) = (block.begin as usize, block.len as usize);
        let Some(data) = self
            .piece
            .as_ref()
            .and_then(|(_, data)| data.get(begin..begin + len))
        else {
            return Ok(false);
        };
        shared.pacer.take(len).await;
        put(out, PIECE, &[block.piece, block.begin], data);
        self.given += u64::from(block.len);
        Ok(true)
    }
}
