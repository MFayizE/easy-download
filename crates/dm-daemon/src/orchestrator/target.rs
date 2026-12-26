//! Which file a download writes to, and whether the server sends a file at all.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use dm_core::error::{DbError, NetError};
use dm_core::sanitize::SafeDestPath;
use dm_core::traits::{ProbeRequest, ProbeResponse};
use dm_db::PartialInUse;
use dm_protocol::ErrorCode;
use dm_protocol::v1::{DownloadState, DownloadSummary, FilePresence};
use tokio_util::sync::CancellationToken;

use super::{DownloadManager, EphemeralJobConfig, filename_from_url};

/// Names with these endings ask for the page itself.
const PAGE_ENDINGS: [&str; 5] = ["html", "htm", "xhtml", "shtml", "mhtml"];
/// How much of an answer is looked at.
const PAGE_HEAD_BYTES: usize = 1024;
/// How long the list waits for a look at the files.
const LOOK_FOR_FILES: Duration = Duration::from_millis(300);

pub(super) const PAGE_INSTEAD_OF_FILE: &str = "This link opens a web page, not a file. The site may want you to sign in first, or the page \
     has its own download button. To save the page itself, give it a name that ends in .html";

/// Two spellings of one path are the same file on Windows and macOS, and a rare false match on
/// Linux only gives a name with a number.
fn same_file(a: &Path, b: &Path) -> bool {
    let parts = |path: &Path| -> Vec<String> {
        path.components()
            .filter(|part| *part != Component::CurDir)
            .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    parts(a) == parts(b)
}

fn in_use(others: &[PartialInUse], target: &SafeDestPath) -> bool {
    let partial = target.partial_path();
    others
        .iter()
        .any(|other| same_file(&other.path, &partial) && (other.active || other.path.exists()))
}

fn asks_for_a_page(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ending| ending.to_str())
        .is_some_and(|ending| PAGE_ENDINGS.iter().any(|p| p.eq_ignore_ascii_case(ending)))
}

fn says_html(content_type: Option<&str>) -> bool {
    let kind = content_type
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    kind.eq_ignore_ascii_case("text/html") || kind.eq_ignore_ascii_case("application/xhtml+xml")
}

/// Tags that a page or a part of a page starts with, mostly those of the MIME Sniffing Standard.
const FIRST_TAGS: [&str; 26] = [
    "html", "head", "title", "meta", "link", "script", "noscript", "style", "body", "iframe",
    "div", "main", "section", "form", "center", "table", "h1", "h2", "h3", "p", "a", "b", "br",
    "span", "font", "img",
];

/// Some servers call every file `text/html`, so the first bytes decide.
fn is_html(body: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&body[..body.len().min(PAGE_HEAD_BYTES)]).to_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with("<!doctype html") || head.starts_with("<!--") {
        return true;
    }
    let first_tag = head
        .strip_prefix('<')
        .and_then(|rest| rest.split_once(|c: char| c.is_whitespace() || c == '>' || c == '/'))
        .map(|(tag, _)| tag);
    first_tag.is_some_and(|tag| FIRST_TAGS.contains(&tag))
        || (head.starts_with("<?xml") && head.contains("<html"))
}

/// Looks whether the files of complete downloads are still there. A drive that sleeps or a network
/// that is gone must not hold the list back, so what is not known in time stays as it was.
pub(super) async fn look_for_files(rows: &mut [DownloadSummary]) {
    let files: Vec<(usize, PathBuf)> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.state == DownloadState::Completed)
        .filter_map(|(i, row)| Some((i, PathBuf::from(row.final_path.as_ref()?))))
        .collect();
    if files.is_empty() {
        return;
    }
    let look = tokio::task::spawn_blocking(move || {
        files
            .into_iter()
            .map(|(i, path)| (i, path.exists()))
            .collect::<Vec<_>>()
    });
    let Ok(Ok(found)) = tokio::time::timeout(LOOK_FOR_FILES, look).await else {
        return;
    };
    for (i, exists) in found {
        let presence = &mut rows[i].file_presence;
        match (*presence, exists) {
            (_, false) => *presence = FilePresence::Missing,
            (FilePresence::Missing, true) => *presence = FilePresence::Present,
            _ => {}
        }
    }
}

impl DownloadManager {
    /// `true` when another unfinished download writes to the partial file of `target`.
    pub(super) async fn is_taken(&self, id: &str, target: &SafeDestPath) -> bool {
        let others = self.others_partials(id).await;
        in_use(&others.unwrap_or_default(), target)
    }

    async fn others_partials(&self, id: &str) -> Result<Vec<PartialInUse>, DbError> {
        let mut others = self.store.partial_files_in_use(id).await?;
        if let Ok(moving) = self.moving_to.lock() {
            others.extend(
                moving
                    .iter()
                    .filter(|(other, _)| *other != id)
                    .map(|(_, path)| PartialInUse {
                        path: path.clone(),
                        active: true,
                    }),
            );
        }
        Ok(others)
    }

    /// `wanted`, with a number when another unfinished download has that name, and with `chosen`,
    /// a place of the user, also when a file has it: the windows then show the name that stays.
    /// Otherwise the end of the download looks for that, because the setting can say "overwrite".
    /// The caller holds `target_lock` until the choice is stored.
    pub(super) async fn free_target(
        &self,
        id: &str,
        wanted: SafeDestPath,
        chosen: bool,
    ) -> Result<SafeDestPath, (ErrorCode, String)> {
        let others = self
            .others_partials(id)
            .await
            .map_err(|e| (e.to_error_code(), e.to_string()))?;
        let taken = in_use(&others, &wanted) || (chosen && wanted.final_path().exists());
        if !taken {
            return Ok(wanted);
        }
        (1..=999)
            .map(|n| wanted.numbered(n))
            .find(|target| !in_use(&others, target) && !target.final_path().exists())
            .ok_or_else(|| {
                (
                    ErrorCode::Conflict,
                    "too many unfinished downloads have this name".to_owned(),
                )
            })
    }

    /// `true` when the server sends a web page although the link or the name asks for a file.
    pub(super) async fn is_page_instead_of_file(
        &self,
        original_url: &str,
        referrer_url: Option<&str>,
        config: &EphemeralJobConfig,
        probe: &ProbeResponse,
        cancel: &CancellationToken,
    ) -> Result<bool, NetError> {
        if !says_html(probe.content_type.as_deref()) || probe.content_disposition.is_some() {
            return Ok(false);
        }
        let wanted = config
            .explicit_filename
            .clone()
            .or_else(|| filename_from_url(original_url));
        if wanted.is_some_and(|name| asks_for_a_page(&name)) {
            return Ok(false);
        }
        let request = ProbeRequest {
            url: original_url.to_owned(),
            referrer_url: referrer_url.map(str::to_owned),
            headers: config.headers.clone(),
            proxy: config.proxy.clone(),
            allow_private_network: config.allow_private_network,
            http3_mode: self.current_settings().http3_mode,
        };
        match self
            .job_transport(config)
            .fetch_refresh_block0(request, cancel.clone())
            .await
        {
            Ok((_, body)) => Ok(is_html(&body)),
            Err(NetError::Cancelled) => Err(NetError::Cancelled),
            // The transfer meets the same problem and reports it.
            Err(_) => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_one_path_are_one_file() {
        let a = Path::new("folder").join("Setup.exe.ddpart");
        assert!(same_file(&a, Path::new("folder/./setup.EXE.ddpart")));
        assert!(!same_file(&a, Path::new("other/Setup.exe.ddpart")));
    }

    #[test]
    fn a_page_is_told_from_a_file_by_its_bytes() {
        assert!(says_html(Some("Text/HTML; charset=utf-8")));
        assert!(!says_html(Some("application/zip")));
        assert!(!says_html(None));
        assert!(is_html(b"\xef\xbb\xbf\r\n <!DOCTYPE html><html>"));
        assert!(is_html(b"<?xml version=\"1.0\"?><html xmlns=\"x\">"));
        assert!(is_html(b"<form>Sign in</form>"));
        assert!(is_html(b"<br/><a href=x>"));
        assert!(!is_html(b"<person>"));
        assert!(!is_html(b"<svg xmlns=\"x\"></svg>"));
        assert!(!is_html(b"PK\x03\x04 <html>"));
        assert!(!is_html(b""));
    }

    #[test]
    fn a_page_can_be_asked_for() {
        for page in ["index.html", "a.HTM"] {
            assert!(asks_for_a_page(page), "{page}");
        }
        for file in ["setup.zip", "watch", "get.php"] {
            assert!(!asks_for_a_page(file), "{file}");
        }
    }
}
