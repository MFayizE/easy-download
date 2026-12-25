//! Bounded Watch Folder scanner (Phase 9, Milestone 9.4).
//!
//! Scans an opt-in watch directory for trigger files (`.txt` URL lists, `.torrent`, `.meta4`,
//! `.metalink`), extracts validated items within strict size/count bounds, and archives each
//! processed trigger file into `<watch_dir>/processed/` so it is never re-imported.

use std::fs;
use std::path::{Path, PathBuf};

use url::Url;

/// Maximum `.txt` URL list file size (`64 KiB`).
pub const MAX_URL_LIST_BYTES: u64 = 64 * 1024;
/// Maximum HTTP(S) URLs imported from a single `.txt` file.
pub const MAX_URLS_PER_LIST: usize = 100;
/// Maximum `.torrent` file size (`4 MiB`).
pub const MAX_TORRENT_BYTES: u64 = 4 * 1024 * 1024;
/// Maximum `.meta4` / `.metalink` file size (`2 MiB`).
pub const MAX_METALINK_BYTES: u64 = 2 * 1024 * 1024;

/// A validated download trigger discovered in the watch folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchItem {
    /// One or more validated `http`/`https` URLs from a `.txt` list.
    Urls { source: PathBuf, urls: Vec<String> },
    /// Raw bytes of a `.torrent` file.
    Torrent { source: PathBuf, bytes: Vec<u8> },
    /// Raw bytes of a `.meta4` or `.metalink` file.
    Metalink { source: PathBuf, bytes: Vec<u8> },
}

/// Scans `watch_dir` (non-recursively, ignoring symlinks and subdirectories) and returns
/// validated [`WatchItem`] entries ready to enqueue.
pub fn scan_watch_dir(watch_dir: &Path) -> std::io::Result<Vec<WatchItem>> {
    let mut items = Vec::new();
    let entries = fs::read_dir(watch_dir)?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();

        match ext.as_str() {
            "txt" if meta.len() > 0 && meta.len() <= MAX_URL_LIST_BYTES => {
                if let Ok(text) = fs::read_to_string(&path) {
                    let urls = parse_watch_url_list(&text);
                    if !urls.is_empty() {
                        items.push(WatchItem::Urls { source: path, urls });
                    }
                }
            }
            "torrent" if meta.len() > 0 && meta.len() <= MAX_TORRENT_BYTES => {
                if let Ok(bytes) = fs::read(&path) {
                    items.push(WatchItem::Torrent {
                        source: path,
                        bytes,
                    });
                }
            }
            "meta4" | "metalink" if meta.len() > 0 && meta.len() <= MAX_METALINK_BYTES => {
                if let Ok(bytes) = fs::read(&path) {
                    items.push(WatchItem::Metalink {
                        source: path,
                        bytes,
                    });
                }
            }
            _ => {}
        }
    }
    Ok(items)
}

/// Parses a `.txt` URL list: skips blank lines and `#` comments, keeps only valid `http(s)` URLs,
/// deduplicates, and caps at [`MAX_URLS_PER_LIST`].
pub fn parse_watch_url_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in raw.lines() {
        if out.len() >= MAX_URLS_PER_LIST {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Ok(parsed) = Url::parse(trimmed)
            && matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some()
        {
            let href = parsed.to_string();
            if !out.contains(&href) {
                out.push(href);
            }
        }
    }
    out
}

/// Moves a processed trigger file into `<watch_dir>/processed/` without overwriting existing files.
pub fn archive_processed_file(watch_dir: &Path, source: &Path) -> std::io::Result<PathBuf> {
    let processed_dir = watch_dir.join("processed");
    fs::create_dir_all(&processed_dir)?;
    let file_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("imported");
    let mut target = processed_dir.join(file_name);
    let mut idx = 1u32;
    while target.exists() && idx <= 999 {
        let stem = source
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("imported");
        let ext = source
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        target = processed_dir.join(format!("{stem} ({idx}){ext}"));
        idx += 1;
    }
    fs::rename(source, &target)?;
    Ok(target)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn scans_txt_torrent_and_metalink_and_archives_without_clobbering() {
        let dir = tempfile::tempdir().unwrap();
        let txt = dir.path().join("batch.txt");
        fs::write(
            &txt,
            "# comment\nhttps://example.com/a.zip\nfile:///etc/passwd\nhttps://example.com/a.zip\nhttp://example.com/b.iso\n",
        )
        .unwrap();
        let tor = dir.path().join("ubuntu.torrent");
        fs::write(&tor, b"d8:announce1:xe").unwrap();
        let meta = dir.path().join("release.meta4");
        fs::write(&meta, b"<metalink/>").unwrap();
        let ignored = dir.path().join("notes.md");
        fs::write(&ignored, b"ignore me").unwrap();

        let items = scan_watch_dir(dir.path()).unwrap();
        assert_eq!(items.len(), 3);
        let urls = items.iter().find_map(|i| match i {
            WatchItem::Urls { urls, .. } => Some(urls.clone()),
            _ => None,
        });
        assert_eq!(
            urls.unwrap(),
            vec!["https://example.com/a.zip", "http://example.com/b.iso"]
        );

        let moved1 = archive_processed_file(dir.path(), &txt).unwrap();
        assert!(moved1.is_file());
        assert!(!txt.exists());

        // Second file with the same name gets a non-clobbering `(1)` suffix.
        fs::write(&txt, "https://example.com/c.zip\n").unwrap();
        let moved2 = archive_processed_file(dir.path(), &txt).unwrap();
        assert!(moved2.is_file());
        assert_ne!(moved1, moved2);
    }
}
