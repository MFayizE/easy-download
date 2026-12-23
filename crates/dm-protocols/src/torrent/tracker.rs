//! HTTP/HTTPS (BEP-3/23 via `dm-net`) and UDP (BEP-15) tracker clients with
//! SSRF protection and peer IP filtering (`T25`).

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use dm_core::error::NetError;
use dm_core::traits::DnsResolver;
use dm_net::SecureHttpTransport;
use dm_net::dns::{SystemDnsResolver, resolve_and_validate};
use dm_net::ssrf::validate_ip;
use dm_protocol::v1::{Http3Mode, ProxySpec};
use librqbit_bencode::{ByteBuf, from_bytes};
use serde::Deserialize;
use tokio::net::UdpSocket;
use tokio_util::sync::CancellationToken;
use url::Url;

/// Hard response cap for HTTP/HTTPS tracker announces (`1 MiB`).
pub const MAX_TRACKER_RESPONSE_BYTES: usize = 1024 * 1024;
/// BEP-15 magic protocol ID.
const BEP15_PROTOCOL_ID: u64 = 0x0417_2710_1980;
const BEP15_ACTION_CONNECT: u32 = 0;
const BEP15_ACTION_ANNOUNCE: u32 = 1;
const UDP_STEP_TIMEOUT: Duration = Duration::from_secs(3);

/// Request parameters for HTTP/HTTPS or UDP tracker announces.
#[derive(Debug, Clone)]
pub struct TrackerAnnounceRequest {
    pub url: String,
    pub info_hash: [u8; 20],
    pub peer_id: [u8; 20],
    pub port: u16,
    pub uploaded: u64,
    pub downloaded: u64,
    pub left: u64,
    pub event: Option<&'static str>,
    pub allow_private_network: bool,
    pub allow_lan_peers: bool,
    pub proxy: Option<ProxySpec>,
    pub http3_mode: Http3Mode,
}

/// Errors returned by HTTP/HTTPS or UDP tracker announces.
#[derive(Debug, thiserror::Error)]
pub enum TrackerError {
    #[error("invalid tracker URL: {0}")]
    InvalidUrl(String),
    #[error("tracker blocked by SSRF policy: {0}")]
    SsrfBlocked(String),
    #[error("tracker failure: {0}")]
    Failure(String),
    #[error("network error: {0}")]
    Net(#[from] NetError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("cancelled")]
    Cancelled,
}

#[derive(Debug, Deserialize)]
struct HttpTrackerResponse<'a> {
    #[serde(borrow, rename = "failure reason", default)]
    failure_reason: Option<ByteBuf<'a>>,
    #[serde(default)]
    interval: Option<u64>,
    #[serde(borrow, default)]
    peers: Option<PeersField<'a>>,
    #[serde(borrow, default)]
    peers6: Option<ByteBuf<'a>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum PeersField<'a> {
    #[serde(borrow)]
    Compact(ByteBuf<'a>),
    #[serde(borrow)]
    DictList(Vec<PeerDict<'a>>),
}

#[derive(Debug, Deserialize)]
struct PeerDict<'a> {
    #[serde(borrow)]
    ip: ByteBuf<'a>,
    port: u16,
}

/// Announces to an `http://` or `https://` tracker strictly through `dm-net`
/// (`SecureHttpTransport::get_bounded`, manual redirects, `<= 1 MiB` response).
pub async fn announce_http_tracker(
    transport: &SecureHttpTransport,
    req: &TrackerAnnounceRequest,
    cancel: CancellationToken,
) -> Result<(Vec<SocketAddr>, Option<u64>), TrackerError> {
    let parsed = Url::parse(&req.url).map_err(|e| TrackerError::InvalidUrl(e.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(TrackerError::InvalidUrl(
            "HTTP tracker requires http:// or https:// scheme".to_owned(),
        ));
    }
    let sep = if parsed.query().is_some() { "&" } else { "?" };
    let event_param = req
        .event
        .map_or_else(String::new, |ev| format!("&event={ev}"));
    let full_url = format!(
        "{}{sep}info_hash={}&peer_id={}&port={}&uploaded={}&downloaded={}&left={}&compact=1{event_param}",
        req.url,
        percent_encode_bytes(&req.info_hash),
        percent_encode_bytes(&req.peer_id),
        req.port,
        req.uploaded,
        req.downloaded,
        req.left,
    );

    let resp = transport
        .get_bounded(
            &full_url,
            BTreeMap::new(),
            None,
            req.proxy.as_ref(),
            req.allow_private_network,
            None,
            MAX_TRACKER_RESPONSE_BYTES,
            cancel,
        )
        .await
        .map_err(|e| match e {
            NetError::SsrfBlocked(msg) => TrackerError::SsrfBlocked(msg),
            NetError::Cancelled => TrackerError::Cancelled,
            other => TrackerError::Net(other),
        })?;

    if !(200..300).contains(&resp.status) {
        return Err(TrackerError::Failure(format!("HTTP {}", resp.status)));
    }

    if !super::numbers::numbers_fit(&resp.body) {
        return Err(TrackerError::Failure(
            "invalid bencode response: a number is too large".to_owned(),
        ));
    }
    let decoded: HttpTrackerResponse<'_> = from_bytes(&resp.body)
        .map_err(|e| TrackerError::Failure(format!("invalid bencode response: {e}")))?;
    if let Some(reason) = decoded.failure_reason {
        return Err(TrackerError::Failure(
            String::from_utf8_lossy(reason.as_ref()).into_owned(),
        ));
    }

    let mut peers = Vec::new();
    if let Some(pf) = decoded.peers {
        match pf {
            PeersField::Compact(buf) => {
                parse_compact_v4(buf.as_ref(), req.allow_lan_peers, &mut peers);
            }
            PeersField::DictList(list) => {
                for pd in list {
                    if let Ok(ip_str) = std::str::from_utf8(pd.ip.as_ref())
                        && let Ok(ip) = ip_str.parse::<IpAddr>()
                        && pd.port > 0
                        && is_peer_ip_allowed(ip, req.allow_lan_peers)
                    {
                        peers.push(SocketAddr::new(ip, pd.port));
                    }
                }
            }
        }
    }
    if let Some(p6) = decoded.peers6 {
        parse_compact_v6(p6.as_ref(), req.allow_lan_peers, &mut peers);
    }

    Ok((peers, decoded.interval))
}

/// Announces to a `udp://` tracker implementing BEP-15 (`connect` -> `announce`),
/// enforcing all-IPs SSRF checks via [`SystemDnsResolver`] before sending any UDP packet.
pub async fn announce_udp_tracker(
    req: &TrackerAnnounceRequest,
    cancel: CancellationToken,
) -> Result<(Vec<SocketAddr>, Option<u64>), TrackerError> {
    let resolver = SystemDnsResolver::default();
    announce_udp_tracker_with_resolver(&resolver, req, cancel).await
}

/// Announces to a `udp://` tracker using a caller-provided [`DnsResolver`]
/// (e.g. the daemon's `SwitchableDnsResolver` with DoH + all-IPs SSRF parity).
pub async fn announce_udp_tracker_with_resolver(
    resolver: &dyn DnsResolver,
    req: &TrackerAnnounceRequest,
    cancel: CancellationToken,
) -> Result<(Vec<SocketAddr>, Option<u64>), TrackerError> {
    let parsed = Url::parse(&req.url).map_err(|e| TrackerError::InvalidUrl(e.to_string()))?;
    if parsed.scheme() != "udp" {
        return Err(TrackerError::InvalidUrl(
            "UDP tracker requires udp:// scheme".to_owned(),
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| TrackerError::InvalidUrl("missing UDP tracker host".to_owned()))?;
    let port = parsed
        .port()
        .ok_or_else(|| TrackerError::InvalidUrl("missing UDP tracker port".to_owned()))?;

    let addrs = resolve_and_validate(resolver, host, port, req.allow_private_network)
        .await
        .map_err(|e| match e {
            NetError::SsrfBlocked(msg) => TrackerError::SsrfBlocked(msg),
            other => TrackerError::Failure(format!("DNS resolve failed: {other}")),
        })?;
    // Try every SSRF-validated address in order; the first successful announce wins.
    let mut last_err = TrackerError::Failure("no validated tracker address".to_owned());
    for target in addrs {
        if cancel.is_cancelled() {
            return Err(TrackerError::Cancelled);
        }
        match announce_udp_to_target(target, req, &cancel).await {
            Ok(done) => return Ok(done),
            Err(TrackerError::Cancelled) => return Err(TrackerError::Cancelled),
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

/// One BEP-15 `connect` + `announce` exchange with an already SSRF-validated `target`.
async fn announce_udp_to_target(
    target: SocketAddr,
    req: &TrackerAnnounceRequest,
    cancel: &CancellationToken,
) -> Result<(Vec<SocketAddr>, Option<u64>), TrackerError> {
    let bind_addr: SocketAddr = if target.is_ipv4() {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))
    } else {
        SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
    };
    let sock = UdpSocket::bind(bind_addr).await?;
    sock.connect(target).await?;

    let tx_connect = random_u32();
    let mut connect_pkt = [0u8; 16];
    connect_pkt[0..8].copy_from_slice(&BEP15_PROTOCOL_ID.to_be_bytes());
    connect_pkt[8..12].copy_from_slice(&BEP15_ACTION_CONNECT.to_be_bytes());
    connect_pkt[12..16].copy_from_slice(&tx_connect.to_be_bytes());

    let mut recv_buf = [0u8; 2048];
    sock.send(&connect_pkt).await?;
    let n = recv_with_cancel_timeout(&sock, &mut recv_buf, cancel).await?;
    if n < 16 {
        return Err(TrackerError::Failure(
            "short BEP-15 connect reply".to_owned(),
        ));
    }
    let action = read_u32_be(&recv_buf[0..4]);
    let tx_reply = read_u32_be(&recv_buf[4..8]);
    if action != BEP15_ACTION_CONNECT || tx_reply != tx_connect {
        return Err(TrackerError::Failure(
            "BEP-15 connect action/transaction mismatch".to_owned(),
        ));
    }
    let conn_id = read_u64_be(&recv_buf[8..16]);

    let tx_ann = random_u32();
    let event_code: u32 = match req.event {
        Some("completed") => 1,
        Some("started") => 2,
        Some("stopped") => 3,
        _ => 0,
    };
    let mut ann_pkt = [0u8; 98];
    ann_pkt[0..8].copy_from_slice(&conn_id.to_be_bytes());
    ann_pkt[8..12].copy_from_slice(&BEP15_ACTION_ANNOUNCE.to_be_bytes());
    ann_pkt[12..16].copy_from_slice(&tx_ann.to_be_bytes());
    ann_pkt[16..36].copy_from_slice(&req.info_hash);
    ann_pkt[36..56].copy_from_slice(&req.peer_id);
    ann_pkt[56..64].copy_from_slice(&req.downloaded.to_be_bytes());
    ann_pkt[64..72].copy_from_slice(&req.left.to_be_bytes());
    ann_pkt[72..80].copy_from_slice(&req.uploaded.to_be_bytes());
    ann_pkt[80..84].copy_from_slice(&event_code.to_be_bytes());
    ann_pkt[84..88].copy_from_slice(&0u32.to_be_bytes()); // IP default
    ann_pkt[88..92].copy_from_slice(&random_u32().to_be_bytes()); // key
    ann_pkt[92..96].copy_from_slice(&(-1i32).to_be_bytes()); // num_want
    ann_pkt[96..98].copy_from_slice(&req.port.to_be_bytes());

    sock.send(&ann_pkt).await?;
    let m = recv_with_cancel_timeout(&sock, &mut recv_buf, cancel).await?;
    if m < 20 {
        return Err(TrackerError::Failure(
            "short BEP-15 announce reply".to_owned(),
        ));
    }
    let ann_action = read_u32_be(&recv_buf[0..4]);
    let ann_tx = read_u32_be(&recv_buf[4..8]);
    if ann_action != BEP15_ACTION_ANNOUNCE || ann_tx != tx_ann {
        return Err(TrackerError::Failure(
            "BEP-15 announce action/transaction mismatch".to_owned(),
        ));
    }
    let interval = u64::from(read_u32_be(&recv_buf[8..12]));
    let mut peers = Vec::new();
    if target.is_ipv4() {
        parse_compact_v4(&recv_buf[20..m], req.allow_lan_peers, &mut peers);
    } else {
        parse_compact_v6(&recv_buf[20..m], req.allow_lan_peers, &mut peers);
    }
    Ok((peers, Some(interval)))
}

async fn recv_with_cancel_timeout(
    sock: &UdpSocket,
    buf: &mut [u8],
    cancel: &CancellationToken,
) -> Result<usize, TrackerError> {
    tokio::select! {
        () = cancel.cancelled() => Err(TrackerError::Cancelled),
        res = tokio::time::timeout(UDP_STEP_TIMEOUT, sock.recv(buf)) => {
            res.map_err(|_| TrackerError::Failure("UDP tracker timeout".to_owned()))?
                .map_err(TrackerError::Io)
        }
    }
}

/// Returns `true` if a peer IP is permitted under `allow_lan_peers`.
pub fn is_peer_ip_allowed(ip: IpAddr, allow_lan_peers: bool) -> bool {
    validate_ip(ip, allow_lan_peers).is_ok()
}

fn parse_compact_v4(data: &[u8], allow_lan_peers: bool, out: &mut Vec<SocketAddr>) {
    let (chunks, _) = data.as_chunks::<6>();
    for chunk in chunks {
        let ip = IpAddr::V4(Ipv4Addr::new(chunk[0], chunk[1], chunk[2], chunk[3]));
        let port = u16::from_be_bytes([chunk[4], chunk[5]]);
        if port > 0 && is_peer_ip_allowed(ip, allow_lan_peers) {
            out.push(SocketAddr::new(ip, port));
        }
    }
}

fn parse_compact_v6(data: &[u8], allow_lan_peers: bool, out: &mut Vec<SocketAddr>) {
    let (chunks, _) = data.as_chunks::<18>();
    for chunk in chunks {
        let mut octets = [0u8; 16];
        octets.copy_from_slice(&chunk[0..16]);
        let ip = IpAddr::V6(Ipv6Addr::from(octets));
        let port = u16::from_be_bytes([chunk[16], chunk[17]]);
        if port > 0 && is_peer_ip_allowed(ip, allow_lan_peers) {
            out.push(SocketAddr::new(ip, port));
        }
    }
}

fn percent_encode_bytes(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 3);
    for &b in bytes {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn random_u32() -> u32 {
    let mut b = [0u8; 4];
    let _ = aws_lc_rs::rand::fill(&mut b);
    u32::from_ne_bytes(b)
}

fn read_u32_be(s: &[u8]) -> u32 {
    let mut b = [0u8; 4];
    b.copy_from_slice(s);
    u32::from_be_bytes(b)
}

fn read_u64_be(s: &[u8]) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(s);
    u64::from_be_bytes(b)
}
