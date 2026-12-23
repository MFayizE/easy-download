//! Reads the one program out of a release `.zip`, or refuses the archive.

use std::io::{Cursor, Read as _, Write};

use super::SidecarError;

/// Largest program accepted from an archive, whatever size the archive declares.
pub const MAX_PROGRAM_BYTES: u64 = 160 * 1024 * 1024;

const FILE_TYPE: u32 = 0o170_000;
const REGULAR_FILE: u32 = 0o100_000;

fn refuse(reason: &str) -> SidecarError {
    SidecarError::Archive(reason.to_owned())
}

/// Copies the program `expected` to `out`. The archive must hold that one regular file and nothing
/// else; the exact name also rules out folders, `..` and drive prefixes.
pub(super) fn unpack_single_file(
    archive: &[u8],
    expected: &str,
    cap: u64,
    out: &mut impl Write,
) -> Result<u64, SidecarError> {
    let mut zip = zip::ZipArchive::new(Cursor::new(archive))
        .map_err(|e| SidecarError::Archive(e.to_string()))?;
    // `len` counts names, so a name used twice needs its own check.
    if zip.has_duplicate_names() {
        return Err(refuse("a member name is used twice"));
    }
    if zip.len() != 1 {
        return Err(refuse("expected exactly one member"));
    }
    let member = zip
        .by_index(0)
        .map_err(|e| SidecarError::Archive(e.to_string()))?;
    if member.name_raw() != expected.as_bytes() {
        return Err(refuse("unexpected member name"));
    }
    let kind = member.unix_mode().unwrap_or(REGULAR_FILE) & FILE_TYPE;
    if !member.is_file() || (kind != 0 && kind != REGULAR_FILE) {
        return Err(refuse("the member is not a regular file"));
    }
    let written = std::io::copy(&mut member.take(cap + 1), out)?;
    if written > cap {
        return Err(refuse("the program is larger than allowed"));
    }
    Ok(written)
}

#[cfg(test)]
mod tests {

    use zip::write::SimpleFileOptions;

    use super::*;

    fn archive(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in members {
            zip.start_file(*name, SimpleFileOptions::default().unix_permissions(0o755))
                .expect("member");
            zip.write_all(data).expect("data");
        }
        zip.finish().expect("zip").into_inner()
    }

    fn unpack(archive: &[u8], cap: u64) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        unpack_single_file(archive, "deno", cap, &mut out)
            .map(|_| out)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn the_one_expected_file_is_unpacked() {
        assert_eq!(
            unpack(&archive(&[("deno", b"program")]), 7),
            Ok(b"program".to_vec())
        );
    }

    #[test]
    fn anything_else_is_refused() {
        let refused = |archive: &[u8], why: &str| {
            let error = unpack(archive, 1000).expect_err(why);
            assert!(error.contains(why), "{error}");
        };
        refused(
            &archive(&[("deno", b"a"), ("readme", b"b")]),
            "exactly one member",
        );
        refused(&archive(&[]), "exactly one member");
        for name in [
            "../deno", "bin/deno", "deno.exe", "/deno", "C:\\deno", "deno/",
        ] {
            refused(&archive(&[(name, b"")]), "unexpected member name");
        }
        refused(b"not a zip", "");

        // The writer refuses a repeated name, so the second one is renamed afterwards.
        let mut twice = archive(&[("deno", b"good"), ("den0", b"evil")]);
        let places: Vec<usize> = (0..twice.len() - 4)
            .filter(|&i| &twice[i..i + 4] == b"den0")
            .collect();
        assert_eq!(places.len(), 2);
        for at in places {
            twice[at..at + 4].copy_from_slice(b"deno");
        }
        refused(&twice, "used twice");

        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.add_symlink("deno", "/bin/sh", SimpleFileOptions::default())
            .expect("link");
        refused(
            &zip.finish().expect("zip").into_inner(),
            "not a regular file",
        );
    }

    #[test]
    fn the_size_limit_does_not_trust_the_declared_size() {
        let mut lying = archive(&[("deno", &[7u8; 5000])]);
        // Uncompressed size in the central directory: 24 bytes after its signature.
        let at = lying
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .expect("central directory");
        lying[at + 24..at + 28].copy_from_slice(&10u32.to_le_bytes());
        assert!(unpack(&lying, 100).is_err());
        assert!(unpack(&archive(&[("deno", &[7u8; 101])]), 100).is_err());
        assert!(unpack(&archive(&[("deno", &[7u8; 100])]), 100).is_ok());
    }
}
