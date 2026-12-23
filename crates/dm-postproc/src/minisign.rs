//! minisign signature checks (`ADR-039`, `T51`), built on the locked `aws-lc-rs` and `blake2`.
//!
//! Only prehashed (`ED`) signatures are accepted, and both the file signature and the global
//! signature over the trusted comment must be valid. The caller supplies the keys: nothing in a
//! signature file is ever trusted as a key.

use std::io::Read;

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use blake2::{Blake2b512, Digest as _};
use dm_protocol::base64::{decode as decode_base64, encode as encode_base64};

/// Largest signature or key file that is read.
pub const MAX_SIGNATURE_BYTES: usize = 8 * 1024;
/// Largest key text accepted from a user.
pub const MAX_PUBLIC_KEY_BYTES: usize = 1024;

const PREHASHED: &[u8; 2] = b"ED";
const LEGACY: &[u8; 2] = b"Ed";
const TRUSTED_PREFIX: &str = "trusted comment: ";
const UNTRUSTED_PREFIX: &str = "untrusted comment:";

/// Why a key or signature text cannot be used. This says nothing about a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MinisignError {
    #[error("the signature or key file is too large")]
    TooLarge,
    #[error("this is not a minisign public key")]
    InvalidKey,
    #[error("this is not a minisign signature")]
    InvalidSignature,
    #[error("this signature format is not supported; only prehashed minisign signatures are")]
    Unsupported,
}

/// A minisign Ed25519 public key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    key_id: [u8; 8],
    key: [u8; 32],
}

impl PublicKey {
    /// Reads the text of a `.pub` file, or only its `RW…` line.
    pub fn parse(text: &str) -> Result<Self, MinisignError> {
        if text.len() > MAX_PUBLIC_KEY_BYTES {
            return Err(MinisignError::TooLarge);
        }
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        let first = lines.next().ok_or(MinisignError::InvalidKey)?;
        let line = if first.starts_with(UNTRUSTED_PREFIX) {
            lines.next().ok_or(MinisignError::InvalidKey)?
        } else {
            first
        };
        if lines.next().is_some() {
            return Err(MinisignError::InvalidKey);
        }
        let raw = decode_base64::<42>(line).ok_or(MinisignError::InvalidKey)?;
        let (algorithm, rest) = raw.split_at(2);
        let (key_id, key) = rest.split_at(8);
        if algorithm != LEGACY {
            return Err(MinisignError::InvalidKey);
        }
        Ok(Self {
            key_id: key_id.try_into().map_err(|_| MinisignError::InvalidKey)?,
            key: key.try_into().map_err(|_| MinisignError::InvalidKey)?,
        })
    }

    /// The key ID as minisign prints it: 16 upper-case hexadecimal digits.
    pub fn id(&self) -> String {
        format_key_id(self.key_id)
    }

    /// The `RW…` line of this key.
    pub fn to_base64(&self) -> String {
        let mut raw = Vec::with_capacity(42);
        raw.extend_from_slice(LEGACY);
        raw.extend_from_slice(&self.key_id);
        raw.extend_from_slice(&self.key);
        encode_base64(&raw)
    }
}

/// A parsed `.minisig` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    key_id: [u8; 8],
    over_file: [u8; 64],
    trusted_comment: String,
    over_comment: [u8; 64],
}

impl Signature {
    /// Reads the four lines of a `.minisig` file.
    pub fn parse(raw: &[u8]) -> Result<Self, MinisignError> {
        if raw.len() > MAX_SIGNATURE_BYTES {
            return Err(MinisignError::TooLarge);
        }
        let text = std::str::from_utf8(raw).map_err(|_| MinisignError::InvalidSignature)?;
        let mut lines = text
            .trim_end()
            .split('\n')
            .map(|l| l.trim_end_matches('\r'));
        let mut next = || lines.next().ok_or(MinisignError::InvalidSignature);
        let (untrusted, signature, trusted, global) = (next()?, next()?, next()?, next()?);
        if lines.next().is_some() || !untrusted.starts_with(UNTRUSTED_PREFIX) {
            return Err(MinisignError::InvalidSignature);
        }
        // The two letters decide the length, so an unknown format is named as such.
        let algorithm = decode_base64_prefix(signature).ok_or(MinisignError::InvalidSignature)?;
        if &algorithm != PREHASHED {
            return Err(if &algorithm == LEGACY || &algorithm == b"SL" {
                MinisignError::Unsupported
            } else {
                MinisignError::InvalidSignature
            });
        }
        let raw = decode_base64::<74>(signature).ok_or(MinisignError::InvalidSignature)?;
        let (key_id, signature) = raw[2..].split_at(8);
        let trusted_comment = trusted
            .strip_prefix(TRUSTED_PREFIX)
            .ok_or(MinisignError::InvalidSignature)?;
        Ok(Self {
            key_id: key_id
                .try_into()
                .map_err(|_| MinisignError::InvalidSignature)?,
            over_file: signature
                .try_into()
                .map_err(|_| MinisignError::InvalidSignature)?,
            trusted_comment: trusted_comment.to_owned(),
            over_comment: decode_base64::<64>(global).ok_or(MinisignError::InvalidSignature)?,
        })
    }

    /// The ID of the key this signature claims to be from.
    pub fn key_id(&self) -> String {
        format_key_id(self.key_id)
    }

    /// The trusted comment. Trust it only after [`Self::verify`] returned `true`.
    pub fn trusted_comment(&self) -> &str {
        &self.trusted_comment
    }

    /// Whether `key` made this signature over a file with this digest and over the trusted
    /// comment.
    pub fn verify(&self, key: &PublicKey, digest: &[u8; 64]) -> bool {
        if key.key_id != self.key_id {
            return false;
        }
        let public = UnparsedPublicKey::new(&ED25519, &key.key);
        let mut global = self.over_file.to_vec();
        global.extend_from_slice(self.trusted_comment.as_bytes());
        public.verify(digest, &self.over_file).is_ok()
            && public.verify(&global, &self.over_comment).is_ok()
    }
}

/// The `BLAKE2b-512` digest that a prehashed signature covers. Blocking.
pub fn digest(mut reader: impl Read) -> std::io::Result<[u8; 64]> {
    let mut hasher = Blake2b512::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(hasher.finalize().into()),
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// minisign prints the ID as a little-endian number.
fn format_key_id(id: [u8; 8]) -> String {
    format!("{:016X}", u64::from_le_bytes(id))
}

fn decode_base64_prefix(text: &str) -> Option<[u8; 2]> {
    let [a, b, _] = decode_base64::<3>(text.get(..4)?)?;
    Some([a, b])
}
