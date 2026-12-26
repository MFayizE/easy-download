//! Questions to the distributed table of peers (BEP 5). Downdeck only asks: it says so in every
//! packet (BEP 43), answers nobody and keeps no table for others. IPv4 only.

use std::collections::{HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dm_net::dns::resolve_and_validate;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep, timeout, timeout_at};

use super::discovery::Found;
use super::session::Shared;
use super::tracker::{parse_compact_v4, parse_compact_v6, random_u32};
use super::wire::{Value, bind_udp, bytes, decode, field};

/// Known public nodes, where a search starts.
pub const DHT_START_NODES: [&str; 4] = [
    "router.bittorrent.com:6881",
    "dht.transmissionbt.com:6881",
    "router.utorrent.com:6881",
    "dht.libtorrent.org:25401",
];

/// Open questions, and at the same time how many of the closest nodes have to answer.
const AT_ONCE: usize = 8;
const MAX_QUESTIONS: usize = 200;
const ANSWER_TIME: Duration = Duration::from_secs(2);
const NAME_TIME: Duration = Duration::from_secs(5);
/// The time between two searches, and after one that nobody answered.
const PAUSE: Duration = Duration::from_secs(300);
const SHORT_PAUSE: Duration = Duration::from_secs(30);
/// Of the nodes and peers in one answer. A packet cannot hold many more.
const MAX_IN_ANSWER: usize = 64;
const MAX_NODES: usize = 512;

/// The distance of a node to the hash: the closest come first.
type Distance = [u8; 20];

struct Node {
    distance: Distance,
    addr: SocketAddr,
    asked: bool,
    answered: bool,
}

struct Question {
    key: [u8; 4],
    to: SocketAddr,
    distance: Option<Distance>,
    until: Instant,
}

pub(super) struct Search {
    shared: Arc<Shared>,
    id: [u8; 20],
    /// `host:port` of the first nodes.
    start: Vec<String>,
    /// The closest nodes of the last search.
    close: Vec<SocketAddr>,
}

impl Search {
    pub(super) fn new(shared: Arc<Shared>, start: Vec<String>) -> Self {
        let mut id = [0; 20];
        let _ = aws_lc_rs::rand::fill(&mut id);
        Self {
            shared,
            id,
            start,
            close: Vec::new(),
        }
    }

    /// Searches again and again while peers are wanted.
    pub(super) async fn watch(mut self, found: mpsc::Sender<Found>) {
        loop {
            let mut pause = SHORT_PAUSE;
            if self.shared.wants_peers.load(Ordering::Relaxed) {
                match self.search(&found).await {
                    Ok(0) => tracing::debug!("no DHT node answered"),
                    Ok(_) => pause = PAUSE,
                    Err(error) => tracing::debug!(%error, "DHT search failed"),
                }
            }
            sleep(pause).await;
        }
    }

    /// The addresses to ask first: the best of the last time, then the names.
    async fn first_nodes(&self) -> VecDeque<SocketAddr> {
        let mut nodes: VecDeque<SocketAddr> = self.close.iter().copied().collect();
        let resolver = &self.shared.dialer.resolver;
        for name in &self.start {
            let Some((host, port)) = name.rsplit_once(':') else {
                continue;
            };
            let Ok(port) = port.parse() else {
                continue;
            };
            let allow_lan = self.shared.dialer.allow_lan;
            let asked = resolve_and_validate(resolver.as_ref(), host, port, allow_lan);
            if let Ok(Ok(addrs)) = timeout(NAME_TIME, asked).await {
                nodes.extend(addrs.into_iter().filter(SocketAddr::is_ipv4));
            }
        }
        nodes
    }

    /// One search. Returns how many nodes answered.
    async fn search(&mut self, found: &mpsc::Sender<Found>) -> std::io::Result<usize> {
        let allow_lan = self.shared.dialer.allow_lan;
        let socket = bind_udp(self.shared.dialer.nic.as_ref(), false).await?;
        let mut first = self.first_nodes().await;
        let mut seen: HashSet<SocketAddr> = HashSet::new();
        first.retain(|addr| seen.insert(*addr));
        // The closest node is the first.
        let mut near: Vec<Node> = Vec::new();
        let mut open: Vec<Question> = Vec::new();
        let (mut asked, mut answered) = (0, 0);
        let mut packet = [0u8; 2048];
        loop {
            let now = Instant::now();
            open.retain(|question| question.until > now);
            while open.len() < AT_ONCE && asked < MAX_QUESTIONS {
                let next = first.pop_front().map(|addr| (addr, None));
                let Some((to, distance)) = next.or_else(|| closest_unasked(&mut near)) else {
                    break;
                };
                asked += 1;
                let key = random_u32().to_be_bytes();
                let _ = socket.send_to(&self.question(key), to).await;
                open.push(Question {
                    key,
                    to,
                    distance,
                    until: now + ANSWER_TIME,
                });
            }
            // The first question is the oldest one.
            let Some(until) = open.first().map(|question| question.until) else {
                break;
            };
            let (len, from) = match timeout_at(until, socket.recv_from(&mut packet)).await {
                Err(_) => continue,
                Ok(Ok(got)) => got,
                Ok(Err(_)) => {
                    // Windows reports here that an earlier packet did not arrive.
                    sleep(Duration::from_millis(1)).await;
                    continue;
                }
            };
            let Some((reply, _)) = decode(&packet[..len]) else {
                continue;
            };
            let key = bytes(field(&reply, "t"));
            let asked_for = |question: &Question| question.key == key && question.to == from;
            let Some(at) = open.iter().position(asked_for) else {
                continue;
            };
            let question = open.remove(at);
            let Some(answer @ Value::Dict(_)) = field(&reply, "r") else {
                continue;
            };
            answered += 1;
            if let Some(distance) = question.distance
                && let Ok(at) = place(&near, &distance)
            {
                near[at].answered = true;
            }
            let mut peers = Vec::new();
            let values = match field(answer, "values") {
                Some(Value::List(values)) => &values[..],
                _ => &[],
            };
            for value in values.iter().take(MAX_IN_ANSWER) {
                let value = bytes(Some(value));
                if value.len() == 18 {
                    parse_compact_v6(value, allow_lan, &mut peers);
                } else if value.len() == 6 {
                    parse_compact_v4(value, allow_lan, &mut peers);
                }
            }
            if !peers.is_empty() && found.send(Found::Peers(peers, false)).await.is_err() {
                break;
            }
            let nodes = bytes(field(answer, "nodes"));
            for node in nodes.as_chunks::<26>().0.iter().take(MAX_IN_ANSWER) {
                let mut addr = Vec::new();
                parse_compact_v4(&node[20..], allow_lan, &mut addr);
                let Some(addr) = addr.pop().filter(|addr| seen.insert(*addr)) else {
                    continue;
                };
                let distance = std::array::from_fn(|at| node[at] ^ self.shared.info_hash[at]);
                // Two nodes with one id: the first is kept.
                if let Err(at) = place(&near, &distance) {
                    let node = Node {
                        distance,
                        addr,
                        asked: false,
                        answered: false,
                    };
                    near.insert(at, node);
                    near.truncate(MAX_NODES);
                }
            }
        }
        let good = near.iter().filter(|node| node.answered);
        self.close = good.take(2 * AT_ONCE).map(|node| node.addr).collect();
        Ok(answered)
    }

    fn question(&self, key: [u8; 4]) -> Vec<u8> {
        [
            b"d1:ad2:id20:".as_slice(),
            &self.id,
            b"9:info_hash20:",
            &self.shared.info_hash,
            b"e1:q9:get_peers2:roi1e1:t4:",
            &key,
            b"1:y1:qe",
        ]
        .concat()
    }
}

/// Where the node with this distance is, or where it belongs.
fn place(near: &[Node], distance: &Distance) -> Result<usize, usize> {
    near.binary_search_by(|node| node.distance.cmp(distance))
}

/// The closest node that was not asked. `None` when enough closer ones have answered.
fn closest_unasked(near: &mut [Node]) -> Option<(SocketAddr, Option<Distance>)> {
    let mut answered = 0;
    for node in near {
        if !node.asked {
            node.asked = true;
            return Some((node.addr, Some(node.distance)));
        }
        answered += usize::from(node.answered);
        if answered >= AT_ONCE {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};

    use dm_net::{BandwidthPacer, SecureHttpTransport, TransportConfig};
    use dm_platform::NetworkBindingPolicy;
    use tokio::net::UdpSocket;

    use super::super::engine::TorrentNetworkPolicy;
    use super::super::wire::Dialer;
    use super::*;

    const HASH: [u8; 20] = [0x55; 20];

    fn shared() -> Arc<Shared> {
        let transport = SecureHttpTransport::new(TransportConfig::default()).expect("transport");
        let network = TorrentNetworkPolicy {
            allow_lan_peers: true,
            ..TorrentNetworkPolicy::default()
        };
        let binding = NetworkBindingPolicy::default();
        let timeout = Duration::from_secs(2);
        let dialer = Dialer::new(&transport, &network, &binding, None, timeout).expect("dialer");
        Arc::new(Shared {
            info_hash: HASH,
            peer_id: [1; 20],
            dialer,
            pacer: Arc::new(BandwidthPacer::default()),
            pex: true,
            files: None,
            offered: Mutex::new(Vec::new()),
            allowance: 0,
            uploaded: AtomicU64::new(0),
            downloaded: AtomicU64::new(0),
            left: AtomicU64::new(1),
            wants_peers: AtomicBool::new(true),
        })
    }

    async fn socket() -> (UdpSocket, SocketAddr) {
        let socket = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
        let addr = socket.local_addr().expect("address");
        (socket, addr)
    }

    fn port(addr: SocketAddr) -> [u8; 2] {
        addr.port().to_be_bytes()
    }

    /// A node as it stands in an answer. `near` is how many bits it shares with the hash.
    fn compact(near: u8, addr: SocketAddr) -> Vec<u8> {
        let mut id = HASH;
        id[usize::from(near / 8)] ^= 0x80 >> (near % 8);
        [&id[..], &[127, 0, 0, 1], &port(addr)].concat()
    }

    /// Answers every question with `answers`, whose `KEY!` stands for the key of the question.
    fn answer_with(socket: UdpSocket, answers: Vec<Vec<u8>>) -> Arc<AtomicUsize> {
        let count = Arc::new(AtomicUsize::new(0));
        let asked = Arc::clone(&count);
        tokio::spawn(async move {
            let mut packet = [0; 1024];
            while let Ok((len, from)) = socket.recv_from(&mut packet).await {
                let question = &packet[..len];
                assert!(question.starts_with(b"d1:ad2:id20:"));
                let ending = question.windows(12).any(|part| part == b"2:roi1e1:t4:");
                assert!(ending, "it says that it only asks");
                asked.fetch_add(1, Ordering::SeqCst);
                let key = question[len - 11..len - 7].to_vec();
                for answer in &answers {
                    let mut answer = answer.clone();
                    if let Some(at) = answer.windows(4).position(|part| part == b"KEY!") {
                        answer[at..at + 4].copy_from_slice(&key);
                    }
                    let _ = socket.send_to(&answer, from).await;
                }
            }
        });
        count
    }

    fn nodes(list: &[Vec<u8>]) -> Vec<u8> {
        let list = list.concat();
        [
            format!("d1:rd2:id20:aaaaaaaaaaaaaaaaaaaa5:nodes{}:", list.len()).as_bytes(),
            &list,
            b"e1:t4:KEY!1:y1:re",
        ]
        .concat()
    }

    #[tokio::test]
    async fn dht_search_finds_a_peer_past_nodes_that_answer_nonsense() {
        let [first, helpful, mad, silent] = [
            socket().await,
            socket().await,
            socket().await,
            socket().await,
        ];
        let peer: SocketAddr = "127.0.0.1:4711".parse().expect("address");
        let found = [
            b"d1:rd2:id20:aaaaaaaaaaaaaaaaaaaa6:valuesl6:\x7f\0\0\x01".as_slice(),
            &port(peer),
            // A value of another length, port 0, and an address that nobody may call.
            b"3:abc6:\x7f\0\0\x01\0\0",
            b"6:\xff\xff\xff\xff\0\x09ee1:t4:KEY!1:y1:re",
        ]
        .concat();
        let mad_answers = vec![
            Vec::new(),
            b"d1:rd".to_vec(),
            b"i99999999999999999999999999999999e".to_vec(),
            b"d1:rd5:nodes99999999999:e1:t4:KEY!e".to_vec(),
            // The right form with a wrong key.
            found
                .windows(4)
                .position(|part| part == b"KEY!")
                .map_or_else(Vec::new, |at| {
                    let mut wrong = found.clone();
                    wrong[at..at + 4].copy_from_slice(b"\0\0\0\0");
                    let peer_at = wrong.windows(2).position(|part| part == port(peer));
                    let peer_at = peer_at.expect("port");
                    wrong[peer_at..peer_at + 2].copy_from_slice(&[9, 9]);
                    wrong
                }),
            vec![b'l'; 2000],
            // The right key, but nodes that end in the middle.
            nodes(&[compact(30, silent.1), vec![1, 2, 3]]),
        ];
        let list = [
            compact(9, helpful.1),
            compact(20, mad.1),
            compact(3, silent.1),
        ];
        let start = vec!["nonsense".to_owned(), first.1.to_string()];
        let first = answer_with(first.0, vec![nodes(&list)]);
        let helpful_asked = answer_with(helpful.0, vec![found]);
        let mad_asked = answer_with(mad.0, mad_answers);

        let (tell, mut heard) = mpsc::channel(32);
        let mut search = Search::new(shared(), start);
        assert_eq!(search.search(&tell).await.expect("search"), 3);
        let Some(Found::Peers(peers, false)) = heard.recv().await else {
            panic!("a peer was named");
        };
        assert_eq!(peers, [peer]);
        assert!(heard.try_recv().is_err());
        let asked = [first, helpful_asked, mad_asked].map(|asked| asked.load(Ordering::SeqCst));
        assert_eq!(asked, [1, 1, 1]);
        // The next search starts with the best of this one.
        assert_eq!(search.close, [mad.1, helpful.1]);
    }

    #[tokio::test]
    async fn dht_search_ends_although_each_node_names_a_closer_one() {
        let mut sockets = Vec::new();
        for _ in 0..150 {
            sockets.push(socket().await);
        }
        let addrs: Vec<_> = sockets.iter().map(|(_, addr)| *addr).collect();
        let mut counts = Vec::new();
        for (at, (socket, _)) in sockets.into_iter().enumerate() {
            let next = (at + 1..=at + 2).filter_map(|next| {
                let near = u8::try_from(next % 150).ok()?;
                addrs.get(next % 150).map(|addr| compact(near, *addr))
            });
            counts.push(answer_with(socket, vec![nodes(&next.collect::<Vec<_>>())]));
        }
        let (tell, _heard) = mpsc::channel(32);
        let mut search = Search::new(shared(), vec![addrs[0].to_string()]);
        let answered = search.search(&tell).await.expect("search");
        assert!((AT_ONCE..=MAX_QUESTIONS).contains(&answered), "{answered}");
        let most = counts
            .iter()
            .map(|count| count.load(Ordering::SeqCst))
            .max();
        assert_eq!(most, Some(1), "nobody is asked twice");
        assert_eq!(search.close.len(), 2 * AT_ONCE);
    }

    #[test]
    fn dht_search_stops_when_the_closest_have_answered() {
        let node = |at: u8| Node {
            distance: [at; 20],
            addr: SocketAddr::from(([127, 0, 0, 1], u16::from(at) + 1)),
            asked: at < 9,
            answered: at < 7,
        };
        let mut near: Vec<Node> = (0..20).map(node).collect();
        // Two did not answer, so the next one is asked.
        assert_eq!(
            closest_unasked(&mut near).and_then(|(_, distance)| distance),
            Some([9; 20])
        );
        near[9].answered = true;
        assert!(closest_unasked(&mut near).is_none());
    }
}
