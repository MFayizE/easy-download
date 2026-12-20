//! M3.1 session loop (stub). Handles framed `hello` and answers every other *valid* request with
//! `daemon_offline`, because M3.1 contains **no daemon IPC** (`session.rs` arrives in M3.2). It
//! still exercises the whole decode/validate/sanitize path so the contract is testable now.

use tokio::io::{AsyncRead, AsyncWrite};

use crate::frame::{self, FrameError};
use crate::protocol::{
    DaemonInfo, DaemonState, ErrorCode, ErrorFrame, HelloOk, NATIVE_PROTOCOL_VERSION, Request,
    parse_request, to_frame_bytes,
};

/// Host crate version reported in `hello`.
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");

/// How a session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEnd {
    /// The browser closed the pipe cleanly.
    Eof,
    /// Framing was lost (oversize/empty/invalid UTF-8/truncated/stalled/I/O); the host must exit non-zero.
    Fatal(FrameError),
}

async fn send<W: AsyncWrite + Unpin, T: serde::Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), FrameError> {
    let bytes = to_frame_bytes(value).map_err(|_| FrameError::InvalidJson)?;
    frame::write_frame(writer, &bytes).await
}

/// Runs the session until EOF or a fatal framing error.
pub async fn serve<R, W>(reader: &mut R, writer: &mut W, stall: std::time::Duration) -> SessionEnd
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    loop {
        let bytes = match frame::read_frame_with(reader, frame::MAX_IN, stall).await {
            Ok(None) => return SessionEnd::Eof,
            Ok(Some(bytes)) => bytes,
            Err(err) => {
                // Framing is unrecoverable: report once, then end the session.
                let _ = send(writer, &ErrorFrame::new(None, ErrorCode::from_frame(&err))).await;
                return SessionEnd::Fatal(err);
            }
        };
        let reply = match parse_request(&bytes) {
            Err(err) => send(writer, &ErrorFrame::new(err.rid, err.code)).await,
            Ok(request) => respond(writer, &request).await,
        };
        if let Err(err) = reply {
            return SessionEnd::Fatal(err);
        }
    }
}

async fn respond<W: AsyncWrite + Unpin>(
    writer: &mut W,
    request: &Request,
) -> Result<(), FrameError> {
    match request {
        Request::Hello { rid, .. } => {
            let ok = HelloOk {
                v: NATIVE_PROTOCOL_VERSION,
                rid: *rid,
                ok: true,
                host_version: HOST_VERSION,
                native_protocol_version: NATIVE_PROTOCOL_VERSION,
                api_version: dm_protocol::API_VERSION,
                // M3.1: no daemon IPC yet — always offline.
                daemon: DaemonInfo {
                    state: DaemonState::Offline,
                    version: None,
                    portable: None,
                },
            };
            send(writer, &ok).await
        }
        Request::Enqueue { rid, items, .. } => {
            // Exercise full item validation so input errors are reported precisely even now.
            for item in items {
                if let Err(code) = item.validate() {
                    return send(writer, &ErrorFrame::new(Some(*rid), code)).await;
                }
            }
            send(
                writer,
                &ErrorFrame::new(Some(*rid), ErrorCode::DaemonOffline),
            )
            .await
        }
        other => {
            send(
                writer,
                &ErrorFrame::new(Some(other.rid()), ErrorCode::DaemonOffline),
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::time::Duration;

    use super::*;

    fn frames(payloads: &[&str]) -> Vec<u8> {
        let mut v = Vec::new();
        for p in payloads {
            v.extend_from_slice(&u32::try_from(p.len()).unwrap().to_le_bytes());
            v.extend_from_slice(p.as_bytes());
        }
        v
    }

    async fn run(input: Vec<u8>) -> (SessionEnd, Vec<serde_json::Value>) {
        let mut reader = Cursor::new(input);
        let mut out: Vec<u8> = Vec::new();
        let end = serve(&mut reader, &mut out, Duration::from_millis(200)).await;
        let mut replies = Vec::new();
        let mut c = Cursor::new(out);
        while let Some(f) = frame::read_frame(&mut c).await.unwrap() {
            replies.push(serde_json::from_slice(&f).unwrap());
        }
        (end, replies)
    }

    const HELLO: &str =
        r#"{"v":1,"rid":1,"op":"hello","client":{"kind":"firefox","ext_version":"0.1.0"}}"#;

    #[tokio::test]
    async fn hello_reports_offline_daemon_and_versions() {
        let (end, replies) = run(frames(&[HELLO])).await;
        assert_eq!(end, SessionEnd::Eof);
        let r = &replies[0];
        assert_eq!(r["ok"], true);
        assert_eq!(r["rid"], 1);
        assert_eq!(r["native_protocol_version"], 1);
        assert_eq!(r["api_version"], 1);
        assert_eq!(r["daemon"]["state"], "offline");
        assert!(r["daemon"].get("portable").is_none());
    }

    #[tokio::test]
    async fn request_errors_do_not_end_the_session() {
        let dup = r#"{"v":1,"rid":2,"op":"status","op":"start_daemon"}"#;
        let ver = r#"{"v":2,"rid":3,"op":"status"}"#;
        let bad = r#"{"v":1,"rid":4,"op":"enqueue","source":"intercept","items":[{"url":"file:///etc/passwd","consent":{"cookies":false,"authorization":false}}]}"#;
        let status = r#"{"v":1,"rid":5,"op":"status"}"#;
        let (end, replies) = run(frames(&[dup, ver, bad, status, HELLO])).await;
        assert_eq!(end, SessionEnd::Eof);
        let codes: Vec<_> = replies
            .iter()
            .map(|r| r["error"]["code"].as_str().unwrap_or("ok").to_owned())
            .collect();
        assert_eq!(
            codes,
            [
                "invalid_request",
                "unsupported_version",
                "unsupported_scheme",
                "daemon_offline",
                "ok"
            ]
        );
        assert_eq!(replies[0]["rid"], 2);
        assert_eq!(replies[1]["error"]["supported"][0], 1);
    }

    #[tokio::test]
    async fn oversize_prefix_is_fatal_with_one_error_frame() {
        let input = u32::MAX.to_le_bytes().to_vec();
        let (end, replies) = run(input).await;
        assert_eq!(end, SessionEnd::Fatal(FrameError::TooLarge));
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["error"]["code"], "frame_too_large");
    }

    #[tokio::test]
    async fn empty_and_non_utf8_frames_are_fatal() {
        let (end, replies) = run(vec![0, 0, 0, 0]).await;
        assert_eq!(end, SessionEnd::Fatal(FrameError::Empty));
        assert_eq!(replies[0]["error"]["code"], "empty_frame");
        let mut bad = vec![2, 0, 0, 0];
        bad.extend_from_slice(&[0xff, 0xfe]);
        let (end, _) = run(bad).await;
        assert_eq!(end, SessionEnd::Fatal(FrameError::NotUtf8));
    }

    #[tokio::test]
    async fn errors_never_echo_input() {
        let secret = "SUPER-SECRET-TOKEN-123";
        let evil = format!(
            r#"{{"v":1,"rid":9,"op":"enqueue","source":"intercept","items":[{{"url":"https://a.test/{secret}\r\n","consent":{{"cookies":false,"authorization":false}}}}]}}"#
        );
        let (_, replies) = run(frames(&[&evil])).await;
        let text = serde_json::to_string(&replies).unwrap();
        assert!(!text.contains(secret), "{text}");
    }
}
