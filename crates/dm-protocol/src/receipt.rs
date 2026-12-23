//! Signed download receipts (`ADR-039`, `T51`).
//!
//! A receipt shows that a file or its record changed after the export. It is not proof of origin:
//! the key belongs to one installation, and anybody with the user's rights there can use it.

use std::io::{self, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::base64;
use crate::v1::SignatureStatus;

/// The only receipt format.
pub const RECEIPT_SCHEMA: &str = "downdeck-receipt/1";
/// Largest receipt file that is read.
pub const MAX_RECEIPT_BYTES: usize = 64 * 1024;

/// Text before the signed bytes, so a signature made for a receipt fits nothing else.
const DOMAIN: &[u8] = b"downdeck-receipt-v1\n";

/// Contents of an `.downdeck-receipt.json` file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub schema: String,
    pub app_version: String,
    /// Unix time of the export, in milliseconds.
    pub issued_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
    pub filename: String,
    pub total_bytes: u64,
    pub blake3: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Result of the minisign check, or `none`.
    pub signature_status: SignatureStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_key_id: Option<String>,
    /// Address without user information, query and fragment.
    pub source_url: String,
    pub signer_pubkey_b64: String,
    pub ed25519_signature_b64: String,
}

impl Receipt {
    /// The bytes that are signed: every field except the signature.
    pub fn signed_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        let mut unsigned = self.clone();
        unsigned.ed25519_signature_b64.clear();
        let mut out = DOMAIN.to_vec();
        serde_json::to_writer(&mut out, &unsigned)?;
        Ok(out)
    }

    pub fn signer_key(&self) -> Option<[u8; 32]> {
        base64::decode(&self.signer_pubkey_b64)
    }

    pub fn signature(&self) -> Option<[u8; 64]> {
        base64::decode(&self.ed25519_signature_b64)
    }
}

/// Why a receipt, or the downloaded file beside it, is refused.
#[derive(Debug)]
pub enum VerifyError {
    /// The receipt cannot be opened or read.
    Read(io::Error),
    /// The path of the receipt is a folder, a device or a pipe.
    NotAFile,
    TooLarge,
    Malformed,
    UnknownFormat,
    /// The signature does not fit the contents.
    Changed,
    /// The downloaded file cannot be opened or read.
    FileRead(io::Error),
    /// The path of the downloaded file is a folder, a device or a pipe.
    FileNotAFile,
}

impl VerifyError {
    /// Stable name for programs that read the result.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Read(_) | Self::NotAFile => "receipt_unreadable",
            Self::TooLarge => "receipt_too_large",
            Self::Malformed => "receipt_malformed",
            Self::UnknownFormat => "receipt_unknown_format",
            Self::Changed => "receipt_changed",
            Self::FileRead(_) | Self::FileNotAFile => "file_unreadable",
        }
    }
}

impl std::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Read(e) => return write!(f, "cannot read the receipt: {e}"),
            Self::FileRead(e) => return write!(f, "cannot read the downloaded file: {e}"),
            Self::NotAFile => "cannot read the receipt: it is not a file",
            Self::FileNotAFile => "cannot read the downloaded file: it is not a file",
            Self::TooLarge => "the receipt is not valid: the file is too large",
            Self::Malformed => "the receipt is not valid: it cannot be read as a receipt",
            Self::UnknownFormat => "the receipt is not valid: its format is not known",
            Self::Changed => "the receipt is not valid: it was changed after the export",
        })
    }
}

impl std::error::Error for VerifyError {}

/// Opens a regular file. The first check comes before the open, which would wait on a pipe.
fn open_regular(path: &Path) -> io::Result<Option<std::fs::File>> {
    if !std::fs::metadata(path)?.is_file() {
        return Ok(None);
    }
    let file = std::fs::File::open(path)?;
    Ok(file.metadata()?.is_file().then_some(file))
}

/// Reads a receipt and checks its signature against the key it names. An intact receipt says
/// nothing about who signed it: the caller compares [`Receipt::signer_key`] with a key it trusts.
///
/// `verify_ed25519` gets the public key, the message and the signature. The caller supplies it
/// because this crate links no cryptography.
pub fn read_verified(
    path: &Path,
    verify_ed25519: impl FnOnce(&[u8; 32], &[u8], &[u8; 64]) -> bool,
) -> Result<Receipt, VerifyError> {
    let file = open_regular(path)
        .map_err(VerifyError::Read)?
        .ok_or(VerifyError::NotAFile)?;
    let mut raw = Vec::new();
    file.take(MAX_RECEIPT_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(VerifyError::Read)?;
    if raw.len() > MAX_RECEIPT_BYTES {
        return Err(VerifyError::TooLarge);
    }
    let receipt: Receipt = serde_json::from_slice(&raw).map_err(|_| VerifyError::Malformed)?;
    if receipt.schema != RECEIPT_SCHEMA {
        return Err(VerifyError::UnknownFormat);
    }
    let signed = receipt.signed_bytes().map_err(|_| VerifyError::Malformed)?;
    let intact = receipt
        .signer_key()
        .zip(receipt.signature())
        .is_some_and(|(key, signature)| verify_ed25519(&key, &signed, &signature));
    if intact {
        Ok(receipt)
    } else {
        Err(VerifyError::Changed)
    }
}

/// Whether the file has the size and the hash of the receipt. `blake3_hex` streams the reader.
pub fn file_matches(
    receipt: &Receipt,
    path: &Path,
    blake3_hex: impl FnOnce(&mut dyn Read) -> io::Result<String>,
) -> Result<bool, VerifyError> {
    let file = open_regular(path)
        .map_err(VerifyError::FileRead)?
        .ok_or(VerifyError::FileNotAFile)?;
    if file.metadata().map_err(VerifyError::FileRead)?.len() != receipt.total_bytes {
        return Ok(false);
    }
    // A file that grows during the check gets another hash; it does not keep the check running.
    let mut bounded = file.take(receipt.total_bytes.saturating_add(1));
    blake3_hex(&mut bounded)
        .map(|hash| hash.eq_ignore_ascii_case(&receipt.blake3))
        .map_err(VerifyError::FileRead)
}

/// The public receipt key of the installation whose data folder is `root_dir`, if it has one.
pub fn installation_key(root_dir: &Path) -> Option<[u8; 32]> {
    let mut text = String::new();
    open_regular(&root_dir.join("keys").join("receipt-ed25519.pub"))
        .ok()??
        .take(256)
        .read_to_string(&mut text)
        .ok()?;
    base64::decode(text.trim())
}
