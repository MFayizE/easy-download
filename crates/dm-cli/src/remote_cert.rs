//! `downdeck remote cert generate`: self-signed ECDSA P-256 TLS leaf for `downdeck-daemon --listen-remote`.
//!
//! Compiled only with the `remote` feature. Uses `rcgen` on its `aws_lc_rs` backend (never
//! `ring`). The private key is written through `dm_platform::write_secret_file_user_only`
//! (`0600` on Unix, owner-only DACL on Windows) and the printed SHA-256 fingerprint of the leaf
//! DER is what a client pins with `--pin-sha256` (Milestone 6.2).

use std::fmt::Write as _;
use std::net::IpAddr;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, SanType};
use sha2::{Digest as _, Sha256};

use crate::RemoteCertAction;

/// Validity of a generated certificate.
const VALIDITY_DAYS: u64 = 397;

pub fn handle(action: RemoteCertAction, json_out: bool) -> Result<(), String> {
    match action {
        RemoteCertAction::Generate {
            out_cert,
            out_key,
            sans,
            force,
        } => {
            let sans = if sans.is_empty() {
                vec![
                    "localhost".to_owned(),
                    "127.0.0.1".to_owned(),
                    "::1".to_owned(),
                ]
            } else {
                sans
            };
            let fingerprint = generate(&out_cert, &out_key, &sans, force)?;
            if json_out {
                println!(
                    "{}",
                    serde_json::json!({
                        "cert": out_cert,
                        "key": out_key,
                        "sha256": fingerprint,
                        "sans": sans,
                    })
                );
            } else {
                println!("certificate: {}", out_cert.display());
                println!("private key: {} (owner-only)", out_key.display());
                println!("SHA-256 fingerprint (pin this on clients): {fingerprint}");
            }
            Ok(())
        }
    }
}

/// Writes the certificate + key and returns the colon-separated upper-case leaf SHA-256.
pub fn generate(
    out_cert: &Path,
    out_key: &Path,
    sans: &[String],
    force: bool,
) -> Result<String, String> {
    for p in [out_cert, out_key] {
        if !force && p.exists() {
            return Err(format!(
                "`{}` already exists (pass --force to overwrite)",
                p.display()
            ));
        }
        if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
    }

    let mut params = CertificateParams::new(Vec::<String>::new())
        .map_err(|e| format!("certificate parameters: {e}"))?;
    for san in sans {
        let trimmed = san.trim();
        if trimmed.is_empty() || san.chars().any(char::is_control) || trimmed.contains(' ') {
            return Err(format!("invalid --san value `{san}`"));
        }
        params
            .subject_alt_names
            .push(match trimmed.parse::<IpAddr>() {
                Ok(ip) => SanType::IpAddress(ip),
                Err(_) => SanType::DnsName(
                    trimmed
                        .to_owned()
                        .try_into()
                        .map_err(|e| format!("invalid DNS name `{trimmed}`: {e}"))?,
                ),
            });
    }
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "Downdeck remote");
    params.distinguished_name = dn;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let (y0, m0, d0) = unix_to_ymd(now.saturating_sub(24 * 3600))?;
    let (y1, m1, d1) = unix_to_ymd(now.saturating_add(VALIDITY_DAYS * 24 * 3600))?;
    params.not_before = rcgen::date_time_ymd(y0, m0, d0);
    params.not_after = rcgen::date_time_ymd(y1, m1, d1);

    let key_pair = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
        .map_err(|e| format!("key generation: {e}"))?;
    let cert = params
        .self_signed(&key_pair)
        .map_err(|e| format!("self-signing: {e}"))?;

    dm_platform::write_secret_file_user_only(out_key, key_pair.serialize_pem().as_bytes())
        .map_err(|e| format!("writing `{}`: {e}", out_key.display()))?;
    std::fs::write(out_cert, cert.pem())
        .map_err(|e| format!("writing `{}`: {e}", out_cert.display()))?;

    Ok(fingerprint_of(cert.der()))
}

/// Calendar day (UTC) of a Unix timestamp, as the `rcgen` validity type.
fn unix_to_ymd(secs: u64) -> Result<(i32, u8, u8), String> {
    // Howard Hinnant's `civil_from_days`.
    let days = i64::try_from(secs / 86_400).map_err(|e| e.to_string())?;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = u8::try_from(doy - (153 * mp + 2) / 5 + 1).map_err(|e| e.to_string())?;
    let month = u8::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).map_err(|e| e.to_string())?;
    let year = i32::try_from(yoe + era * 400 + i64::from(month <= 2)).map_err(|e| e.to_string())?;
    Ok((year, month, day))
}

/// Upper-case, colon-separated SHA-256 of the certificate DER.
#[must_use]
pub fn fingerprint_of(der: &[u8]) -> String {
    let digest = Sha256::digest(der);
    let mut out = String::with_capacity(95);
    for (i, b) in digest.iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        let _ = write!(out, "{b:02X}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_is_colon_separated_uppercase_sha256() {
        let fp = fingerprint_of(b"abc");
        assert_eq!(fp.len(), 32 * 3 - 1);
        assert!(fp.starts_with("BA:78:16:BF"));
    }

    #[test]
    fn generates_pem_files_and_refuses_overwrite() {
        let dir = std::env::temp_dir().join(format!("downdeck-cert-test-{}", std::process::id()));
        let cert = dir.join("c.pem");
        let key = dir.join("k.pem");
        let fp = generate(
            &cert,
            &key,
            &["localhost".to_owned(), "127.0.0.1".to_owned()],
            false,
        )
        .expect("generate");
        assert!(fp.contains(':'));
        let cert_pem = std::fs::read_to_string(&cert).expect("cert");
        let key_pem = std::fs::read_to_string(&key).expect("key");
        assert!(cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(key_pem.contains("PRIVATE KEY"));
        assert!(dm_platform::file_is_owner_only(&key).unwrap_or(false));
        assert!(
            generate(&cert, &key, &[], false).is_err(),
            "no silent overwrite"
        );
        assert!(generate(&cert, &key, &["bad name with \n".to_owned()], true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
