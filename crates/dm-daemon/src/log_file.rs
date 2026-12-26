//! The log as files, so that a user can send it with a report: one of at most [`MAX_BYTES`] and
//! two older ones.
//!
//! Many messages quote an address, also those of libraries. So every line is cleaned here, where
//! no message can go past it: an address loses its login and everything after the path.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The newest file. The older ones have `.1` and `.2` at the end.
pub const NAME: &str = "downdeck.log";
const MAX_BYTES: u64 = 2 * 1024 * 1024;
const OLDER: u32 = 2;

/// Writes nothing when the folder cannot be used: a log must never stop the daemon.
#[derive(Clone)]
pub struct LogFile(Arc<Mutex<Inner>>);

struct Inner {
    path: PathBuf,
    max: u64,
    open: Option<(File, u64)>,
}

impl LogFile {
    #[must_use]
    pub fn in_folder(dir: &Path) -> Self {
        Self::with_limit(dir, MAX_BYTES)
    }

    fn with_limit(dir: &Path, max: u64) -> Self {
        let _ = std::fs::create_dir_all(dir);
        let mut inner = Inner {
            path: dir.join(NAME),
            max,
            open: None,
        };
        inner.reopen();
        Self(Arc::new(Mutex::new(inner)))
    }
}

impl Inner {
    fn reopen(&mut self) {
        let file = File::options().create(true).append(true).open(&self.path);
        self.open = file.ok().map(|file| {
            let len = file.metadata().map_or(0, |meta| meta.len());
            (file, len)
        });
    }

    fn older(&self, number: u32) -> PathBuf {
        self.path.with_extension(format!("log.{number}"))
    }

    fn write(&mut self, line: &str) {
        let len = line.len() as u64;
        if self
            .open
            .as_ref()
            .is_some_and(|(_, size)| size + len > self.max)
        {
            self.open = None;
            for number in (1..OLDER).rev() {
                let _ = std::fs::rename(self.older(number), self.older(number + 1));
            }
            let _ = std::fs::rename(&self.path, self.older(1));
            self.reopen();
        }
        if let Some((file, size)) = &mut self.open
            && file.write_all(line.as_bytes()).is_ok()
        {
            *size += len;
        }
    }
}

impl Write for LogFile {
    /// Gets one whole message at a time.
    fn write(&mut self, message: &[u8]) -> io::Result<usize> {
        let line = cleaned(&String::from_utf8_lossy(message));
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(&line);
        Ok(message.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Takes the login, the query and the fragment out of each address in the text.
fn cleaned(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://").or_else(|| rest.find("magnet:")) {
        let start = at + if rest[at..].starts_with("://") { 3 } else { 7 };
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '\\'))
            .unwrap_or(rest.len());
        let (address, after) = rest.split_at(end);
        let path = address.split(['?', '#']).next().unwrap_or_default();
        let host = path.find('/').unwrap_or(path.len());
        let login = path[..host].rfind('@').map_or(0, |at| at + 1);
        out.push_str(&path[login..]);
        if path.len() < address.len() {
            out.push_str("?...");
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_have_no_secrets() {
        for (raw, clean) in [
            (
                "failed url=https://user:secret@host:8443/a/file.zip?token=abc#x now",
                "failed url=https://host:8443/a/file.zip?... now",
            ),
            (
                r#"error="GET 'http://h/f?sig=abc': 403" next="ftp://me@h/x""#,
                r#"error="GET 'http://h/f?...': 403" next="ftp://h/x""#,
            ),
            ("magnet:?xt=urn:btih:abc&tr=x ok", "magnet:?... ok"),
            ("https://host?key=abc", "https://host?..."),
            ("https://a/@b/c?d", "https://a/@b/c?..."),
            ("no address, a@b ?c", "no address, a@b ?c"),
        ] {
            assert_eq!(cleaned(raw), clean);
        }
    }

    #[test]
    fn log_files_stay_small() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = LogFile::with_limit(&dir.path().join("logs"), 100);
        for number in 0..40 {
            log.write_all(format!("line {number:02} of the log\n").as_bytes())
                .unwrap();
        }
        let mut names: Vec<_> = std::fs::read_dir(dir.path().join("logs"))
            .unwrap()
            .map(|entry| entry.unwrap())
            .inspect(|entry| assert!(entry.metadata().unwrap().len() <= 100))
            .map(|entry| entry.file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, [NAME, "downdeck.log.1", "downdeck.log.2"]);
        let newest = std::fs::read_to_string(dir.path().join("logs").join(NAME)).unwrap();
        assert!(newest.ends_with("line 39 of the log\n"), "{newest}");
        // Goes on in the same file after a restart.
        drop(log);
        let mut log = LogFile::with_limit(&dir.path().join("logs"), 1000);
        log.write_all(b"again\n").unwrap();
        let after = std::fs::read_to_string(dir.path().join("logs").join(NAME)).unwrap();
        assert_eq!(after, newest + "again\n");
    }
}
