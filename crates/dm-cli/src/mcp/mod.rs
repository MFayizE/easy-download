//! `downdeck mcp`: a Model Context Protocol server on standard input and output (`ADR-037`, `T49`).
//!
//! It lets an AI assistant inspect downloads and, only with `--allow-write`, add, pause or resume
//! them. Text that comes from web pages reaches the assistant, so the limits that matter are
//! enforced here, whatever the assistant asks for: a fixed tool list, closed arguments, a call
//! limit, and cleaned output. It opens no listener and talks only to the local daemon.
//!
//! * [`protocol`]: JSON-RPC messages and both protocol generations.
//! * [`tools`]: the tool list and what each tool does.
//! * [`output`]: what may leave in a result.

use std::future::Future;
use std::io::{self, BufRead, Write as _};
use std::time::Duration;

use dm_ipc::IpcClient;
use dm_protocol::allowed_hosts::normalize_allowed_hosts;
use tokio::sync::{mpsc, watch};

pub mod output;
pub mod protocol;
pub mod tools;

pub use protocol::Server;

/// Longest input line, without its line break.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
/// How long the answers to what was already read may take once standard input has closed.
const EXIT_GRACE: Duration = Duration::from_millis(700);
/// Lines read ahead of the one being answered.
const READ_AHEAD: usize = 16;

/// What the user allowed on the command line. A client cannot change it.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub allow_write: bool,
    /// The only hosts `add_download` may contact; `None` allows every public host.
    pub allowed_hosts: Option<Vec<String>>,
}

impl Options {
    /// Checks the values of `--allow-host` by the rules the daemon applies.
    pub fn new(allow_write: bool, hosts: &[String]) -> Result<Self, String> {
        let allowed_hosts = if hosts.is_empty() {
            None
        } else {
            Some(normalize_allowed_hosts(hosts).map_err(|e| format!("invalid --allow-host: {e}"))?)
        };
        Ok(Self {
            allow_write,
            allowed_hosts,
        })
    }
}

/// One line of input.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(Vec<u8>),
    /// Longer than [`MAX_LINE_BYTES`]; its content was dropped.
    TooLong,
}

/// Reads the next line. It never keeps more than [`MAX_LINE_BYTES`] and skips the rest of a longer
/// line, so that the line after it is read normally. `None` at the end of the input.
pub fn read_line(input: &mut impl BufRead) -> io::Result<Option<Line>> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let chunk = match input.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            return Ok(if too_long {
                Some(Line::TooLong)
            } else if line.is_empty() {
                None
            } else {
                Some(Line::Text(line))
            });
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        if too_long || line.len() + part.len() > MAX_LINE_BYTES {
            too_long = true;
            line = Vec::new();
        } else {
            line.extend_from_slice(part);
        }
        let used = end.map_or(chunk.len(), |at| at + 1);
        input.consume(used);
        if end.is_some() {
            return Ok(Some(if too_long {
                Line::TooLong
            } else {
                Line::Text(line)
            }));
        }
    }
}

/// Answers messages until standard input closes. `connect` reaches the local daemon and is called
/// for each tool call, so a daemon that restarts in between does not matter.
pub async fn serve<F, Fut>(options: Options, connect: F)
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<IpcClient, String>>,
{
    let (lines_tx, mut lines) = mpsc::channel(READ_AHEAD);
    let (closed_tx, mut closed) = watch::channel(false);
    // A thread of its own: a blocked read must not delay the exit.
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(Some(line)) = read_line(&mut input) {
            if lines_tx.blocking_send(line).is_err() {
                break;
            }
        }
        let _ = closed_tx.send(true);
    });
    let input_closed = async move {
        let _ = closed.wait_for(|closed| *closed).await;
        tokio::time::sleep(EXIT_GRACE).await;
    };
    let answer = async {
        let mut server = Server::new(options);
        while let Some(line) = lines.recv().await {
            let reply = match line {
                Line::Text(text) => server.handle(&text, &connect).await,
                Line::TooLong => {
                    eprintln!("downdeck mcp: skipped a message longer than 1 MiB");
                    Some(protocol::too_long())
                }
            };
            // Without a reader there is nobody left to answer.
            if let Some(reply) = reply
                && write_message(&reply).is_err()
            {
                break;
            }
        }
    };
    tokio::select! {
        () = answer => {}
        () = input_closed => {}
    }
}

fn write_message(message: &serde_json::Value) -> io::Result<()> {
    // `Value` prints on one line, with line breaks inside strings escaped.
    let mut text = message.to_string();
    text.push('\n');
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(input: &[u8]) -> Vec<Line> {
        let mut reader = io::BufReader::with_capacity(7, input);
        let mut lines = Vec::new();
        while let Some(line) = read_line(&mut reader).unwrap_or_default() {
            lines.push(line);
        }
        lines
    }

    #[test]
    fn lines_are_split_and_the_last_one_needs_no_break() {
        assert_eq!(
            all(b"one\n\nthree"),
            [
                Line::Text(b"one".to_vec()),
                Line::Text(Vec::new()),
                Line::Text(b"three".to_vec())
            ]
        );
        assert_eq!(all(b""), []);
    }

    #[test]
    fn a_line_over_the_limit_is_dropped_and_the_next_one_is_read() {
        let longest = vec![b'a'; MAX_LINE_BYTES];
        let mut input = longest.clone();
        input.extend(b"\n");
        input.extend(vec![b'b'; MAX_LINE_BYTES + 1]);
        input.extend(b"\nnext\n");
        input.extend(vec![b'c'; MAX_LINE_BYTES * 2]);
        assert_eq!(
            all(&input),
            [
                Line::Text(longest),
                Line::TooLong,
                Line::Text(b"next".to_vec()),
                Line::TooLong
            ]
        );
    }

    #[test]
    fn allow_host_takes_exact_host_names_only() {
        assert_eq!(Options::new(true, &[]).map(|o| o.allowed_hosts), Ok(None));
        let one = Options::new(true, &["Example.COM".to_owned()]).map(|o| o.allowed_hosts);
        assert_eq!(one, Ok(Some(vec!["example.com".to_owned()])));
        for bad in ["", "https://example.com", "*.example.com", "a b", "h:443"] {
            assert!(Options::new(true, &[bad.to_owned()]).is_err(), "{bad:?}");
        }
    }
}
