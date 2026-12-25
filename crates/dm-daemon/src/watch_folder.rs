//! Bounded Watch Folder scanner (Phase 9, Milestone 9.4).
//!
//! Scans an opt-in watch directory for trigger files (`.txt` URL lists, `.torrent`, `.meta4`,
//! `.metalink`), extracts validated items within strict size/count bounds, and archives each
//! processed trigger file into `<watch_dir>/processed/` so it is never re-imported.

use std::fs::{self, DirEntry, File, Metadata};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use dm_platform::PlatformError;
use url::Url;

/// Maximum `.txt` URL list file size (`64 KiB`).
pub const MAX_URL_LIST_BYTES: u64 = 64 * 1024;
/// Maximum HTTP(S) URLs imported from a single `.txt` file.
pub const MAX_URLS_PER_LIST: usize = 100;
/// Maximum `.torrent` file size (`4 MiB`).
pub const MAX_TORRENT_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum `.meta4` / `.metalink` file size (`2 MiB`).
pub const MAX_METALINK_BYTES: u64 = 2 * 1024 * 1024;
/// Items of one scan, which are all in memory together. The next scan finds the rest, once these
/// are archived.
pub const MAX_ITEMS_PER_SCAN: usize = 32;
/// A file that changed more recently than this may still be written.
pub const SETTLE_TIME: Duration = Duration::from_secs(3);

/// A validated download trigger discovered in the watch folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchItem {
    /// One or more validated `http`/`https` URLs from a `.txt` list.
    Urls { source: PathBuf, list: UrlList },
    /// Raw bytes of a `.torrent` file.
    Torrent { source: PathBuf, bytes: Vec<u8> },
    /// Raw bytes of a `.meta4` or `.metalink` file.
    Metalink { source: PathBuf, bytes: Vec<u8> },
}

/// The links of one `.txt` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UrlList {
    pub urls: Vec<String>,
    /// Those over [`MAX_URLS_PER_LIST`]. The user has to hear of them.
    pub left_out: Vec<String>,
}

/// Scans `watch_dir` (non-recursively, ignoring symlinks and subdirectories) and returns
/// validated [`WatchItem`] entries ready to enqueue, in the order of their names. Files that are
/// still written, or that cannot be read now, are left for the next scan.
pub fn scan_watch_dir(watch_dir: &Path) -> io::Result<Vec<WatchItem>> {
    scan_at(watch_dir, SystemTime::now())
}

fn scan_at(watch_dir: &Path, now: SystemTime) -> io::Result<Vec<WatchItem>> {
    let mut entries: Vec<DirEntry> = fs::read_dir(watch_dir)?.flatten().collect();
    entries.sort_by_key(DirEntry::file_name);
    Ok(entries
        .iter()
        .filter_map(|entry| read_trigger(entry, now))
        .take(MAX_ITEMS_PER_SCAN)
        .collect())
}

fn read_trigger(entry: &DirEntry, now: SystemTime) -> Option<WatchItem> {
    let source = entry.path();
    let ext = source.extension()?.to_str()?.to_ascii_lowercase();
    let max_bytes = match ext.as_str() {
        "txt" => MAX_URL_LIST_BYTES,
        "torrent" => MAX_TORRENT_BYTES,
        "meta4" | "metalink" => MAX_METALINK_BYTES,
        _ => return None,
    };
    // Does not follow a link.
    let meta = entry.metadata().ok()?;
    if !meta.is_file() || !is_settled(&meta, now) {
        return None;
    }
    let bytes = read_whole(&source, max_bytes)?;
    match ext.as_str() {
        "txt" => {
            let list = parse_watch_url_list(&String::from_utf8_lossy(&bytes));
            (!list.urls.is_empty()).then_some(WatchItem::Urls { source, list })
        }
        "torrent" => Some(WatchItem::Torrent { source, bytes }),
        _ => Some(WatchItem::Metalink { source, bytes }),
    }
}

/// Unchanged for [`SETTLE_TIME`]. A time in the future comes from a clock that was wrong.
fn is_settled(meta: &Metadata, now: SystemTime) -> bool {
    [meta.modified(), meta.created()]
        .into_iter()
        .flatten()
        .all(|at| {
            now.duration_since(at)
                .map_or(true, |age| age >= SETTLE_TIME)
        })
}

/// `None` for an empty file, a file over the limit and one that cannot be read. The limit counts
/// while reading, because the file may grow.
fn read_whole(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut file = File::open(path).ok()?.take(max_bytes + 1);
    file.read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() as u64 <= max_bytes).then_some(bytes)
}

/// Parses a `.txt` URL list: skips blank lines and `#` comments, keeps only valid `http(s)` URLs,
/// deduplicates, and caps at [`MAX_URLS_PER_LIST`].
pub fn parse_watch_url_list(raw: &str) -> UrlList {
    let mut list = UrlList::default();
    // Windows editors put a byte order mark first, which would spoil the first link.
    for line in raw.trim_start_matches('\u{feff}').lines().map(str::trim) {
        let Ok(url) = Url::parse(line) else {
            continue;
        };
        let known = |links: &[String]| links.iter().any(|link| link == url.as_str());
        if !matches!(url.scheme(), "http" | "https") || known(&list.urls) || known(&list.left_out) {
            continue;
        }
        if list.urls.len() < MAX_URLS_PER_LIST {
            list.urls.push(url.into());
        } else {
            list.left_out.push(url.into());
        }
    }
    list
}

/// Moves a processed trigger file into `<watch_dir>/processed/`. A file that is there already is
/// never replaced: the new one becomes `name (1).txt`.
pub fn archive_processed_file(watch_dir: &Path, source: &Path) -> io::Result<PathBuf> {
    let processed_dir = watch_dir.join("processed");
    fs::create_dir_all(&processed_dir)?;
    with_free_name(
        &processed_dir,
        source,
        |target| match dm_platform::rename_noreplace(source, target) {
            Ok(()) => Ok(()),
            Err(PlatformError::AlreadyExists) => Err(io::ErrorKind::AlreadyExists.into()),
            Err(PlatformError::Io(error)) => Err(error),
            Err(error) => Err(io::Error::other(error.to_string())),
        },
    )
}

/// Writes what could not be loaded from the file `name` to `<watch_dir>/failed/<name>.txt`. The
/// reasons in `lines` are comments, so the file can go back to the watch folder as it is.
pub fn note_failure(watch_dir: &Path, name: &Path, lines: &[String]) -> io::Result<PathBuf> {
    let failed_dir = watch_dir.join("failed");
    fs::create_dir_all(&failed_dir)?;
    let is_list = name
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
    let mut name = name.as_os_str().to_owned();
    if !is_list {
        name.push(".txt");
    }
    with_free_name(&failed_dir, Path::new(&name), |target| {
        let mut file = File::create_new(target)?;
        for line in lines {
            writeln!(file, "{line}")?;
        }
        Ok(())
    })
}

/// Calls `take` with a name in `dir` that may be free: the one of `source`, and then with numbers.
fn with_free_name(
    dir: &Path,
    source: &Path,
    take: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file"))?;
    let stem = source.file_stem().unwrap_or(name).to_string_lossy();
    let ext = source
        .extension()
        .map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
    let numbered = (1..=999).map(|n| PathBuf::from(format!("{stem} ({n}){ext}")));
    for candidate in std::iter::once(PathBuf::from(name)).chain(numbered) {
        let target = dir.join(candidate);
        match take(&target) {
            Ok(()) => return Ok(target),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many files with this name",
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A moment at which files made just now are no longer new.
    fn later() -> SystemTime {
        SystemTime::now() + SETTLE_TIME + Duration::from_secs(1)
    }

    #[test]
    fn scans_txt_torrent_and_metalink_and_archives_without_clobbering() {
        let dir = tempfile::tempdir().unwrap();
        let txt = dir.path().join("batch.txt");
        fs::write(
            &txt,
            "# comment\nhttps://example.com/a.zip\nfile:///etc/passwd\nhttps://example.com/a.zip\nhttp://example.com/b.iso\n",
        )
        .unwrap();
        let torrent = dir.path().join("ubuntu.torrent");
        fs::write(&torrent, b"d8:announce1:xe").unwrap();
        let metalink = dir.path().join("release.META4");
        fs::write(&metalink, b"<metalink/>").unwrap();
        fs::write(dir.path().join("notes.md"), b"ignore me").unwrap();
        fs::create_dir(dir.path().join("folder.txt")).unwrap();

        let list = UrlList {
            urls: vec![
                "https://example.com/a.zip".to_owned(),
                "http://example.com/b.iso".to_owned(),
            ],
            left_out: Vec::new(),
        };
        assert_eq!(
            scan_at(dir.path(), later()).unwrap(),
            [
                WatchItem::Urls {
                    source: txt.clone(),
                    list
                },
                WatchItem::Metalink {
                    source: metalink,
                    bytes: b"<metalink/>".to_vec()
                },
                WatchItem::Torrent {
                    source: torrent,
                    bytes: b"d8:announce1:xe".to_vec()
                },
            ]
        );

        let first = archive_processed_file(dir.path(), &txt).unwrap();
        assert!(first.is_file() && !txt.exists());
        // A second file with the same name replaces nothing.
        fs::write(&txt, "https://example.com/c.zip\n").unwrap();
        let second = archive_processed_file(dir.path(), &txt).unwrap();
        assert_eq!(second.file_name().unwrap(), "batch (1).txt");
        assert!(fs::read_to_string(first).unwrap().contains("a.zip"));
        assert!(archive_processed_file(dir.path(), &txt).is_err());
    }

    #[test]
    fn what_was_not_loaded_is_written_down() {
        let dir = tempfile::tempdir().unwrap();
        let lines = ["# refused".to_owned(), "https://example.com/a".to_owned()];
        let first = note_failure(dir.path(), Path::new("list.TXT"), &lines).unwrap();
        assert_eq!(first, dir.path().join("failed").join("list.TXT"));
        let text = fs::read_to_string(&first).unwrap();
        assert_eq!(parse_watch_url_list(&text).urls, lines[1..]);
        let second = note_failure(dir.path(), Path::new("a.torrent"), &lines).unwrap();
        assert_eq!(second.file_name().unwrap(), "a.torrent.txt");
        let third = note_failure(dir.path(), Path::new("a.torrent"), &lines).unwrap();
        assert_eq!(third.file_name().unwrap(), "a.torrent (1).txt");
    }

    #[test]
    fn a_file_that_is_still_written_waits() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("half.torrent"), b"d8:anno").unwrap();
        assert_eq!(scan_watch_dir(dir.path()).unwrap(), []);
        assert_eq!(scan_at(dir.path(), later()).unwrap().len(), 1);
        // The clock was set back after the file was written.
        let earlier = SystemTime::now() - Duration::from_secs(3600);
        assert_eq!(scan_at(dir.path(), earlier).unwrap().len(), 1);
    }

    #[test]
    fn size_and_number_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let limit = usize::try_from(MAX_URL_LIST_BYTES).unwrap();
        fs::write(dir.path().join("empty.txt"), b"").unwrap();
        fs::write(dir.path().join("large.txt"), vec![b'a'; limit + 1]).unwrap();
        assert_eq!(scan_at(dir.path(), later()).unwrap(), []);
        for n in 0..=MAX_ITEMS_PER_SCAN {
            fs::write(dir.path().join(format!("{n}.torrent")), b"d").unwrap();
        }
        let found = scan_at(dir.path(), later()).unwrap();
        assert_eq!(found.len(), MAX_ITEMS_PER_SCAN);
    }

    #[test]
    fn a_long_list_says_what_it_left_out_and_a_byte_order_mark_does_no_harm() {
        let lines: Vec<String> = (0..MAX_URLS_PER_LIST + 5)
            .map(|n| format!("https://example.com/{n}"))
            .collect();
        let list = parse_watch_url_list(&format!("\u{feff}{}", lines.join("\r\n")));
        assert_eq!(list.urls, lines[..MAX_URLS_PER_LIST]);
        assert_eq!(list.left_out, lines[MAX_URLS_PER_LIST..]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let secret = tempfile::NamedTempFile::new().unwrap();
        fs::write(secret.path(), "https://example.com/secret").unwrap();
        std::os::unix::fs::symlink(secret.path(), dir.path().join("list.txt")).unwrap();
        assert_eq!(scan_at(dir.path(), later()).unwrap(), []);
    }
}
