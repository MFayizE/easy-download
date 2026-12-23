//! Client-side TLS policy for `downdeck --remote` (Phase 6, `P7` / `ADR-030`).
//!
//! Two policies exist and **no third one**: there is deliberately no way to switch certificate
//! verification off.
//!
//! * [`TlsPolicy::PlatformVerifier`] - the operating system trust store through
//!   `rustls-platform-verifier` (a CA-signed server certificate).
//! * [`TlsPolicy::PinnedLeaf`] - `--pin-sha256 <hex>`: the SHA-256 of the **leaf certificate DER**
//!   is the trust anchor. [`PinnedLeafCertVerifier`] is a full verifier, not a fingerprint check:
//!   it also enforces the leaf validity window and genuinely verifies the TLS handshake signature
//!   with the `aws-lc-rs` provider, so a party that merely holds the (public) certificate cannot
//!   impersonate the server.
//!
//! Both policies produce one `Arc<rustls::ClientConfig>` that is shared by the HTTPS requests and
//! the WSS `/v1/events` stream of a client.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    WebPkiSupportedAlgorithms, aws_lc_rs, verify_tls12_signature, verify_tls13_signature,
};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::error::IpcError;

/// ALPN protocol the client speaks (the HTTP layer is HTTP/1.1, WebSocket upgrades need it).
const ALPN_HTTP11: &[u8] = b"http/1.1";

// ---------------------------------------------------------------------------------------------
// Pin
// ---------------------------------------------------------------------------------------------

/// Why a `--pin-sha256` argument was rejected (always before any socket is opened).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PinParseError {
    /// Not exactly 32 bytes (64 hex digits, or 32 colon-separated pairs).
    #[error(
        "a SHA-256 pin must be exactly 64 hex digits (optionally `sha256:` prefixed or written as 32 colon-separated pairs)"
    )]
    BadLength,
    /// Contains something other than hex digits (and the allowed `:` separators).
    #[error("a SHA-256 pin may contain only hex digits and `:` separators")]
    NotHex,
}

/// SHA-256 of a server leaf certificate (DER).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LeafPin([u8; 32]);

impl LeafPin {
    /// Fingerprint of an arbitrary certificate DER (what the server shows with
    /// `downdeck remote cert generate`).
    #[must_use]
    pub fn of_certificate_der(der: &[u8]) -> Self {
        Self(Sha256::digest(der).into())
    }

    /// Lower-case hex form (64 characters).
    #[must_use]
    pub fn to_hex(&self) -> String {
        hex_lower(&self.0)
    }

    /// The raw 32 bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for LeafPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A pin is public information (a certificate fingerprint), unlike the API key.
        write!(f, "LeafPin(sha256:{})", self.to_hex())
    }
}

impl FromStr for LeafPin {
    type Err = PinParseError;

    /// Accepts `<64 hex>`, `sha256:<64 hex>`, `aa:bb:...` (32 pairs) and `sha256:aa:bb:...`;
    /// hex digits are case-insensitive. Anything else (whitespace included) is rejected.
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let body = match raw.get(..7) {
            Some(prefix) if prefix.eq_ignore_ascii_case("sha256:") => &raw[7..],
            _ => raw,
        };
        let digits: Vec<u8> = if body.contains(':') {
            // Exactly 32 pairs separated by 31 colons: `aa:bb:...:ff` (95 bytes).
            if body.len() != 32 * 3 - 1 {
                return Err(PinParseError::BadLength);
            }
            let mut out = Vec::with_capacity(64);
            for (i, chunk) in body.as_bytes().chunks(3).enumerate() {
                let last = i == 31;
                if (last && chunk.len() != 2) || (!last && (chunk.len() != 3 || chunk[2] != b':')) {
                    return Err(PinParseError::NotHex);
                }
                out.extend_from_slice(&chunk[..2]);
            }
            out
        } else {
            if body.len() != 64 {
                return Err(PinParseError::BadLength);
            }
            body.as_bytes().to_vec()
        };
        let mut pin = [0u8; 32];
        for (i, slot) in pin.iter_mut().enumerate() {
            let hi = digits.get(2 * i).copied().and_then(hex_val);
            let lo = digits.get(2 * i + 1).copied().and_then(hex_val);
            let (Some(hi), Some(lo)) = (hi, lo) else {
                return Err(PinParseError::NotHex);
            };
            *slot = (hi << 4) | lo;
        }
        Ok(Self(pin))
    }
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(DIGITS[usize::from(b >> 4)]));
        s.push(char::from(DIGITS[usize::from(b & 0x0f)]));
    }
    s
}

// ---------------------------------------------------------------------------------------------
// Policy + ClientConfig
// ---------------------------------------------------------------------------------------------

/// How the server certificate is trusted. There is intentionally no "insecure" variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsPolicy {
    /// Operating-system trust store (`rustls-platform-verifier`).
    PlatformVerifier,
    /// Trust exactly one leaf certificate, identified by its SHA-256 (`--pin-sha256`).
    PinnedLeaf(LeafPin),
}

/// Builds the one `ClientConfig` shared by HTTPS and WSS (TLS 1.3 + 1.2, `aws-lc-rs`, ALPN
/// `http/1.1`).
pub(crate) fn build_client_config(policy: &TlsPolicy) -> Result<Arc<ClientConfig>, IpcError> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| IpcError::Protocol(format!("TLS configuration failed: {e}")))?;
    let mut config = match policy {
        TlsPolicy::PlatformVerifier => {
            use rustls_platform_verifier::BuilderVerifierExt as _;
            builder
                .with_platform_verifier()
                .map_err(|e| {
                    IpcError::Protocol(format!("platform certificate verifier unavailable: {e}"))
                })?
                .with_no_client_auth()
        }
        TlsPolicy::PinnedLeaf(pin) => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PinnedLeafCertVerifier::new(*pin)))
            .with_no_client_auth(),
    };
    config.alpn_protocols = vec![ALPN_HTTP11.to_vec()];
    Ok(Arc::new(config))
}

// ---------------------------------------------------------------------------------------------
// P7: pinned-leaf verifier
// ---------------------------------------------------------------------------------------------

/// `--pin-sha256` verifier (`P7`).
///
/// 1. `verify_server_cert`: SHA-256 of the leaf DER compared with the pin in constant time
///    (`subtle`), then `not_before <= now <= not_after` parsed from the leaf's
///    `TBSCertificate.validity` - an expired or not-yet-valid certificate is refused even when the
///    pin matches. Intermediates, OCSP and the server name are intentionally ignored: the pinned
///    leaf *is* the identity (a self-signed certificate rarely matches the dialled address).
/// 2. `verify_tls12_signature` / `verify_tls13_signature` delegate to rustls' own verification with
///    the `aws-lc-rs` provider's algorithms, so the handshake signature is genuinely checked
///    against the pinned certificate's public key. They never return a blind success.
/// 3. Only the provider's signature schemes are advertised.
#[derive(Debug)]
pub struct PinnedLeafCertVerifier {
    pin: LeafPin,
    algorithms: WebPkiSupportedAlgorithms,
}

impl PinnedLeafCertVerifier {
    /// Creates a verifier for `pin` using the `aws-lc-rs` provider's signature algorithms.
    #[must_use]
    pub fn new(pin: LeafPin) -> Self {
        Self {
            pin,
            algorithms: aws_lc_rs::default_provider().signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for PinnedLeafCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let digest = Sha256::digest(end_entity.as_ref());
        if !bool::from(digest.as_slice().ct_eq(self.pin.as_bytes())) {
            return Err(Error::General(format!(
                "the server certificate does not match the pinned fingerprint (the server presented \
                 sha256:{})",
                hex_lower(&digest)
            )));
        }
        let validity = parse_validity(end_entity.as_ref())
            .map_err(|_| Error::InvalidCertificate(CertificateError::BadEncoding))?;
        let now_secs = i64::try_from(now.as_secs()).unwrap_or(i64::MAX);
        if now_secs > validity.not_after {
            return Err(Error::InvalidCertificate(
                CertificateError::ExpiredContext {
                    time: now,
                    not_after: unix_time(validity.not_after),
                },
            ));
        }
        if now_secs < validity.not_before {
            return Err(Error::InvalidCertificate(
                CertificateError::NotValidYetContext {
                    time: now,
                    not_before: unix_time(validity.not_before),
                },
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

fn unix_time(secs: i64) -> UnixTime {
    UnixTime::since_unix_epoch(Duration::from_secs(u64::try_from(secs).unwrap_or(0)))
}

// ---------------------------------------------------------------------------------------------
// Minimal strict DER walk to `TBSCertificate.validity` (no dependency, no `unsafe`)
// ---------------------------------------------------------------------------------------------

/// Validity window of a certificate, in seconds since the Unix epoch (both bounds inclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Validity {
    /// `notBefore`.
    pub not_before: i64,
    /// `notAfter`.
    pub not_after: i64,
}

/// The certificate is not a well-formed X.509 `Certificate` down to its validity field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("malformed X.509 certificate (validity period unreadable)")]
pub struct MalformedCertificate;

const TAG_INTEGER: u8 = 0x02;
const TAG_SEQUENCE: u8 = 0x30;
const TAG_UTC_TIME: u8 = 0x17;
const TAG_GENERALIZED_TIME: u8 = 0x18;
const TAG_VERSION: u8 = 0xa0;

/// One DER TLV: `(tag, content, rest)`. Definite, minimally-encoded lengths only; single-byte tags.
fn tlv(input: &[u8]) -> Result<(u8, &[u8], &[u8]), MalformedCertificate> {
    let (&tag, rest) = input.split_first().ok_or(MalformedCertificate)?;
    if tag & 0x1f == 0x1f {
        return Err(MalformedCertificate); // multi-byte tag numbers never occur here
    }
    let (&first, rest) = rest.split_first().ok_or(MalformedCertificate)?;
    let (len, rest) = if first < 0x80 {
        (usize::from(first), rest)
    } else {
        let n = usize::from(first & 0x7f);
        if n == 0 || n > 4 || rest.len() < n {
            return Err(MalformedCertificate); // indefinite (0x80) or absurd length-of-length
        }
        let (len_bytes, rest) = rest.split_at(n);
        if len_bytes[0] == 0 {
            return Err(MalformedCertificate); // not minimal
        }
        let len = len_bytes
            .iter()
            .fold(0usize, |acc, b| (acc << 8) | usize::from(*b));
        if len < 0x80 {
            return Err(MalformedCertificate); // long form used for a short length
        }
        (len, rest)
    };
    if rest.len() < len {
        return Err(MalformedCertificate);
    }
    let (content, rest) = rest.split_at(len);
    Ok((tag, content, rest))
}

fn expect(input: &[u8], tag: u8) -> Result<(&[u8], &[u8]), MalformedCertificate> {
    let (t, content, rest) = tlv(input)?;
    if t == tag {
        Ok((content, rest))
    } else {
        Err(MalformedCertificate)
    }
}

/// Extracts `TBSCertificate.validity` from a DER certificate.
///
/// ```text
/// Certificate  ::= SEQUENCE { tbsCertificate SEQUENCE { [0] version OPTIONAL, serialNumber,
///                  signature, issuer, validity SEQUENCE { notBefore Time, notAfter Time }, ... } ... }
/// ```
pub fn parse_validity(cert_der: &[u8]) -> Result<Validity, MalformedCertificate> {
    let (cert, trailing) = expect(cert_der, TAG_SEQUENCE)?;
    if !trailing.is_empty() {
        return Err(MalformedCertificate); // strict DER: nothing after the Certificate SEQUENCE
    }
    let (tbs, _) = expect(cert, TAG_SEQUENCE)?;
    let mut rest = tbs;
    if rest.first() == Some(&TAG_VERSION) {
        rest = tlv(rest)?.2;
    }
    rest = expect(rest, TAG_INTEGER)?.1; // serialNumber
    rest = expect(rest, TAG_SEQUENCE)?.1; // signature AlgorithmIdentifier
    rest = expect(rest, TAG_SEQUENCE)?.1; // issuer Name
    let (validity, _) = expect(rest, TAG_SEQUENCE)?;
    let (not_before, after) = time(validity)?;
    let (not_after, end) = time(after)?;
    if !end.is_empty() || not_before > not_after {
        return Err(MalformedCertificate);
    }
    Ok(Validity {
        not_before,
        not_after,
    })
}

/// Parses one `Time` (`UTCTime` `YYMMDDHHMMSSZ` or `GeneralizedTime` `YYYYMMDDHHMMSSZ`, RFC 5280
/// §4.1.2.5) and returns `(unix_seconds, rest)`.
fn time(input: &[u8]) -> Result<(i64, &[u8]), MalformedCertificate> {
    let (tag, body, rest) = tlv(input)?;
    let (year, tail) = match tag {
        TAG_UTC_TIME if body.len() == 13 => {
            let yy = digits(&body[0..2])?;
            // RFC 5280: YY >= 50 is 19YY, otherwise 20YY.
            (if yy >= 50 { 1900 + yy } else { 2000 + yy }, &body[2..])
        }
        TAG_GENERALIZED_TIME if body.len() == 15 => (digits(&body[0..4])?, &body[4..]),
        _ => return Err(MalformedCertificate),
    };
    if tail.len() != 11 || tail[10] != b'Z' {
        return Err(MalformedCertificate);
    }
    let month = digits(&tail[0..2])?;
    let day = digits(&tail[2..4])?;
    let hour = digits(&tail[4..6])?;
    let minute = digits(&tail[6..8])?;
    let second = digits(&tail[8..10])?;
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return Err(MalformedCertificate);
    }
    let days = days_from_civil(year, month, day);
    Ok((days * 86_400 + hour * 3_600 + minute * 60 + second, rest))
}

fn digits(bytes: &[u8]) -> Result<i64, MalformedCertificate> {
    bytes.iter().try_fold(0i64, |acc, b| {
        if b.is_ascii_digit() {
            Ok(acc * 10 + i64::from(b - b'0'))
        } else {
            Err(MalformedCertificate)
        }
    })
}

const fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

const fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap(year) => 29,
        _ => 28,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's `days_from_civil`).
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const HEX: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    #[test]
    fn pin_parser_accepts_every_documented_spelling() {
        let expected = LeafPin::from_str(HEX).unwrap();
        assert_eq!(expected.to_hex(), HEX);
        let colons: Vec<String> = (0..32).map(|i| HEX[i * 2..i * 2 + 2].to_owned()).collect();
        let colon_form = colons.join(":");
        for ok in [
            HEX.to_owned(),
            HEX.to_ascii_uppercase(),
            format!("sha256:{HEX}"),
            format!("SHA256:{HEX}"),
            colon_form.clone(),
            colon_form.to_ascii_uppercase(),
            format!("sha256:{colon_form}"),
        ] {
            assert_eq!(LeafPin::from_str(&ok).unwrap(), expected, "{ok}");
        }
    }

    #[test]
    fn pin_parser_rejects_malformed_input_before_any_connection() {
        let colons: Vec<String> = (0..32).map(|i| HEX[i * 2..i * 2 + 2].to_owned()).collect();
        let colon_form = colons.join(":");
        let bad = [
            "",
            "sha256:",
            &HEX[..63],
            &format!("{HEX}0"),
            &format!("{HEX} "),
            &format!(" {HEX}"),
            &format!("{}g", &HEX[..63]),
            &format!("{}\u{e9}", &HEX[..62]),
            &colon_form[..colon_form.len() - 1],
            &format!("{colon_form}:00"),
            &colon_form.replace(':', "-"),
            &colon_form.replacen(':', "::", 1),
            "sha1:00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
            "0x00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
        ];
        for b in bad {
            assert!(LeafPin::from_str(b).is_err(), "must reject {b:?}");
        }
    }

    #[test]
    fn civil_date_conversion_matches_known_epochs() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2024, 2, 29), 19_782);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        assert!(is_leap(2000) && !is_leap(1900) && is_leap(2024) && !is_leap(2023));
    }

    fn utc(s: &str) -> Vec<u8> {
        let mut v = vec![TAG_UTC_TIME, u8::try_from(s.len()).unwrap()];
        v.extend_from_slice(s.as_bytes());
        v
    }

    #[test]
    fn time_parser_handles_utctime_generalizedtime_and_pivot_year() {
        assert_eq!(time(&utc("700101000000Z")).unwrap().0, 0);
        assert_eq!(time(&utc("491231235959Z")).unwrap().0, 2_524_607_999);
        // YY >= 50 is 19YY.
        assert_eq!(time(&utc("500101000000Z")).unwrap().0, -631_152_000);
        let mut g = vec![TAG_GENERALIZED_TIME, 15];
        g.extend_from_slice(b"20991231235959Z");
        assert_eq!(time(&g).unwrap().0, 4_102_444_799);
    }

    #[test]
    fn time_parser_rejects_nonconforming_encodings() {
        for bad in [
            "700101000000",      // no Z
            "7001010000Z",       // no seconds
            "700101000000+0000", // offset
            "701301000000Z",     // month 13
            "700230000000Z",     // 30 Feb
            "700101240000Z",     // hour 24
            "700101006000Z",     // minute 60
            "700101000060Z",     // leap second
            "7001010000a0Z",     // non digit
        ] {
            assert!(time(&utc(bad)).is_err(), "must reject {bad}");
        }
        assert!(time(&[0x04, 0x01, 0x00]).is_err(), "wrong tag");
        assert!(time(&[]).is_err());
    }

    #[test]
    fn der_lengths_must_be_definite_and_minimal() {
        assert!(tlv(&[0x30, 0x80, 0x00, 0x00]).is_err(), "indefinite");
        assert!(
            tlv(&[0x30, 0x81, 0x05, 1, 2, 3, 4, 5]).is_err(),
            "long form for short length"
        );
        assert!(tlv(&[0x30, 0x82, 0x00, 0x81]).is_err(), "leading zero");
        assert!(tlv(&[0x30, 0x05, 1]).is_err(), "truncated");
        assert!(tlv(&[0x1f, 0x01, 0x00]).is_err(), "high tag number");
        assert!(tlv(&[0x30, 0x85, 1, 0, 0, 0, 0]).is_err(), "5-byte length");
        let long: Vec<u8> = [0x30, 0x81, 0x80].into_iter().chain([0u8; 128]).collect();
        let (_, content, rest) = tlv(&long).unwrap();
        assert_eq!((content.len(), rest.len()), (128, 0));
    }

    #[test]
    fn garbage_never_panics_and_never_parses() {
        for len in 0..64usize {
            let junk: Vec<u8> = (0..len)
                .map(|i| u8::try_from((i * 37 + 11) % 251).unwrap())
                .collect();
            assert!(parse_validity(&junk).is_err());
        }
        assert!(parse_validity(&[0x30, 0x00]).is_err());
        // Trailing bytes after the outer SEQUENCE are refused (strict DER).
        let mut junk_tail = vec![0x30, 0x00];
        junk_tail.push(0x00);
        assert!(parse_validity(&junk_tail).is_err());
        assert!(parse_validity(&[0x30, 0x02, 0x30, 0x00]).is_err());
    }
}
