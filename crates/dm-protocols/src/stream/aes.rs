//! Full-segment `AES-128-CBC` with `PKCS#7` padding (`HLS` `identity` key format), through
//! `aws-lc-rs`. Keys exist only in memory, inside [`Redacted`].

use aws_lc_rs::cipher::{AES_128, DecryptionContext, StreamingDecryptingKey, UnboundCipherKey};
use aws_lc_rs::iv::FixedLength;
use dm_protocol::Redacted;

use super::StreamError;

const BLOCK: usize = 16;

/// A clear `AES-128` key. Formatting it prints `[REDACTED]`.
#[derive(Debug, Clone)]
pub struct Key(Redacted<[u8; BLOCK]>);

impl Key {
    /// A key response must be exactly 16 bytes. The error never carries the body.
    pub fn from_response(body: &[u8]) -> Result<Self, StreamError> {
        let bytes = <[u8; BLOCK]>::try_from(body)
            .map_err(|_| StreamError::Key("the key response is not exactly 16 bytes"))?;
        Ok(Self(Redacted::new(bytes)))
    }
}

/// Decrypts one segment chunk by chunk, so that memory does not grow with the segment.
pub struct Decryptor {
    inner: StreamingDecryptingKey,
    buffer: Vec<u8>,
}

impl Decryptor {
    pub fn new(key: &Key, iv: [u8; BLOCK]) -> Result<Self, StreamError> {
        let failed = |_| StreamError::Key("the cipher could not be set up");
        let cipher_key = UnboundCipherKey::new(&AES_128, key.0.expose_secret()).map_err(failed)?;
        let context = DecryptionContext::Iv128(FixedLength::from(iv));
        Ok(Self {
            inner: StreamingDecryptingKey::cbc_pkcs7(cipher_key, context).map_err(failed)?,
            buffer: Vec::new(),
        })
    }

    /// Returns the plaintext that `input` completes.
    pub fn update(&mut self, input: &[u8]) -> Result<&[u8], StreamError> {
        self.buffer.resize(input.len() + BLOCK, 0);
        let written = self
            .inner
            .update(input, &mut self.buffer)
            .map_err(|_| StreamError::Media("segment does not decrypt"))?
            .written()
            .len();
        Ok(&self.buffer[..written])
    }

    /// Returns the last block without its padding. `CBC` carries no integrity check, so a wrong
    /// key usually shows up here.
    pub fn finish(mut self) -> Result<Vec<u8>, StreamError> {
        self.buffer.resize(2 * BLOCK, 0);
        let written = self
            .inner
            .finish(&mut self.buffer)
            .map_err(|_| {
                StreamError::Media("segment does not decrypt (wrong key or truncated data)")
            })?
            .written()
            .len();
        self.buffer.truncate(written);
        Ok(self.buffer)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use aws_lc_rs::cipher::{EncryptionContext, PaddedBlockEncryptingKey};

    use super::*;

    /// Encrypts like an `HLS` packager does.
    pub(crate) fn encrypt(key: [u8; BLOCK], iv: [u8; BLOCK], plain: &[u8]) -> Vec<u8> {
        let unbound = UnboundCipherKey::new(&AES_128, &key).unwrap_or_else(|_| unreachable!());
        let encrypting =
            PaddedBlockEncryptingKey::cbc_pkcs7(unbound).unwrap_or_else(|_| unreachable!());
        let mut data = plain.to_vec();
        encrypting
            .less_safe_encrypt(&mut data, EncryptionContext::Iv128(FixedLength::from(iv)))
            .unwrap_or_else(|_| unreachable!());
        data
    }

    fn decrypt(
        key: &Key,
        iv: [u8; BLOCK],
        data: &[u8],
        step: usize,
    ) -> Result<Vec<u8>, StreamError> {
        let mut decryptor = Decryptor::new(key, iv)?;
        let mut out = Vec::new();
        for chunk in data.chunks(step) {
            out.extend_from_slice(decryptor.update(chunk)?);
        }
        out.extend(decryptor.finish()?);
        Ok(out)
    }

    /// NIST SP 800-38A F.2.2, `CBC-AES128.Decrypt`, followed by the padding block.
    #[test]
    fn known_answer() {
        let hex = |s: &str| -> Vec<u8> {
            (0..s.len())
                .step_by(2)
                .filter_map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
                .collect()
        };
        let key: [u8; 16] = hex("2b7e151628aed2a6abf7158809cf4f3c")
            .try_into()
            .unwrap_or_default();
        let iv: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f")
            .try_into()
            .unwrap_or_default();
        let plain = hex("6bc1bee22e409f96e93d7e117393172a");
        let cipher = encrypt(key, iv, &plain);
        assert_eq!(&cipher[..16], hex("7649abac8119b246cee98e9b12e9197d"));
        let key = Key::from_response(&key).unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(decrypt(&key, iv, &cipher, 7).ok(), Some(plain));
    }

    #[test]
    fn any_chunking_round_trips_and_truncation_fails() {
        let raw = [7u8; 16];
        let key = Key::from_response(&raw).unwrap_or_else(|e| unreachable!("{e}"));
        let plain: Vec<u8> = (0..100u8).collect();
        let cipher = encrypt(raw, [1; 16], &plain);
        for step in [1, 15, 16, 17, 64, 200] {
            assert_eq!(
                decrypt(&key, [1; 16], &cipher, step).ok().as_ref(),
                Some(&plain)
            );
        }
        assert!(decrypt(&key, [1; 16], &cipher[..cipher.len() - 1], 16).is_err());
    }

    #[test]
    fn keys_are_checked_and_never_printed() {
        for length in [0, 15, 17, 32] {
            let body = vec![b'S'; length];
            let error = Key::from_response(&body)
                .map(|_| ())
                .map_err(|e| e.to_string());
            assert!(error.is_err_and(|e| !e.contains("SS")));
        }
        let key = Key::from_response(b"0123456789abcdef").map(|k| format!("{k:?}"));
        assert_eq!(key.ok().as_deref(), Some("Key([REDACTED])"));
    }
}
