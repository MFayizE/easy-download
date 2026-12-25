//! Extraction into a folder of its own beside the archive, as the user asks for it.

use std::path::{Path, PathBuf};

use super::multivolume::inspect_multivolume;
use super::rar::extract_rar_with_sidecar;
use super::{ArchiveError, ArchiveFormat, ExtractReport, ExtractRequest, extract_archive};
use crate::sidecars::{SidecarKind, SidecarManager};

/// Endings of archives, the longer ones first.
const ENDINGS: [&str; 12] = [
    ".tar.gz", ".tar.bz2", ".tar.zst", ".tar.xz", ".tgz", ".tbz2", ".tzst", ".txz", ".tar", ".zip",
    ".7z", ".rar",
];

/// The name without the ending of an archive and without the number of a part.
#[must_use]
pub fn archive_stem(name: &str) -> &str {
    let name = split_part(name).map_or(name, |(base, _)| base);
    let ending = ENDINGS.iter().find(|ending| {
        let start = name
            .len()
            .checked_sub(ending.len())
            .filter(|start| *start > 0);
        start
            .and_then(|start| name.get(start..))
            .is_some_and(|end| end.eq_ignore_ascii_case(ending))
    });
    ending.map_or(name, |ending| &name[..name.len() - ending.len()])
}

/// `a.7z.002` is part 2 of `a.7z`, and `a.part2.rar` is part 2 of `a`.
#[must_use]
pub fn split_part(name: &str) -> Option<(&str, u32)> {
    let (base, number) = name.rsplit_once('.')?;
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    if number.len() >= 3 && digits(number) && has_ending(base, ".7z") {
        return Some((base, number.parse().ok()?));
    }
    if !number.eq_ignore_ascii_case("rar") {
        return None;
    }
    let (base, part) = base.rsplit_once('.')?;
    let number = part.get(4..)?;
    let is_part = part.get(..4)?.eq_ignore_ascii_case("part") && digits(number);
    (is_part && !base.is_empty()).then_some((base, number.parse().ok()?))
}

fn has_ending(name: &str, ending: &str) -> bool {
    let start = name.len().checked_sub(ending.len());
    start
        .filter(|start| *start > 0)
        .and_then(|start| name.get(start..))
        .is_some_and(|end| end.eq_ignore_ascii_case(ending))
}

/// A folder beside `archive` that does not exist yet.
fn new_folder(archive: &Path) -> PathBuf {
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let stem = archive_stem(&name);
    let names = std::iter::once(stem.to_owned()).chain((1..).map(|n| format!("{stem} ({n})")));
    names
        .map(|name| archive.with_file_name(name))
        .find(|folder| folder.symlink_metadata().is_err())
        .unwrap_or_else(|| archive.with_extension("extracted"))
}

/// Extracts `req.archive_path` into a new folder with its name; `req.dest_dir` is not used. Without
/// a password in `req`, the ones in `saved` are tried when the archive asks for one. Any part stands
/// for the whole set. Returns the folder.
pub fn extract_beside(
    sidecars: &SidecarManager,
    req: ExtractRequest,
    saved: impl FnOnce() -> Vec<String>,
) -> Result<(PathBuf, ExtractReport), ArchiveError> {
    let mut req = req;
    let set = inspect_multivolume(&req.archive_path);
    let parts = set.map(|set| set.parts).unwrap_or_default();
    if let Some(first) = parts.first() {
        req.archive_path.clone_from(first);
    }
    let folder = new_folder(&req.archive_path);
    req.dest_dir.clone_from(&folder);
    let result = match extract_one(sidecars, &req) {
        Err(ArchiveError::InvalidPassword) if req.password.is_none() => saved()
            .into_iter()
            .find_map(|password| {
                req.password = Some(password);
                match extract_one(sidecars, &req) {
                    Err(ArchiveError::InvalidPassword) => None,
                    other => Some(other),
                }
            })
            .unwrap_or(Err(ArchiveError::InvalidPassword)),
        other => other,
    };
    match result {
        Ok(report) => {
            if report.archive_deleted {
                for part in parts.iter().skip(1) {
                    let _ = std::fs::remove_file(part);
                }
            }
            Ok((folder, report))
        }
        Err(error) => {
            // Only when it is empty.
            let _ = std::fs::remove_dir(&folder);
            Err(error)
        }
    }
}

fn extract_one(
    sidecars: &SidecarManager,
    req: &ExtractRequest,
) -> Result<ExtractReport, ArchiveError> {
    if ArchiveFormat::detect(&req.archive_path) != Some(ArchiveFormat::Rar) {
        return extract_archive(req);
    }
    let tool = sidecars
        .verify_before_exec(SidecarKind::Unrar)
        .or_else(|_| sidecars.verify_before_exec(SidecarKind::SevenZip))
        .map_err(|_| ArchiveError::NoRarProgram)?;
    extract_rar_with_sidecar(&tool, req)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn names_of_archives_and_their_parts() {
        for (name, stem) in [
            ("a.b.TAR.gz", "a.b"),
            ("a.zip", "a"),
            ("a.7z.001", "a"),
            ("a.part01.rar", "a"),
            (".zip", ".zip"),
            ("ä.zip", "ä"),
        ] {
            assert_eq!(archive_stem(name), stem, "{name}");
        }
        assert_eq!(split_part("a.7Z.002"), Some(("a.7Z", 2)));
        assert_eq!(split_part("a.b.part12.RAR"), Some(("a.b", 12)));
        for name in ["a.rar", "a.zip.001", "a.7z.01", "part1.rar", "a.party.rar"] {
            assert_eq!(split_part(name), None, "{name}");
        }
    }

    #[test]
    fn a_folder_that_exists_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("photos.zip");
        assert_eq!(new_folder(&archive), dir.path().join("photos"));
        std::fs::create_dir(dir.path().join("photos")).unwrap();
        assert_eq!(new_folder(&archive), dir.path().join("photos (1)"));
    }
}
