//! The key of this installation that signs download receipts (`ADR-039`).

use std::path::{Path, PathBuf};

use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use dm_protocol::base64;
use dm_protocol::receipt::Receipt;

/// Why a receipt cannot be signed.
#[derive(Debug, thiserror::Error)]
pub enum ReceiptError {
    #[error("the receipt key cannot be created or read")]
    Key,
    #[error("the receipt key file cannot be used: {0}")]
    File(#[from] std::io::Error),
    #[error("the receipt cannot be written: {0}")]
    Format(#[from] serde_json::Error),
}

/// Signs receipts. The private key never leaves this type or its owner-only file.
pub struct ReceiptSigner {
    key: Ed25519KeyPair,
}

impl ReceiptSigner {
    /// The private key file under the data folder.
    pub fn key_path(data_dir: &Path) -> PathBuf {
        data_dir.join("keys").join("receipt-ed25519.pk8")
    }

    /// Public key beside it, so `downdeck receipt verify` can recognise this installation.
    pub fn public_key_path(data_dir: &Path) -> PathBuf {
        data_dir.join("keys").join("receipt-ed25519.pub")
    }

    /// Reads the key, or creates it on the first use. A damaged key file is an error: a silent
    /// replacement would make the earlier receipts look foreign. Blocking.
    pub fn open(data_dir: &Path) -> Result<Self, ReceiptError> {
        let path = Self::key_path(data_dir);
        let key = match std::fs::read(&path) {
            Ok(raw) => Ed25519KeyPair::from_pkcs8(&raw).map_err(|_| ReceiptError::Key)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = Ed25519KeyPair::generate().map_err(|_| ReceiptError::Key)?;
                let raw = key.to_pkcs8().map_err(|_| ReceiptError::Key)?;
                write_owner_only(&path, raw.as_ref())?;
                key
            }
            Err(e) => return Err(e.into()),
        };
        let signer = Self { key };
        let public = signer.public_key_b64();
        let public_path = Self::public_key_path(data_dir);
        if std::fs::read_to_string(&public_path).ok().as_deref() != Some(public.as_str()) {
            write_owner_only(&public_path, public.as_bytes())?;
        }
        Ok(signer)
    }

    pub fn public_key_b64(&self) -> String {
        base64::encode(self.key.public_key().as_ref())
    }

    /// Fills in the signer and the signature.
    pub fn sign(&self, mut receipt: Receipt) -> Result<Receipt, ReceiptError> {
        receipt.signer_pubkey_b64 = self.public_key_b64();
        let bytes = receipt.signed_bytes()?;
        receipt.ed25519_signature_b64 = base64::encode(self.key.sign(&bytes).as_ref());
        Ok(receipt)
    }
}

/// Whether the key made the signature. Fits [`dm_protocol::receipt::read_verified`].
pub fn verify_ed25519(key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
    UnparsedPublicKey::new(&ED25519, key)
        .verify(message, signature)
        .is_ok()
}

fn write_owner_only(path: &Path, content: &[u8]) -> Result<(), ReceiptError> {
    dm_platform::write_secret_file_user_only(path, content)
        .map_err(|e| std::io::Error::other(e.to_string()).into())
}
