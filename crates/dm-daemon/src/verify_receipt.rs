//! `downdeck-daemon verify-receipt`: checks a download receipt offline.
//!
//! The Desktop app runs this command, because it links no cryptography itself. The check reads the
//! given files and nothing else.

use std::fmt::Write as _;
use std::path::Path;

use dm_postproc::receipt::verify_ed25519;
use dm_protocol::base64;
use dm_protocol::receipt::{Receipt, file_matches, read_verified};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// Checks the receipt and returns the report with whether everything is in order.
///
/// `signer` is the Base64 public key that must have signed. Without it only `own_key`, the key of
/// this installation, is accepted: an intact receipt from an unknown signer is not a valid one.
pub fn check(
    receipt_path: &Path,
    file: Option<&Path>,
    signer: Option<&str>,
    own_key: Option<[u8; 32]>,
) -> (Value, bool) {
    let named = match signer.map(|text| base64::decode::<32>(text.trim())) {
        Some(None) => {
            let message = "--signer is not an Ed25519 public key in Base64";
            return refuse("invalid_signer", message, json!({}));
        }
        Some(key) => key,
        None => None,
    };
    let receipt = match read_verified(receipt_path, verify_ed25519) {
        Ok(receipt) => receipt,
        Err(e) => return refuse(e.code(), &e.to_string(), json!({})),
    };
    let key = receipt.signer_key();
    let own = own_key.is_some() && own_key == key;
    let known = if named.is_some() { named == key } else { own };
    let matches = match file
        .map(|path| file_matches(&receipt, path, blake3_hex))
        .transpose()
    {
        Ok(matches) => matches,
        Err(e) => return refuse(e.code(), &e.to_string(), json!({})),
    };
    let facts = json!({
        "receipt": "unchanged",
        "signer": if !known { "unknown" } else if own { "this_installation" } else { "named" },
        "signer_fingerprint": fingerprint(&receipt),
        "file_matches": matches,
        "contents": receipt,
    });
    if matches == Some(false) {
        return refuse(
            "file_mismatch",
            "the file does not match the receipt",
            facts,
        );
    }
    if !known {
        let message = if named.is_some() {
            "another installation signed this receipt, not the one named with --signer"
        } else {
            "the signer is unknown: anybody could have made this receipt"
        };
        return refuse("unknown_signer", message, facts);
    }
    let mut report = facts;
    report["ok"] = Value::Bool(true);
    (report, true)
}

fn refuse(code: &str, message: &str, mut report: Value) -> (Value, bool) {
    report["ok"] = Value::Bool(false);
    report["error"] = json!({ "code": code, "message": message });
    (report, false)
}

fn blake3_hex(reader: &mut dyn std::io::Read) -> std::io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(reader)?;
    Ok(hasher.finalize().to_hex().to_string())
}

/// SHA-256 of the signer's public key, in hexadecimal digits.
fn fingerprint(receipt: &Receipt) -> String {
    Sha256::digest(receipt.signer_key().unwrap_or_default())
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}
