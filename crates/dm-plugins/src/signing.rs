//! Ed25519 manifest signatures via the already-locked `aws-lc-rs` (no new crypto crates).
//!
//! The signature covers [`Manifest::canonical_signed_bytes`] (every manifest field except the two
//! signature fields, which pins `wasm_sha256` and therefore the module bytes). The public key is
//! carried inside the manifest, so a valid signature proves integrity + signer consistency; trust
//! in the signer is the user's explicit approval of the signer fingerprint at install time.

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use sha2::{Digest, Sha256};

use crate::error::PluginError;
use crate::manifest::Manifest;
use crate::proto::hex;

/// Result of verifying a manifest's signature fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureStatus {
    /// Valid Ed25519 signature; `signer_fingerprint` is the SHA-256 hex of the public key.
    Verified { signer_fingerprint: String },
    /// No signature present (only installable with an explicit opt-in).
    Unsigned,
}

impl SignatureStatus {
    /// Wire/registry spelling.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Verified { .. } => "verified",
            Self::Unsigned => "unsigned",
        }
    }
}

/// SHA-256 hex fingerprint of a raw 32-byte Ed25519 public key.
#[must_use]
pub fn fingerprint(pubkey: &[u8]) -> String {
    hex(&Sha256::digest(pubkey))
}

/// Verifies the manifest's signature. Any malformed/forged/corrupted signature is
/// [`PluginError::SignatureInvalid`]; a missing one is [`SignatureStatus::Unsigned`].
///
/// # Errors
/// [`PluginError::SignatureInvalid`] when signature fields are present but do not verify.
pub fn verify_manifest(m: &Manifest) -> Result<SignatureStatus, PluginError> {
    let (Some(sig_b64), Some(pk_b64)) = (&m.signature_ed25519_b64, &m.signer_pubkey_ed25519_b64)
    else {
        return Ok(SignatureStatus::Unsigned);
    };
    let sig = B64
        .decode(sig_b64)
        .map_err(|_| PluginError::SignatureInvalid)?;
    let pk = B64
        .decode(pk_b64)
        .map_err(|_| PluginError::SignatureInvalid)?;
    let msg = m
        .canonical_signed_bytes()
        .map_err(|_| PluginError::SignatureInvalid)?;
    UnparsedPublicKey::new(&ED25519, &pk)
        .verify(&msg, &sig)
        .map_err(|_| PluginError::SignatureInvalid)?;
    Ok(SignatureStatus::Verified {
        signer_fingerprint: fingerprint(&pk),
    })
}

/// Generates a fresh Ed25519 key pair as PKCS#8 bytes (keep secret).
///
/// # Errors
/// [`PluginError::Internal`] if the system RNG fails.
pub fn generate_pkcs8() -> Result<Vec<u8>, PluginError> {
    Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map(|d| d.as_ref().to_vec())
        .map_err(|_| PluginError::Internal)
}

/// Signs `m` in place with a PKCS#8 Ed25519 key (fills both signature fields).
///
/// # Errors
/// [`PluginError::SignatureInvalid`] for an unusable key; manifest errors for invalid manifests.
pub fn sign_manifest_pkcs8(m: &mut Manifest, pkcs8: &[u8]) -> Result<(), PluginError> {
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8).map_err(|_| PluginError::SignatureInvalid)?;
    sign_with(m, &kp)
}

/// Signs `m` in place with a raw 32-byte seed (deterministic; used for checked-in test fixtures).
///
/// # Errors
/// [`PluginError::SignatureInvalid`] for an unusable seed.
pub fn sign_manifest_seed(m: &mut Manifest, seed: &[u8; 32]) -> Result<(), PluginError> {
    let kp =
        Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| PluginError::SignatureInvalid)?;
    sign_with(m, &kp)
}

fn sign_with(m: &mut Manifest, kp: &Ed25519KeyPair) -> Result<(), PluginError> {
    m.signature_ed25519_b64 = None;
    m.signer_pubkey_ed25519_b64 = None;
    let msg = m.canonical_signed_bytes()?;
    let sig = kp.sign(&msg);
    m.signature_ed25519_b64 = Some(B64.encode(sig.as_ref()));
    m.signer_pubkey_ed25519_b64 = Some(B64.encode(kp.public_key().as_ref()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Capabilities;
    use crate::proto::Hook;

    fn manifest() -> Manifest {
        Manifest {
            schema: 1,
            id: "sig-test".into(),
            name: "n".into(),
            version: "1.0.0".into(),
            description: String::new(),
            author: "a".into(),
            wasm_file: "plugin.wasm".into(),
            wasm_sha256: "ab".repeat(32),
            hooks: vec![Hook::Extract],
            capabilities: Capabilities::default(),
            signature_ed25519_b64: None,
            signer_pubkey_ed25519_b64: None,
        }
    }

    #[test]
    fn sign_verify_and_forgery_rejection() {
        let mut m = manifest();
        assert_eq!(verify_manifest(&m), Ok(SignatureStatus::Unsigned));
        sign_manifest_pkcs8(&mut m, &generate_pkcs8().unwrap()).unwrap();
        assert!(matches!(
            verify_manifest(&m),
            Ok(SignatureStatus::Verified { .. })
        ));

        // Any covered-field change breaks the signature.
        let mut t = m.clone();
        t.wasm_sha256 = "cd".repeat(32);
        assert_eq!(verify_manifest(&t), Err(PluginError::SignatureInvalid));
        let mut t = m.clone();
        t.capabilities
            .http_get_hosts
            .push("evil.example.test".into());
        assert_eq!(verify_manifest(&t), Err(PluginError::SignatureInvalid));
        let mut t = m.clone();
        t.version = "9.9.9".into();
        assert_eq!(verify_manifest(&t), Err(PluginError::SignatureInvalid));

        // Signature from a different key but pubkey of the first signer: forged.
        let mut other = manifest();
        sign_manifest_pkcs8(&mut other, &generate_pkcs8().unwrap()).unwrap();
        let mut forged = m.clone();
        forged.signature_ed25519_b64 = other.signature_ed25519_b64.clone();
        assert_eq!(verify_manifest(&forged), Err(PluginError::SignatureInvalid));
    }

    #[test]
    fn seed_signing_is_deterministic() {
        let (mut a, mut b) = (manifest(), manifest());
        sign_manifest_seed(&mut a, &[7u8; 32]).unwrap();
        sign_manifest_seed(&mut b, &[7u8; 32]).unwrap();
        assert_eq!(a, b);
    }
}
