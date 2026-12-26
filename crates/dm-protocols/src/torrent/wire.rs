//! One connection to one peer: dialling over the bound network or the proxy, the handshake
//! (BEP 3) and messages with a limit for every length.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use dm_core::error::NetError;
use dm_core::traits::DnsResolver;
use dm_net::SecureHttpTransport;
use dm_net::connector::SecureRawConnector;
use dm_platform::{NetworkBindingPolicy, NetworkInterface};
use librqbit_bencode::{BencodeValue, ByteBufOwned, from_bytes_with_rest};
use librqbit_core::hash_id::Id20;
use librqbit_peer_protocol::Handshake;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpStream, UdpSocket};

use super::engine::TorrentNetworkPolicy;
use super::numbers::numbers_fit;

/// The size of all blocks but the last one of a piece.
pub(super) const BLOCK: u32 = 16 * 1024;
/// The longest message that is read: the bitfield of the largest allowed torrent fits (31 251
/// bytes), and a block with its header.
const MAX_MESSAGE: usize = 32 * 1024;
/// The largest bencoded value that is read: ten thousands of peers in the answer of a tracker.
/// In memory, a hostile one is about thirty times as large.
const MAX_VALUE: usize = 256 * 1024;

pub(super) const CHOKE: u8 = 0;
pub(super) const UNCHOKE: u8 = 1;
pub(super) const INTERESTED: u8 = 2;
pub(super) const NOT_INTERESTED: u8 = 3;
pub(super) const HAVE: u8 = 4;
pub(super) const BITFIELD: u8 = 5;
pub(super) const REQUEST: u8 = 6;
pub(super) const PIECE: u8 = 7;
pub(super) const CANCEL: u8 = 8;
/// BEP 10: the next byte says which extension.
pub(super) const EXTENDED: u8 = 20;

/// Why a connection ended.
#[derive(Debug)]
pub(super) enum End {
    /// The peer broke the rules. It is not used again.
    Broken(&'static str),
    Gone(String),
}

impl End {
    #[allow(clippy::needless_pass_by_value)] // for `map_err`
    pub(super) fn gone(why: impl ToString) -> Self {
        Self::Gone(why.to_string())
    }
}

/// How peers are reached.
pub(super) struct Dialer {
    /// Over the bound network and through the proxy.
    pub(super) connector: SecureRawConnector,
    pub(super) resolver: Arc<dyn DnsResolver>,
    pub(super) nic: Option<NetworkInterface>,
    pub(super) allow_lan: bool,
    pub(super) timeout: Duration,
}

impl Dialer {
    pub(super) fn new(
        transport: &SecureHttpTransport,
        network: &TorrentNetworkPolicy,
        binding: &NetworkBindingPolicy,
        nic: Option<NetworkInterface>,
        timeout: Duration,
    ) -> Result<Self, NetError> {
        let timeout = timeout.max(Duration::from_millis(1));
        let allow_lan = network.allow_lan_peers;
        let proxy = network.proxy.clone();
        Ok(Self {
            connector: transport.connector(proxy, allow_lan, timeout, binding.clone())?,
            resolver: transport.resolver(),
            nic,
            allow_lan,
            timeout,
        })
    }

    /// Opens a connection to `addr`, which passed the address filter already.
    pub(super) async fn dial(&self, addr: SocketAddr) -> Result<TcpStream, NetError> {
        let host = addr.ip().to_string();
        self.connector.dial(&host, addr.port()).await
    }
}

/// A UDP socket on the chosen network interface.
pub(super) async fn bind_udp(
    nic: Option<&NetworkInterface>,
    ipv6: bool,
) -> std::io::Result<UdpSocket> {
    let mut local = if ipv6 {
        SocketAddr::from(([0u16; 8], 0))
    } else {
        SocketAddr::from(([0u8; 4], 0))
    };
    let Some(nic) = nic else {
        return UdpSocket::bind(local).await;
    };
    if let Some(addr) = dm_platform::local_bind_addr(nic, ipv6).map_err(std::io::Error::other)? {
        local = addr;
    }
    let socket = UdpSocket::bind(local).await?;
    #[cfg(windows)]
    let raw = std::os::windows::io::AsRawSocket::as_raw_socket(&socket);
    #[cfg(unix)]
    let raw = std::os::unix::io::AsRawFd::as_raw_fd(&socket);
    dm_platform::bind_raw_socket_to_interface(raw, ipv6, nic).map_err(std::io::Error::other)?;
    Ok(socket)
}

/// Exchanges the handshake. Returns whether the peer knows extended messages (BEP 10).
pub(super) async fn handshake(
    stream: &mut TcpStream,
    info_hash: [u8; 20],
    peer_id: [u8; 20],
) -> Result<bool, End> {
    let mut buf = [0u8; 68];
    let len =
        Handshake::new(Id20::new(info_hash), Id20::new(peer_id)).serialize_unchecked_len(&mut buf);
    stream.write_all(&buf[..len]).await.map_err(End::gone)?;
    stream.read_exact(&mut buf).await.map_err(End::gone)?;
    let (theirs, _) = Handshake::deserialize(&buf).map_err(End::gone)?;
    if theirs.info_hash.0 != info_hash {
        return Err(End::Broken("answered for another torrent"));
    }
    Ok(theirs.supports_extended())
}

/// Reads one message into `message`, without its length. `false` is a keep-alive.
pub(super) async fn read_message<R: AsyncRead + Unpin>(
    from: &mut R,
    message: &mut Vec<u8>,
) -> Result<bool, End> {
    let mut head = [0u8; 4];
    from.read_exact(&mut head).await.map_err(End::gone)?;
    let len = u32::from_be_bytes(head) as usize;
    if len > MAX_MESSAGE {
        return Err(End::Broken("sent a message that is too long"));
    }
    message.clear();
    message.resize(len, 0);
    from.read_exact(message).await.map_err(End::gone)?;
    Ok(len > 0)
}

/// Appends a message: its length, `id`, `numbers` and `rest`.
pub(super) fn put(out: &mut Vec<u8>, id: u8, numbers: &[u32], rest: &[u8]) {
    let len = u32::try_from(1 + numbers.len() * 4 + rest.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.push(id);
    for number in numbers {
        out.extend_from_slice(&number.to_be_bytes());
    }
    out.extend_from_slice(rest);
}

/// The big-endian number at `at`, or 0 behind the end.
pub(super) fn number(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .and_then(|bytes| bytes.try_into().ok())
        .map_or(0, u32::from_be_bytes)
}

/// A bencoded value from outside. One type for all of them, because a reader for every kind of
/// message would be a lot of code. The library stops when it is nested too deeply.
pub(super) type Value = BencodeValue<ByteBufOwned>;

/// The first value of `data`, and what follows it.
pub(super) fn decode(data: &[u8]) -> Option<(Value, &[u8])> {
    if data.len() > MAX_VALUE || !numbers_fit(data) {
        return None;
    }
    from_bytes_with_rest(data).ok()
}

pub(super) fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    match value {
        Value::Dict(dict) => dict.get(name.as_bytes()),
        _ => None,
    }
}

/// The text of a value, or nothing if it is something else.
pub(super) fn bytes(value: Option<&Value>) -> &[u8] {
    match value {
        Some(Value::Bytes(bytes)) => bytes.as_ref(),
        _ => &[],
    }
}

/// A number, if it is one and fits.
pub(super) fn whole_number<T: TryFrom<i64>>(value: Option<&Value>) -> Option<T> {
    match value {
        Some(Value::Integer(number)) => T::try_from(*number).ok(),
        _ => None,
    }
}

/// Whether bit `at` is set. The first piece is the highest bit of the first byte.
pub(super) fn bit(bits: &[u8], at: usize) -> bool {
    bits.get(at / 8)
        .is_some_and(|byte| byte & (0x80 >> (at % 8)) != 0)
}

pub(super) fn set_bit(bits: &mut [u8], at: usize, on: bool) {
    if let Some(byte) = bits.get_mut(at / 8) {
        let mask = 0x80 >> (at % 8);
        if on {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    }
}

/// The bits of `flags`.
pub(super) fn bits_of(flags: &[bool]) -> Vec<u8> {
    let mut bits = vec![0; flags.len().div_ceil(8)];
    for (at, _) in flags.iter().enumerate().filter(|(_, on)| **on) {
        set_bit(&mut bits, at, true);
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_message_has_a_limit_and_a_keep_alive_is_empty() {
        let mut out = Vec::new();
        put(&mut out, REQUEST, &[1, 2, 3], &[]);
        put(&mut out, EXTENDED, &[], b"\x01de");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(u32::MAX).to_be_bytes());
        let mut from = out.as_slice();
        let mut message = Vec::new();
        assert!(
            read_message(&mut from, &mut message)
                .await
                .expect("message")
        );
        assert_eq!((message[0], message.len()), (REQUEST, 13));
        assert_eq!([1, 5, 9].map(|at| number(&message, at)), [1, 2, 3]);
        assert!(
            read_message(&mut from, &mut message)
                .await
                .expect("message")
        );
        assert_eq!(message, b"\x14\x01de");
        assert!(
            !read_message(&mut from, &mut message)
                .await
                .expect("message")
        );
        assert!(matches!(
            read_message(&mut from, &mut message).await,
            Err(End::Broken(_))
        ));
        assert!(matches!(
            read_message(&mut from, &mut message).await,
            Err(End::Gone(_))
        ));
    }

    #[test]
    fn a_value_has_limits_and_a_field_may_be_anything() {
        assert!(decode(&[b'l'; 5000]).is_none(), "nested too deeply");
        let texts = |count: usize| [b"l", &b"0:".repeat(count)[..], b"e"].concat();
        assert!(decode(&texts(9)).is_some());
        assert!(decode(&texts(MAX_VALUE / 2)).is_none(), "too large");

        let (value, rest) = decode(b"d1:ai-1e1:b2:hi1:cd1:di70000eeexyz").expect("value");
        assert_eq!(rest, b"xyz");
        assert_eq!(bytes(field(&value, "b")), b"hi");
        assert_eq!(bytes(field(&value, "a")), b"");
        assert_eq!(whole_number::<u32>(field(&value, "a")), None);
        assert_eq!(whole_number::<u32>(field(&value, "b")), None);
        let inner = field(&value, "c").and_then(|inner| field(inner, "d"));
        assert_eq!(whole_number(inner), Some(70_000u32));
        assert_eq!(whole_number::<u16>(inner), None);
        assert!(inner.and_then(|number| field(number, "x")).is_none());
    }

    #[test]
    fn bits_count_from_the_highest() {
        let mut bits = bits_of(&[true, false, false, false, false, false, false, false, true]);
        assert_eq!(bits, [0x80, 0x80]);
        assert!(bit(&bits, 0) && bit(&bits, 8) && !bit(&bits, 1) && !bit(&bits, 99));
        set_bit(&mut bits, 0, false);
        set_bit(&mut bits, 99, true);
        assert_eq!(bits, [0, 0x80]);
        assert_eq!(number(&bits, 0), 0);
    }
}
