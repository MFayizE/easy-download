use std::fmt::Write as _;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use dm_core::error::{CoreError, StorageError};
use dm_core::traits::{BoxFuture, IntegrityVerifier};
use dm_protocol::v1::{ChecksumAlgo, ChecksumSpec};
use md5::Md5;
use sha2::{Digest as _, Sha256, Sha512};

const STREAM_BUF_SIZE: usize = 256 * 1024;

/// Encodes raw digest bytes as lowercase hexadecimal (`digest 0.11` outputs do
/// not implement `LowerHex`).
pub fn encode_hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Synchronously streams `path` in `256 KiB` chunks and returns the lowercase
/// hex digest for `algo`.
///
/// For completed multi-segment downloads, prefer zero-reread BLAKE3 folding via
/// [`crate::merkle::fold_chaining_values`]; invoke linear disk reads ONLY when
/// `SHA-256`, `SHA-512`, `MD5`, or explicit `ezdl verify` re-check is requested.
pub fn compute_file_digest_sync(path: &Path, algo: ChecksumAlgo) -> Result<String, StorageError> {
    let mut file = File::open(path).map_err(|e| StorageError::Io(e.to_string()))?;
    let mut buf = vec![0u8; STREAM_BUF_SIZE];

    match algo {
        ChecksumAlgo::Blake3 => {
            let mut hasher = blake3::Hasher::new();
            loop {
                let n = file
                    .read(&mut buf)
                    .map_err(|e| StorageError::Io(e.to_string()))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            Ok(hasher.finalize().to_hex().to_string())
        }
        ChecksumAlgo::Sha256 => {
            let mut hasher = Sha256::new();
            loop {
                let n = file
                    .read(&mut buf)
                    .map_err(|e| StorageError::Io(e.to_string()))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            let digest = hasher.finalize();
            Ok(encode_hex_lower(&digest))
        }
        ChecksumAlgo::Sha512 => {
            let mut hasher = Sha512::new();
            loop {
                let n = file
                    .read(&mut buf)
                    .map_err(|e| StorageError::Io(e.to_string()))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            let digest = hasher.finalize();
            Ok(encode_hex_lower(&digest))
        }
        ChecksumAlgo::Md5 => {
            let mut hasher = Md5::new();
            loop {
                let n = file
                    .read(&mut buf)
                    .map_err(|e| StorageError::Io(e.to_string()))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            let digest = hasher.finalize();
            Ok(encode_hex_lower(&digest))
        }
    }
}

/// Verifies `path` against `expected`, returning the computed lowercase hex
/// digest or [`CoreError::ChecksumMismatch`].
pub fn verify_file_checksum_sync(
    path: &Path,
    expected: &ChecksumSpec,
    precomputed_blake3: Option<&str>,
) -> Result<String, CoreError> {
    let computed = if expected.algo == ChecksumAlgo::Blake3
        && let Some(b3) = precomputed_blake3
    {
        b3.to_ascii_lowercase()
    } else {
        compute_file_digest_sync(path, expected.algo)?
    };

    if computed.eq_ignore_ascii_case(expected.hex.trim()) {
        Ok(computed)
    } else {
        Err(CoreError::ChecksumMismatch {
            expected: expected.hex.trim().to_ascii_lowercase(),
            computed,
        })
    }
}

/// Async [`IntegrityVerifier`] backed by `tokio::task::spawn_blocking`.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalIntegrityVerifier;

impl IntegrityVerifier for LocalIntegrityVerifier {
    fn compute_digest<'a>(
        &'a self,
        path: &'a Path,
        algo: ChecksumAlgo,
    ) -> BoxFuture<'a, Result<String, StorageError>> {
        let owned = path.to_path_buf();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || compute_file_digest_sync(&owned, algo))
                .await
                .map_err(|e| StorageError::Io(format!("integrity task panicked: {e}")))?
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn sha256_sha512_md5_and_blake3_verify_match_and_mismatch() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("hello.bin");
        fs::write(&path, b"hello easy-download").expect("write");

        let sha256 = compute_file_digest_sync(&path, ChecksumAlgo::Sha256).expect("sha256");
        let sha512 = compute_file_digest_sync(&path, ChecksumAlgo::Sha512).expect("sha512");
        let md5 = compute_file_digest_sync(&path, ChecksumAlgo::Md5).expect("md5");
        let b3 = compute_file_digest_sync(&path, ChecksumAlgo::Blake3).expect("blake3");

        assert_eq!(sha256.len(), 64);
        assert_eq!(sha512.len(), 128);
        assert_eq!(md5.len(), 32);
        assert_eq!(b3, blake3::hash(b"hello easy-download").to_hex().as_str());

        assert!(
            verify_file_checksum_sync(
                &path,
                &ChecksumSpec {
                    algo: ChecksumAlgo::Sha256,
                    hex: sha256.to_ascii_uppercase(),
                },
                None,
            )
            .is_ok()
        );

        let mismatch = verify_file_checksum_sync(
            &path,
            &ChecksumSpec {
                algo: ChecksumAlgo::Md5,
                hex: "00000000000000000000000000000000".to_owned(),
            },
            None,
        );
        assert!(matches!(mismatch, Err(CoreError::ChecksumMismatch { .. })));
    }
}
