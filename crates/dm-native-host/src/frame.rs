//! Native Messaging framing: 4-byte little-endian `u32` length + UTF-8 JSON.
//!
//! Hard rules (Phase 3 design §3.4):
//! * inbound frames are limited to [`MAX_IN`] (`2 MiB`) and the limit is checked **before any
//!   payload buffer is allocated**;
//! * outbound frames are limited to [`MAX_OUT`] (`512 KiB`, Chrome caps host→browser at 1 MB);
//! * zero-length frames, invalid UTF-8, truncated frames, and a stalled partial frame are errors
//!   that terminate the session;
//! * [`reject_duplicate_keys`] rejects duplicate JSON object keys at any depth **before** typed
//!   decoding (derived structs and tagged enums already reject them, but map-typed fields such as
//!   `headers` and `serde_json::Value` silently keep the last key).

use std::collections::HashSet;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[cfg(target_endian = "big")]
compile_error!(
    "dm-native-host frames use a little-endian u32 length prefix; big-endian targets are unsupported"
);

/// Maximum inbound frame payload (`2 MiB`, equal to the daemon's `MAX_IPC_BODY_BYTES`).
pub const MAX_IN: usize = 2 * 1024 * 1024;
/// Maximum outbound frame payload (`512 KiB`).
pub const MAX_OUT: usize = 512 * 1024;
/// Default deadline for the remainder of a frame once its first byte has been read.
pub const DEFAULT_STALL: Duration = Duration::from_secs(10);
/// Maximum JSON nesting depth accepted by [`reject_duplicate_keys`] (same as `serde_json`).
pub const MAX_JSON_DEPTH: usize = 128;

/// Framing / pre-decode failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("empty frame")]
    Empty,
    #[error("frame too large")]
    TooLarge,
    #[error("outbound frame too large")]
    OutTooLarge,
    #[error("frame is not valid UTF-8")]
    NotUtf8,
    #[error("frame truncated")]
    Truncated,
    #[error("partial frame stalled")]
    Stalled,
    #[error("I/O error")]
    Io(std::io::ErrorKind),
    #[error("duplicate JSON object key")]
    DuplicateKey,
    #[error("invalid JSON structure")]
    InvalidJson,
    #[error("JSON nested too deeply")]
    TooDeep,
    #[error("trailing data after JSON value")]
    TrailingData,
}

impl FrameError {
    /// Whether the session must end after this error (framing is lost) rather than answering
    /// the single request with an error frame and continuing.
    #[must_use]
    pub const fn is_fatal(&self) -> bool {
        matches!(
            self,
            Self::Empty
                | Self::TooLarge
                | Self::OutTooLarge
                | Self::NotUtf8
                | Self::Truncated
                | Self::Stalled
                | Self::Io(_)
        )
    }
}

/// Reads one frame with the default limits. `Ok(None)` is a clean EOF before any byte.
pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Vec<u8>>, FrameError> {
    read_frame_with(reader, MAX_IN, DEFAULT_STALL).await
}

/// Reads one frame with explicit limits (injectable for tests).
///
/// The payload buffer is allocated **only after** the declared length passed the `max_in` check.
/// Waiting for the first byte of a frame has no deadline (an idle browser port is normal); once
/// the first byte arrived the rest of the frame must arrive within `stall`.
pub async fn read_frame_with<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_in: usize,
    stall: Duration,
) -> Result<Option<Vec<u8>>, FrameError> {
    let mut first = [0u8; 1];
    match reader.read(&mut first).await {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(err) => return Err(FrameError::Io(err.kind())),
    }

    let mut prefix = [first[0], 0, 0, 0];
    read_exact_deadline(reader, &mut prefix[1..], stall).await?;
    let declared = u32::from_le_bytes(prefix);
    if declared == 0 {
        return Err(FrameError::Empty);
    }
    let len = usize::try_from(declared).map_err(|_| FrameError::TooLarge)?;
    if len > max_in {
        return Err(FrameError::TooLarge);
    }

    let mut payload = vec![0u8; len];
    read_exact_deadline(reader, &mut payload, stall).await?;
    std::str::from_utf8(&payload).map_err(|_| FrameError::NotUtf8)?;
    Ok(Some(payload))
}

async fn read_exact_deadline<R: AsyncRead + Unpin>(
    reader: &mut R,
    buf: &mut [u8],
    stall: Duration,
) -> Result<(), FrameError> {
    match tokio::time::timeout(stall, reader.read_exact(buf)).await {
        Err(_) => Err(FrameError::Stalled),
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
            Err(FrameError::Truncated)
        }
        Ok(Err(err)) => Err(FrameError::Io(err.kind())),
    }
}

/// Writes one frame (prefix + payload in a single `write_all`, so frames never interleave) and
/// flushes. Payloads over [`MAX_OUT`] are refused.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> Result<(), FrameError> {
    if payload.len() > MAX_OUT {
        return Err(FrameError::OutTooLarge);
    }
    let len = u32::try_from(payload.len()).map_err(|_| FrameError::OutTooLarge)?;
    let mut buf = Vec::with_capacity(4 + payload.len());
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(payload);
    writer
        .write_all(&buf)
        .await
        .map_err(|e| FrameError::Io(e.kind()))?;
    writer.flush().await.map_err(|e| FrameError::Io(e.kind()))
}

/// Rejects duplicate object keys at any depth, trailing data after the top-level value, and
/// nesting deeper than [`MAX_JSON_DEPTH`].
///
/// Keys are compared **after JSON unescaping** (decoded with `serde_json`), so `"op"` and
/// `"\u006fp"` collide. Escaped quotes and backslashes inside both keys and string values are
/// honoured when finding token boundaries. Number/literal validity is not checked here: the
/// typed decode that follows is authoritative for syntax.
pub fn reject_duplicate_keys(bytes: &[u8]) -> Result<(), FrameError> {
    let mut scanner = Scanner { bytes, pos: 0 };
    scanner.value(0)?;
    scanner.skip_ws();
    if scanner.pos == bytes.len() {
        Ok(())
    } else {
        Err(FrameError::TrailingData)
    }
}

struct Scanner<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), FrameError> {
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(FrameError::InvalidJson)
        }
    }

    /// Returns the byte range of a string token (including both quotes) and advances past it.
    fn string_token(&mut self) -> Result<(usize, usize), FrameError> {
        let start = self.pos;
        self.expect(b'"')?;
        loop {
            match self.peek() {
                None => return Err(FrameError::InvalidJson),
                Some(b'\\') => self.pos += 2,
                Some(b'"') => {
                    self.pos += 1;
                    return Ok((start, self.pos));
                }
                Some(_) => self.pos += 1,
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<(), FrameError> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'"') => self.string_token().map(|_| ()),
            Some(b'-' | b'0'..=b'9') => {
                while matches!(
                    self.peek(),
                    Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                ) {
                    self.pos += 1;
                }
                Ok(())
            }
            Some(b't' | b'f' | b'n') => {
                while matches!(self.peek(), Some(b'a'..=b'z')) {
                    self.pos += 1;
                }
                Ok(())
            }
            _ => Err(FrameError::InvalidJson),
        }
    }

    fn object(&mut self, depth: usize) -> Result<(), FrameError> {
        if depth > MAX_JSON_DEPTH {
            return Err(FrameError::TooDeep);
        }
        self.expect(b'{')?;
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(());
        }
        let mut seen: HashSet<String> = HashSet::new();
        loop {
            self.skip_ws();
            let (start, end) = self.string_token()?;
            let key: String = serde_json::from_slice(&self.bytes[start..end])
                .map_err(|_| FrameError::InvalidJson)?;
            if !seen.insert(key) {
                return Err(FrameError::DuplicateKey);
            }
            self.skip_ws();
            self.expect(b':')?;
            self.value(depth)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(FrameError::InvalidJson),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<(), FrameError> {
        if depth > MAX_JSON_DEPTH {
            return Err(FrameError::TooDeep);
        }
        self.expect(b'[')?;
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.value(depth)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(FrameError::InvalidJson),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use proptest::prelude::*;

    use super::*;

    fn framed(payload: &[u8]) -> Vec<u8> {
        let mut v = u32::try_from(payload.len()).unwrap().to_le_bytes().to_vec();
        v.extend_from_slice(payload);
        v
    }

    async fn read(bytes: Vec<u8>) -> Result<Option<Vec<u8>>, FrameError> {
        let mut c = Cursor::new(bytes);
        read_frame(&mut c).await
    }

    #[tokio::test]
    async fn round_trips_and_reports_clean_eof() {
        let mut out = Vec::new();
        write_frame(&mut out, br#"{"v":1}"#).await.unwrap();
        assert_eq!(&out[..4], &7u32.to_le_bytes());
        let mut c = Cursor::new(out);
        assert_eq!(
            read_frame(&mut c).await.unwrap().as_deref(),
            Some(&br#"{"v":1}"#[..])
        );
        assert_eq!(read_frame(&mut c).await.unwrap(), None);
    }

    #[tokio::test]
    async fn length_boundaries_behave_exactly() {
        assert_eq!(read(vec![0, 0, 0, 0]).await, Err(FrameError::Empty));
        // 1 byte payload
        assert_eq!(
            read(framed(b"{")).await.unwrap().as_deref(),
            Some(&b"{"[..])
        );
        // MAX_IN - 1 and MAX_IN are accepted (valid UTF-8 padding).
        for len in [MAX_IN - 1, MAX_IN] {
            let payload = vec![b' '; len];
            assert_eq!(
                read(framed(&payload)).await.unwrap().map(|p| p.len()),
                Some(len)
            );
        }
        // MAX_IN + 1 and u32::MAX are rejected from the prefix alone.
        let over = u32::try_from(MAX_IN + 1).unwrap().to_le_bytes().to_vec();
        assert_eq!(read(over).await, Err(FrameError::TooLarge));
        assert_eq!(
            read(u32::MAX.to_le_bytes().to_vec()).await,
            Err(FrameError::TooLarge)
        );
    }

    #[tokio::test]
    async fn rejects_non_utf8_truncated_and_partial_prefix() {
        assert_eq!(
            read(framed(&[0xff, 0xfe, 0xfd])).await,
            Err(FrameError::NotUtf8)
        );
        let mut short = framed(b"{\"v\":1}");
        short.truncate(short.len() - 2);
        assert_eq!(read(short).await, Err(FrameError::Truncated));
        assert_eq!(read(vec![5, 0]).await, Err(FrameError::Truncated));
    }

    #[tokio::test]
    async fn stalled_partial_frame_times_out_with_injected_deadline() {
        let (mut client, mut server) = tokio::io::duplex(64);
        // Send only the prefix, never the payload, and keep the writer alive.
        client.write_all(&10u32.to_le_bytes()).await.unwrap();
        let result = read_frame_with(&mut server, MAX_IN, Duration::from_millis(50)).await;
        assert_eq!(result, Err(FrameError::Stalled));
        drop(client);
    }

    #[tokio::test]
    async fn idle_wait_for_first_byte_has_no_deadline() {
        let (client, mut server) = tokio::io::duplex(64);
        let task = tokio::spawn(async move {
            read_frame_with(&mut server, MAX_IN, Duration::from_millis(20)).await
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(!task.is_finished(), "idle port must not time out");
        drop(client); // clean EOF
        assert_eq!(task.await.unwrap(), Ok(None));
    }

    #[tokio::test]
    async fn outbound_limit_is_enforced() {
        let mut out = Vec::new();
        assert_eq!(
            write_frame(&mut out, &vec![b'a'; MAX_OUT + 1]).await,
            Err(FrameError::OutTooLarge)
        );
        assert_eq!(out.len(), 0);
        write_frame(&mut out, &vec![b'a'; MAX_OUT]).await.unwrap();
        assert_eq!(out.len(), 4 + MAX_OUT);
    }

    // ---- duplicate keys -------------------------------------------------------------------

    #[test]
    fn architect_example_duplicate_op_is_rejected() {
        assert_eq!(
            reject_duplicate_keys(br#"{"v":1,"op":"status","op":"start_daemon"}"#),
            Err(FrameError::DuplicateKey)
        );
    }

    #[test]
    fn nested_duplicate_in_headers_map_is_rejected() {
        let json = br#"{"v":1,"items":[{"headers":{"Cookie":"a","Cookie":"b"}}]}"#;
        assert_eq!(reject_duplicate_keys(json), Err(FrameError::DuplicateKey));
    }

    #[test]
    fn escaped_key_collides_with_plain_key() {
        assert_eq!(
            reject_duplicate_keys(br#"{"op":"a","\u006fp":"b"}"#),
            Err(FrameError::DuplicateKey)
        );
        assert_eq!(
            reject_duplicate_keys(br#"{"o\u0070":"a","op":"b"}"#),
            Err(FrameError::DuplicateKey)
        );
    }

    #[test]
    fn duplicate_inside_array_element_object_is_rejected() {
        assert_eq!(
            reject_duplicate_keys(br#"{"items":[{"a":1},{"b":1,"b":2}]}"#),
            Err(FrameError::DuplicateKey)
        );
    }

    #[test]
    fn same_key_in_different_objects_is_fine() {
        assert_eq!(
            reject_duplicate_keys(br#"{"a":{"x":1},"b":{"x":2},"c":[{"x":3},{"x":4}]}"#),
            Ok(())
        );
    }

    #[test]
    fn escapes_inside_values_and_keys_do_not_confuse_token_boundaries() {
        // A value containing escaped quotes and a backslash before the closing quote.
        assert_eq!(reject_duplicate_keys(br#"{"a":"x\"y\\","b":"\\"}"#), Ok(()));
        // A key with an escaped quote is a distinct key from the unescaped one.
        assert_eq!(reject_duplicate_keys(br#"{"a\"b":1,"a":2}"#), Ok(()));
        assert_eq!(
            reject_duplicate_keys(br#"{"a\"b":1,"a\"b":2}"#),
            Err(FrameError::DuplicateKey)
        );
        // Unterminated string.
        assert_eq!(
            reject_duplicate_keys(br#"{"a":"x\"}"#),
            Err(FrameError::InvalidJson)
        );
    }

    #[test]
    fn trailing_data_depth_and_garbage() {
        assert_eq!(
            reject_duplicate_keys(br#"{"a":1} {"b":2}"#),
            Err(FrameError::TrailingData)
        );
        assert_eq!(reject_duplicate_keys(br#"{"a":1}  "#), Ok(()));
        assert_eq!(
            reject_duplicate_keys(b"{\"a\":1}x"),
            Err(FrameError::TrailingData)
        );
        assert_eq!(reject_duplicate_keys(b""), Err(FrameError::InvalidJson));
        assert_eq!(reject_duplicate_keys(b"{"), Err(FrameError::InvalidJson));
        let deep_ok = format!(
            "{}1{}",
            "[".repeat(MAX_JSON_DEPTH),
            "]".repeat(MAX_JSON_DEPTH)
        );
        assert_eq!(reject_duplicate_keys(deep_ok.as_bytes()), Ok(()));
        let deep_bad = format!(
            "{}1{}",
            "[".repeat(MAX_JSON_DEPTH + 1),
            "]".repeat(MAX_JSON_DEPTH + 1)
        );
        assert_eq!(
            reject_duplicate_keys(deep_bad.as_bytes()),
            Err(FrameError::TooDeep)
        );
    }

    proptest! {
        // For random flat objects: the scan agrees with a reference count of duplicate keys and
        // never disagrees with serde_json about what is accepted when there are no duplicates.
        #[test]
        fn scan_matches_reference(keys in proptest::collection::vec("[a-d]{1,2}", 0..8), force_dup in any::<bool>()) {
            let mut keys = keys;
            if force_dup && !keys.is_empty() { let k = keys[0].clone(); keys.push(k); }
            let body = keys.iter().enumerate().map(|(i, k)| format!("\"{k}\":{i}")).collect::<Vec<_>>().join(",");
            let json = format!("{{{body}}}");
            let mut uniq = std::collections::HashSet::new();
            let has_dup = keys.iter().any(|k| !uniq.insert(k.clone()));
            let result = reject_duplicate_keys(json.as_bytes());
            prop_assert_eq!(result.is_err(), has_dup);
            if !has_dup {
                prop_assert!(serde_json::from_str::<std::collections::BTreeMap<String, u32>>(&json).is_ok());
            }
        }

        #[test]
        fn scan_never_panics_on_arbitrary_bytes(data in proptest::collection::vec(any::<u8>(), 0..256)) {
            let _ = reject_duplicate_keys(&data);
        }
    }
}
