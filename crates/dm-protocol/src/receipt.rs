//! Signed download receipts (`ADR-039`, `T51`).
//!
//! A receipt shows that a file or its record changed after the export. It is not proof of origin:
//! the key belongs to one installation, and anybody with the user's rights there can use it.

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
