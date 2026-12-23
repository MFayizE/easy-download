//! Free-space check before extraction.
//!
//! The sizes in an archive are only claims. They can stop an extraction early, and they never
//! replace the limits on the bytes that are really written.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::archive::{ArchiveError, ArchiveFormat, ExtractRequest, inspect_multivolume};

const MIN_MARGIN: u64 = 64 * 1024 * 1024;
/// Blocks read from RAR headers before the size counts as undeclared.
const MAX_RAR_BLOCKS: usize = 200_000;

/// Refuses the extraction when the declared size and the margin do not fit on the destination
/// volume. Creates nothing. An unreadable archive passes: the extractor reports what is wrong.
pub(crate) fn check_free_space(
    req: &ExtractRequest,
    format: ArchiveFormat,
) -> Result<(), ArchiveError> {
    let Some(declared) = declared_total(req, format)? else {
        return Ok(());
    };
    let margin = (declared / 20).max(MIN_MARGIN);
    let needed = declared.checked_add(margin).ok_or_else(overflow)?;
    let available = match req.available_bytes_override_for_test {
        Some(bytes) => bytes,
        None => match existing_ancestor(&req.dest_dir).map(dm_platform::probe_volume) {
            Some(Ok(volume)) => volume.available_bytes,
            // The volume does not say: the write itself will.
            _ => return Ok(()),
        },
    };
    if needed > available {
        return Err(ArchiveError::InsufficientDiskSpace { needed, available });
    }
    Ok(())
}

fn existing_ancestor(dir: &Path) -> Option<&Path> {
    dir.ancestors().find(|d| d.is_dir())
}

fn overflow() -> ArchiveError {
    ArchiveError::Corrupt("the declared sizes are too large".to_owned())
}

fn add(total: u64, size: u64) -> Result<u64, ArchiveError> {
    total.checked_add(size).ok_or_else(overflow)
}

/// The size the archive claims for all of its files, or `None` when the format has no such claim.
pub fn declared_total(
    req: &ExtractRequest,
    format: ArchiveFormat,
) -> Result<Option<u64>, ArchiveError> {
    let path = &req.archive_path;
    let parts = inspect_multivolume(path)
        .map(|set| set.parts)
        .filter(|parts| !parts.is_empty())
        .unwrap_or_else(|| vec![path.clone()]);
    match format {
        ArchiveFormat::Zip => zip_total(path),
        ArchiveFormat::SevenZ => sevenz_total(&parts, req.password.as_deref()),
        ArchiveFormat::Rar => rar_total(&parts),
        // The members of a plain tar cannot be larger than the file.
        ArchiveFormat::Tar => Ok(Some(std::fs::metadata(path)?.len())),
        ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarZst
        | ArchiveFormat::TarXz => Ok(None),
    }
}

fn zip_total(path: &Path) -> Result<Option<u64>, ArchiveError> {
    let Ok(mut archive) = zip::ZipArchive::new(BufReader::new(File::open(path)?)) else {
        return Ok(None);
    };
    let mut total = 0;
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(index) else {
            return Ok(None);
        };
        total = add(total, entry.size())?;
    }
    Ok(Some(total))
}

fn sevenz_total(parts: &[PathBuf], password: Option<&str>) -> Result<Option<u64>, ArchiveError> {
    let source = super::multivolume::ChainedVolumeReader::open(parts)?;
    let password = password.map_or_else(sevenz_rust2::Password::empty, Into::into);
    let Ok(reader) = sevenz_rust2::ArchiveReader::new(source, password) else {
        return Ok(None);
    };
    let mut total = 0;
    for file in &reader.archive().files {
        total = add(total, file.size())?;
    }
    Ok(Some(total))
}

/// Sums the unpacked sizes in RAR 4 and RAR 5 headers. Encrypted headers and anything unexpected
/// count as undeclared.
fn rar_total(parts: &[PathBuf]) -> Result<Option<u64>, ArchiveError> {
    let mut total = 0;
    let mut blocks = 0;
    for part in parts {
        let len = std::fs::metadata(part)?.len();
        let mut reader = BufReader::new(File::open(part)?);
        let mut signature = [0u8; 7];
        if reader.read_exact(&mut signature).is_err() {
            return Ok(None);
        }
        let read_block = match &signature {
            b"Rar!\x1a\x07\x00" => rar4_block,
            b"Rar!\x1a\x07\x01" if byte(&mut reader) == Some(0) => rar5_block,
            _ => return Ok(None),
        };
        // Older archives have no end block.
        while reader.stream_position()? < len {
            blocks += 1;
            let block = read_block(&mut reader).filter(|_| blocks <= MAX_RAR_BLOCKS);
            match block {
                Some(RarBlock { end: true, .. }) => break,
                Some(block) => {
                    total = add(total, block.unpacked)?;
                    if reader.seek(SeekFrom::Start(block.next)).is_err() {
                        return Ok(None);
                    }
                }
                None => return Ok(None),
            }
        }
    }
    Ok(Some(total))
}

struct RarBlock {
    /// Unpacked size of the file that starts here; zero for other blocks and for the rest of a
    /// file from an earlier volume.
    unpacked: u64,
    /// Offset of the next block, always after this one.
    next: u64,
    end: bool,
}

type RarReader = BufReader<File>;

fn byte(reader: &mut RarReader) -> Option<u8> {
    let mut b = [0u8; 1];
    reader.read_exact(&mut b).ok()?;
    Some(b[0])
}

fn u16_le(reader: &mut RarReader) -> Option<u16> {
    let mut b = [0u8; 2];
    reader.read_exact(&mut b).ok()?;
    Some(u16::from_le_bytes(b))
}

fn u32_le(reader: &mut RarReader) -> Option<u32> {
    let mut b = [0u8; 4];
    reader.read_exact(&mut b).ok()?;
    Some(u32::from_le_bytes(b))
}

/// RAR 5 number: seven bits in each byte, lowest first.
fn vint(reader: &mut RarReader) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        let b = byte(reader)?;
        let bits = u64::from(b & 0x7f);
        if shift == 63 && bits > 1 {
            return None;
        }
        value |= bits << shift;
        if b & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn rar4_block(reader: &mut RarReader) -> Option<RarBlock> {
    const MAIN: u8 = 0x73;
    const FILE: u8 = 0x74;
    const SUB: u8 = 0x7a;
    const END: u8 = 0x7b;
    let start = reader.stream_position().ok()?;
    let _crc = u16_le(reader)?;
    let kind = byte(reader)?;
    let flags = u16_le(reader)?;
    let head = u64::from(u16_le(reader)?);
    if head < 7 || (kind == MAIN && flags & 0x0080 != 0) {
        return None;
    }
    let mut unpacked = 0;
    let mut data = 0;
    if kind == FILE || kind == SUB {
        data = u64::from(u32_le(reader)?);
        unpacked = u64::from(u32_le(reader)?);
        if flags & 0x0100 != 0 {
            reader.seek_relative(17).ok()?;
            data |= u64::from(u32_le(reader)?) << 32;
            unpacked |= u64::from(u32_le(reader)?) << 32;
        }
        // Counted in the volume where the file starts.
        if kind == SUB || flags & 0x0001 != 0 {
            unpacked = 0;
        }
    } else if flags & 0x8000 != 0 {
        data = u64::from(u32_le(reader)?);
    }
    Some(RarBlock {
        unpacked,
        next: start.checked_add(head)?.checked_add(data)?,
        end: kind == END,
    })
}

fn rar5_block(reader: &mut RarReader) -> Option<RarBlock> {
    const FILE: u64 = 2;
    const ENCRYPTION: u64 = 4;
    const END: u64 = 5;
    let _crc = u32_le(reader)?;
    let head = vint(reader)?;
    let body = reader.stream_position().ok()?;
    let kind = vint(reader)?;
    let flags = vint(reader)?;
    if head == 0 || kind == ENCRYPTION {
        return None;
    }
    if flags & 0x0001 != 0 {
        vint(reader)?;
    }
    let data = if flags & 0x0002 != 0 {
        vint(reader)?
    } else {
        0
    };
    let mut unpacked = 0;
    // Counted in the volume where the file starts.
    if kind == FILE && flags & 0x0008 == 0 {
        let file_flags = vint(reader)?;
        unpacked = vint(reader)?;
        if file_flags & 0x0008 != 0 {
            return None;
        }
    }
    Some(RarBlock {
        unpacked,
        next: body.checked_add(head)?.checked_add(data)?,
        end: kind == END,
    })
}
