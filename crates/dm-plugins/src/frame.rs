//! Length-prefixed framing v1 shared by the daemon-side supervisor and `downdeck-plugin-host`.
//!
//! Wire format: a 4-byte **little-endian `u32`** payload length followed by that many bytes of
//! UTF-8 JSON. The length is validated against [`MAX_FRAME`] **before** any payload buffer is
//! allocated, so a hostile peer can never make the reader allocate more than [`MAX_FRAME`].

use std::io::{self, Read, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Hard cap on one frame's payload (`1 MiB`), inbound and outbound.
pub const MAX_FRAME: usize = 1024 * 1024;

/// Framing / decoding failure. Messages are fixed strings; they never echo peer data.
#[derive(Debug)]
pub enum FrameError {
    /// Clean end of stream before the first length byte.
    Eof,
    /// Zero-length frame.
    Empty,
    /// Declared length exceeds [`MAX_FRAME`] (payload was NOT read or allocated).
    TooLarge(u32),
    /// Stream ended inside the header or payload.
    Truncated,
    /// Payload is not valid UTF-8 JSON of the expected shape (includes duplicate keys,
    /// unknown fields and wrong types).
    Malformed,
    /// Underlying I/O failure.
    Io(io::Error),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Eof => "end of stream",
            Self::Empty => "empty frame",
            Self::TooLarge(_) => "frame too large",
            Self::Truncated => "truncated frame",
            Self::Malformed => "malformed frame",
            Self::Io(_) => "frame i/o error",
        })
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            Self::Truncated
        } else {
            Self::Io(e)
        }
    }
}

/// Validates a decoded length prefix; returns the payload size.
pub fn check_len(len: u32) -> Result<usize, FrameError> {
    if len == 0 {
        return Err(FrameError::Empty);
    }
    let n = usize::try_from(len).map_err(|_| FrameError::TooLarge(len))?;
    if n > MAX_FRAME {
        return Err(FrameError::TooLarge(len));
    }
    Ok(n)
}

/// Reads one frame payload. The length is checked before the payload buffer grows, and the buffer
/// grows only as bytes actually arrive (a lying header cannot pre-allocate).
pub fn read_frame<R: Read>(r: &mut R) -> Result<Vec<u8>, FrameError> {
    let mut hdr = [0u8; 4];
    let mut got = 0usize;
    while got < hdr.len() {
        match r.read(&mut hdr[got..]) {
            Ok(0) if got == 0 => return Err(FrameError::Eof),
            Ok(0) => return Err(FrameError::Truncated),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    let n = check_len(u32::from_le_bytes(hdr))?;
    let mut payload = Vec::with_capacity(n.min(16 * 1024));
    let mut limited = r.take(n as u64);
    limited.read_to_end(&mut payload)?;
    if payload.len() != n {
        return Err(FrameError::Truncated);
    }
    Ok(payload)
}

/// Serialises `msg` and writes it as one frame (rejects outbound payloads over [`MAX_FRAME`]).
pub fn write_msg<W: Write, T: Serialize>(w: &mut W, msg: &T) -> Result<(), FrameError> {
    let bytes = serde_json::to_vec(msg).map_err(|_| FrameError::Malformed)?;
    write_frame(w, &bytes)
}

/// Writes one raw frame.
pub fn write_frame<W: Write>(w: &mut W, payload: &[u8]) -> Result<(), FrameError> {
    if payload.is_empty() {
        return Err(FrameError::Empty);
    }
    if payload.len() > MAX_FRAME {
        return Err(FrameError::TooLarge(
            u32::try_from(payload.len()).unwrap_or(u32::MAX),
        ));
    }
    let len = u32::try_from(payload.len()).map_err(|_| FrameError::TooLarge(u32::MAX))?;
    let mut buf = Vec::with_capacity(4 + payload.len());
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(payload);
    w.write_all(&buf)?;
    w.flush()?;
    Ok(())
}

/// Reads and strictly decodes one frame.
pub fn read_msg<R: Read, T: DeserializeOwned>(r: &mut R) -> Result<T, FrameError> {
    decode(&read_frame(r)?)
}

/// Strict JSON decode: UTF-8 only; the typed targets use `deny_unknown_fields`, and serde rejects
/// duplicate struct fields and multi-key externally tagged enums.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, FrameError> {
    let text = std::str::from_utf8(bytes).map_err(|_| FrameError::Malformed)?;
    serde_json::from_str(text).map_err(|_| FrameError::Malformed)
}

#[cfg(feature = "supervisor")]
pub mod r#async {
    //! Tokio variants of the sync framing helpers (supervisor side only).
    use serde::Serialize;
    use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

    use super::{FrameError, MAX_FRAME, check_len};

    /// Async [`super::read_frame`].
    pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Vec<u8>, FrameError> {
        let mut hdr = [0u8; 4];
        match r.read_exact(&mut hdr[..1]).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Err(FrameError::Eof),
            Err(e) => return Err(e.into()),
        }
        r.read_exact(&mut hdr[1..]).await?;
        let n = check_len(u32::from_le_bytes(hdr))?;
        let mut payload = Vec::with_capacity(n.min(16 * 1024));
        let mut limited = r.take(n as u64);
        limited.read_to_end(&mut payload).await?;
        if payload.len() != n {
            return Err(FrameError::Truncated);
        }
        Ok(payload)
    }

    /// Async [`super::write_msg`].
    pub async fn write_msg<W: AsyncWrite + Unpin, T: Serialize>(
        w: &mut W,
        msg: &T,
    ) -> Result<(), FrameError> {
        let bytes = serde_json::to_vec(msg).map_err(|_| FrameError::Malformed)?;
        if bytes.is_empty() || bytes.len() > MAX_FRAME {
            return Err(FrameError::TooLarge(
                u32::try_from(bytes.len()).unwrap_or(u32::MAX),
            ));
        }
        let len = u32::try_from(bytes.len()).map_err(|_| FrameError::TooLarge(u32::MAX))?;
        let mut buf = Vec::with_capacity(4 + bytes.len());
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(&bytes);
        w.write_all(&buf).await?;
        w.flush().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrip() {
        let mut buf = Vec::new();
        write_frame(&mut buf, br#"{"a":1}"#).unwrap_or_else(|_| unreachable!());
        let got = read_frame(&mut Cursor::new(buf));
        assert_eq!(got.ok().as_deref(), Some(&br#"{"a":1}"#[..]));
    }

    #[test]
    fn oversize_header_rejected_without_reading_payload() {
        let mut data = Vec::new();
        data.extend_from_slice(&u32::try_from(MAX_FRAME + 1).unwrap_or(0).to_le_bytes());
        // No payload follows: a reader that tried to read it would report Truncated instead.
        assert!(matches!(
            read_frame(&mut Cursor::new(data)),
            Err(FrameError::TooLarge(_))
        ));
        let huge = u32::MAX.to_le_bytes().to_vec();
        assert!(matches!(
            read_frame(&mut Cursor::new(huge)),
            Err(FrameError::TooLarge(_))
        ));
    }

    #[test]
    fn empty_and_truncated_rejected() {
        assert!(matches!(
            read_frame(&mut Cursor::new(0u32.to_le_bytes().to_vec())),
            Err(FrameError::Empty)
        ));
        assert!(matches!(
            read_frame(&mut Cursor::new(Vec::new())),
            Err(FrameError::Eof)
        ));
        assert!(matches!(
            read_frame(&mut Cursor::new(vec![1, 0])),
            Err(FrameError::Truncated)
        ));
        let mut short = 10u32.to_le_bytes().to_vec();
        short.extend_from_slice(b"abc");
        assert!(matches!(
            read_frame(&mut Cursor::new(short)),
            Err(FrameError::Truncated)
        ));
    }

    #[test]
    fn outbound_cap_enforced() {
        let mut sink = Vec::new();
        assert!(matches!(
            write_frame(&mut sink, &vec![b'x'; MAX_FRAME + 1]),
            Err(FrameError::TooLarge(_))
        ));
        assert_eq!(sink.len(), 0);
    }

    #[test]
    fn non_utf8_and_garbage_are_malformed() {
        #[derive(serde::Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        struct M {
            _a: u32,
        }
        assert!(matches!(
            decode::<M>(&[0xff, 0xfe]),
            Err(FrameError::Malformed)
        ));
        assert!(matches!(
            decode::<M>(b"{not json"),
            Err(FrameError::Malformed)
        ));
        assert!(matches!(
            decode::<M>(br#"{"_a":1,"_a":2}"#),
            Err(FrameError::Malformed)
        ));
        assert!(matches!(
            decode::<M>(br#"{"_a":1,"x":2}"#),
            Err(FrameError::Malformed)
        ));
    }
}
