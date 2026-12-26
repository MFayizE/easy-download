//! Local torrents, peers, trackers, DHT nodes and proxies. Nothing here leaves 127.0.0.1. The tests
//! of the daemon use this file too.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dm_protocol::v1::{ProxyScheme, ProxySpec};
use dm_protocols::torrent::metadata::sha1_bytes;
use dm_protocols::torrent::{TorrentMetadata, parse_torrent_bytes};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::watch;

/// The numbers under which the engine wants messages of the extensions.
pub const UT_PEX: u8 = 1;
pub const UT_METADATA: u8 = 3;
pub const BLOCK: usize = 16 * 1024;
pub const KIB: usize = 1024;

// ---- A torrent ----

pub struct Torrent {
    pub data: Vec<u8>,
    pub piece_len: usize,
    pub info: Vec<u8>,
    pub hash: [u8; 20],
}

pub fn random_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.extend_from_slice(&state.to_le_bytes());
    }
    out.truncate(len);
    out
}

impl Torrent {
    /// `files` are the sizes of the files. With one, it is a torrent of a single file.
    pub fn new(files: &[usize], piece_len: usize, private: bool) -> Arc<Self> {
        let data = random_bytes(files.iter().sum(), files.len() as u64 + piece_len as u64);
        let hashes: Vec<u8> = data.chunks(piece_len).flat_map(sha1_bytes).collect();
        let mut info = b"d".to_vec();
        if let [len] = files {
            info.extend(format!("6:lengthi{len}e").bytes());
        } else {
            info.extend(b"5:filesl");
            for (at, len) in files.iter().enumerate() {
                info.extend(format!("d6:lengthi{len}e4:pathl2:f{at}ee").bytes());
            }
            info.push(b'e');
        }
        info.extend(format!("4:name4:data12:piece lengthi{piece_len}e").bytes());
        info.extend(format!("6:pieces{}:", hashes.len()).bytes());
        info.extend(&hashes);
        if private {
            info.extend(b"7:privatei1e");
        }
        info.push(b'e');
        Arc::new(Self {
            hash: sha1_bytes(&info),
            data,
            piece_len,
            info,
        })
    }

    pub fn pieces(&self) -> usize {
        self.data.len().div_ceil(self.piece_len)
    }

    pub fn meta(&self, trackers: &[String]) -> TorrentMetadata {
        let mut file = b"d".to_vec();
        if !trackers.is_empty() {
            file.extend(b"13:announce-listl");
            for tracker in trackers {
                file.extend(format!("l{}:{tracker}e", tracker.len()).bytes());
            }
            file.push(b'e');
        }
        file.extend(b"4:info");
        file.extend(&self.info);
        file.push(b'e');
        parse_torrent_bytes(&file).expect("torrent")
    }

    pub fn magnet(&self) -> String {
        let hash = dm_storage::encode_hex_lower(&self.hash);
        format!("magnet:?xt=urn:btih:{hash}")
    }
}

// ---- A peer ----

pub fn frame(id: u8, body: &[u8]) -> Vec<u8> {
    let len = u32::try_from(1 + body.len()).expect("length");
    [&len.to_be_bytes()[..], &[id], body].concat()
}

pub fn extended(id: u8, body: &[u8]) -> Vec<u8> {
    frame(20, &[&[id], body].concat())
}

pub fn number(data: &[u8], at: usize) -> usize {
    u32::from_be_bytes(data[at..at + 4].try_into().expect("number")) as usize
}

pub fn compact(addrs: &[SocketAddr]) -> Vec<u8> {
    let mut out = Vec::new();
    for addr in addrs {
        out.extend([127, 0, 0, 1]);
        out.extend(addr.port().to_be_bytes());
    }
    out
}

/// The next message, or `None` at the end of the connection.
pub async fn next_frame(from: &mut TcpStream) -> Option<Vec<u8>> {
    loop {
        let mut len = [0; 4];
        from.read_exact(&mut len).await.ok()?;
        let mut body = vec![0; u32::from_be_bytes(len) as usize];
        from.read_exact(&mut body).await.ok()?;
        if !body.is_empty() {
            return Some(body);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Takes {
    Nothing,
    /// Asks for blocks when it may.
    Politely,
    /// Asks for blocks although it may not.
    Always,
}

/// What a local peer does. The default has everything and is honest.
#[derive(Clone)]
pub struct Peer {
    pub torrent: Arc<Torrent>,
    pub have: Vec<bool>,
    pub lies: bool,
    pub leaves_after: usize,
    pub chokes_after: usize,
    /// Raw bytes right after the handshake.
    pub says: Vec<u8>,
    /// Holds back its blocks until this is true.
    pub open: watch::Receiver<bool>,
    pub takes: Takes,
    /// The details that it gives, the size that it claims, and how many blocks of them it gives.
    pub details: Vec<u8>,
    pub details_size: usize,
    pub details_blocks: usize,
    /// The peers that it names.
    pub names: Vec<SocketAddr>,
}

#[derive(Default)]
pub struct Seen {
    pub connections: AtomicUsize,
    pub ended: AtomicUsize,
    /// Blocks that it gave.
    pub gave: AtomicUsize,
    pub details_given: AtomicUsize,
    pub unchoked: AtomicBool,
    pub offered: Mutex<BTreeSet<usize>>,
    /// The blocks that it got, by piece and offset.
    pub got: Mutex<BTreeMap<(usize, usize), Vec<u8>>>,
}

impl Seen {
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    pub fn gave(&self) -> usize {
        self.gave.load(Ordering::SeqCst)
    }

    pub fn offered(&self) -> Vec<usize> {
        self.offered.lock().expect("lock").iter().copied().collect()
    }

    pub fn got_bytes(&self) -> usize {
        self.got.lock().expect("lock").values().map(Vec::len).sum()
    }

    pub fn assert_right(&self, torrent: &Torrent) {
        for ((piece, begin), block) in &*self.got.lock().expect("lock") {
            let at = piece * torrent.piece_len + begin;
            assert!(torrent.data[at..at + block.len()] == block[..]);
        }
    }
}

pub struct Running {
    pub addr: SocketAddr,
    pub seen: Arc<Seen>,
}

impl Peer {
    pub fn new(torrent: &Arc<Torrent>) -> Self {
        Self {
            torrent: Arc::clone(torrent),
            have: vec![true; torrent.pieces()],
            lies: false,
            leaves_after: usize::MAX,
            chokes_after: usize::MAX,
            says: Vec::new(),
            open: watch::channel(true).1,
            takes: Takes::Nothing,
            details: torrent.info.clone(),
            details_size: torrent.info.len(),
            details_blocks: usize::MAX,
            names: Vec::new(),
        }
    }

    /// One that has nothing and wants everything.
    pub fn taker(torrent: &Arc<Torrent>, takes: Takes) -> Self {
        Self {
            have: vec![false; torrent.pieces()],
            takes,
            ..Self::new(torrent)
        }
    }

    pub async fn start(self) -> Running {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("address");
        let seen = Arc::new(Seen::default());
        let shared = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (peer, seen) = (self.clone(), Arc::clone(&shared));
                seen.connections.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    peer.talk(stream, &seen).await;
                    seen.ended.fetch_add(1, Ordering::SeqCst);
                });
            }
        });
        Running { addr, seen }
    }

    #[allow(clippy::too_many_lines)] // one arm for each message
    async fn talk(mut self, mut stream: TcpStream, seen: &Seen) -> Option<()> {
        let _ = stream.set_nodelay(true);
        let mut hello = [0; 68];
        stream.read_exact(&mut hello).await.ok()?;
        if hello[28..48] != self.torrent.hash {
            return None;
        }
        hello[48..].copy_from_slice(&[b'x'; 20]);
        let mut first = hello.to_vec();
        first.extend(&self.says);
        if self.says.is_empty() {
            let mut have = vec![0u8; self.have.len().div_ceil(8)];
            for at in (0..self.have.len()).filter(|at| self.have[*at]) {
                have[at / 8] |= 0x80 >> (at % 8);
            }
            first.extend(frame(5, &have));
            let size = self.details_size;
            let hello = format!("d1:md11:ut_metadatai7ee13:metadata_sizei{size}e4:reqqi200ee");
            first.extend(extended(0, hello.as_bytes()));
            if self.takes != Takes::Nothing {
                first.extend(frame(2, &[]));
            }
            if !self.names.is_empty() {
                let added = compact(&self.names);
                let mut body = format!("d5:added{}:", added.len()).into_bytes();
                body.extend(added);
                body.push(b'e');
                first.extend(extended(UT_PEX, &body));
            }
        }
        stream.write_all(&first).await.ok()?;
        if self.says.is_empty() && self.have.contains(&true) {
            let opened = self.open.wait_for(|open| *open);
            let limit = Duration::from_secs(60);
            tokio::time::timeout(limit, opened).await.ok()?.ok()?;
            stream.write_all(&frame(1, &[])).await.ok()?;
        }
        let mut given = 0;
        let mut may_take = self.takes == Takes::Always;
        while let Some(message) = next_frame(&mut stream).await {
            let body = &message[1..];
            let mut offered = Vec::new();
            match message[0] {
                0 => may_take = self.takes == Takes::Always,
                1 => {
                    seen.unchoked.store(true, Ordering::SeqCst);
                    may_take = self.takes != Takes::Nothing;
                    offered = seen.offered();
                }
                4 => offered.push(number(body, 0)),
                5 => {
                    let all = 0..self.have.len();
                    offered = all
                        .filter(|at| body[at / 8] & (0x80 >> (at % 8)) != 0)
                        .collect();
                }
                6 => {
                    let (piece, begin, len) = (number(body, 0), number(body, 4), number(body, 8));
                    assert!(self.have[piece], "asked for a piece that was not offered");
                    let at = piece * self.torrent.piece_len + begin;
                    let mut out = Vec::with_capacity(len + 13);
                    out.extend(u32::try_from(len + 9).expect("length").to_be_bytes());
                    out.push(7);
                    out.extend(&body[..8]);
                    out.extend(&self.torrent.data[at..at + len]);
                    if self.lies {
                        out[13] ^= 0xFF;
                    }
                    stream.write_all(&out).await.ok()?;
                    seen.gave.fetch_add(1, Ordering::SeqCst);
                    given += 1;
                    if given == self.leaves_after {
                        // What it gave still arrives.
                        stream.shutdown().await.ok()?;
                        while next_frame(&mut stream).await.is_some() {}
                        return None;
                    }
                    if given == self.chokes_after {
                        // What was asked for until now is forgotten.
                        stream.write_all(&frame(0, &[])).await.ok()?;
                        let mut rest = [0; 4096];
                        while let Ok(read) =
                            tokio::time::timeout(Duration::from_millis(300), stream.read(&mut rest))
                                .await
                        {
                            if read.ok()? == 0 {
                                return None;
                            }
                        }
                        stream.write_all(&frame(1, &[])).await.ok()?;
                    }
                }
                7 => {
                    let mut got = seen.got.lock().expect("lock");
                    got.insert((number(body, 0), number(body, 4)), body[8..].to_vec());
                }
                20 if body[0] == 7 => {
                    let text = String::from_utf8_lossy(&body[1..]).into_owned();
                    let block = text.strip_prefix("d8:msg_typei0e5:piecei");
                    let block = block
                        .and_then(|rest| rest.strip_suffix("ee"))
                        .expect("question");
                    let block: usize = block.parse().expect("block");
                    let answer = if block < self.details_blocks {
                        seen.details_given.fetch_add(1, Ordering::SeqCst);
                        let part = self.details.chunks(BLOCK).nth(block).expect("block");
                        let size = self.details.len();
                        let head = format!("d8:msg_typei1e5:piecei{block}e10:total_sizei{size}ee");
                        [head.as_bytes(), part].concat()
                    } else {
                        format!("d8:msg_typei2e5:piecei{block}ee").into_bytes()
                    };
                    let answer = extended(UT_METADATA, &answer);
                    stream.write_all(&answer).await.ok()?;
                }
                _ => {}
            }
            seen.offered.lock().expect("lock").extend(&offered);
            if may_take {
                let mut out = Vec::new();
                for piece in offered.into_iter().filter(|piece| !self.have[*piece]) {
                    let start = piece * self.torrent.piece_len;
                    let len = (self.torrent.data.len() - start).min(self.torrent.piece_len);
                    for begin in (0..len).step_by(BLOCK) {
                        let numbers = [piece, begin, (len - begin).min(BLOCK)];
                        let numbers = numbers.map(|n| u32::try_from(n).expect("number"));
                        out.extend(frame(6, &numbers.map(u32::to_be_bytes).concat()));
                    }
                }
                stream.write_all(&out).await.ok()?;
            }
        }
        None
    }
}

// ---- Trackers and others ----

pub struct Tracker {
    pub url: String,
    /// The questions that it got.
    pub asked: Arc<Mutex<Vec<String>>>,
}

/// Gives the first answer to the first question, and the last one to all that follow.
pub async fn tracker(answers: Vec<Vec<SocketAddr>>) -> Tracker {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!(
        "http://{}/announce",
        listener.local_addr().expect("address")
    );
    let asked = Arc::new(Mutex::new(Vec::new()));
    let list = Arc::clone(&asked);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut question = Vec::new();
            while !question.ends_with(b"\r\n\r\n") {
                let Ok(byte) = stream.read_u8().await else {
                    break;
                };
                question.push(byte);
            }
            let number = {
                let mut list = list.lock().expect("lock");
                let line = question.split(|byte| *byte == b'\r').next().unwrap_or(&[]);
                list.push(String::from_utf8_lossy(line).into_owned());
                list.len() - 1
            };
            let peers = compact(answers.get(number).or(answers.last()).map_or(&[], |a| a));
            let mut body = format!("d8:intervali1e5:peers{}:", peers.len()).into_bytes();
            body.extend(peers);
            body.push(b'e');
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(&[head.as_bytes(), &body].concat()).await;
        }
    });
    Tracker { url, asked }
}

/// A UDP socket that counts what arrives and, as a DHT node, names `peer`.
pub async fn udp_node(peer: SocketAddr) -> (SocketAddr, Arc<AtomicUsize>) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
    let addr = socket.local_addr().expect("address");
    let count = Arc::new(AtomicUsize::new(0));
    let packets = Arc::clone(&count);
    tokio::spawn(async move {
        let mut packet = [0; 2048];
        while let Ok((len, from)) = socket.recv_from(&mut packet).await {
            packets.fetch_add(1, Ordering::SeqCst);
            let key = &packet[len.saturating_sub(11)..len.saturating_sub(7)];
            let answer = [
                b"d1:rd2:id20:aaaaaaaaaaaaaaaaaaaa6:valuesl6:".as_slice(),
                &compact(&[peer]),
                b"ee1:t4:",
                key,
                b"1:y1:re",
            ];
            let _ = socket.send_to(&answer.concat(), from).await;
        }
    });
    (addr, count)
}

/// A proxy for SOCKS5 and for CONNECT. Counts its connections.
pub async fn proxy(scheme: ProxyScheme) -> (ProxySpec, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let count = Arc::new(AtomicUsize::new(0));
    let connections = Arc::clone(&count);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            connections.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let (to, answer): (SocketAddr, &[u8]) = if scheme == ProxyScheme::Http {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        head.push(stream.read_u8().await.ok()?);
                    }
                    let head = String::from_utf8(head).ok()?;
                    let to = head.strip_prefix("CONNECT ")?.split(' ').next()?;
                    (to.parse().ok()?, b"HTTP/1.1 200 OK\r\n\r\n")
                } else {
                    let mut greeting = [0; 2];
                    stream.read_exact(&mut greeting).await.ok()?;
                    let mut methods = vec![0; usize::from(greeting[1])];
                    stream.read_exact(&mut methods).await.ok()?;
                    stream.write_all(&[5, 0]).await.ok()?;
                    let mut wish = [0; 10];
                    stream.read_exact(&mut wish).await.ok()?;
                    assert_eq!(wish[..4], [5, 1, 0, 1], "an IPv4 address");
                    let ip: [u8; 4] = wish[4..8].try_into().ok()?;
                    let port = u16::from_be_bytes([wish[8], wish[9]]);
                    ((ip, port).into(), &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                };
                let mut target = TcpStream::connect(to).await.ok()?;
                stream.write_all(answer).await.ok()?;
                copy_bidirectional(&mut stream, &mut target).await.ok()
            });
        }
    });
    let spec = ProxySpec {
        scheme,
        host: "127.0.0.1".to_owned(),
        port,
        username: None,
        password: None,
    };
    (spec, count)
}

/// An address where nobody answers.
pub async fn nobody() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    listener.local_addr().expect("address")
}

pub async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(60), "never: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
