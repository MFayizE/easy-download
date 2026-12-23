//! Plugin manifest v1 (`manifest.json`, `<= 64 KiB`) with strict validation.
//!
//! Parsing never trusts the file: unknown fields, duplicate keys, wildcard hosts, IP literals,
//! private/loopback-ish names, path-like `wasm_file` values and malformed hashes are all rejected.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};

use crate::proto::Hook;

/// Manifest size cap.
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// Allowed `http_get_hosts` entries.
pub const MAX_HTTP_HOSTS: usize = 16;
const MAX_TEXT: usize = 256;
const MAX_DESCRIPTION: usize = 1024;

/// Manifest validation failure (fixed messages; no echo of manifest data).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    TooLarge,
    Malformed,
    UnsupportedSchema,
    InvalidId,
    InvalidText,
    InvalidVersion,
    InvalidWasmFile,
    InvalidHash,
    InvalidHooks,
    InvalidHost,
    TooManyHosts,
    InvalidSignatureFields,
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "manifest too large",
            Self::Malformed => "manifest malformed",
            Self::UnsupportedSchema => "unsupported manifest schema",
            Self::InvalidId => "invalid plugin id",
            Self::InvalidText => "invalid manifest text field",
            Self::InvalidVersion => "invalid plugin version",
            Self::InvalidWasmFile => "invalid wasm_file",
            Self::InvalidHash => "invalid wasm_sha256",
            Self::InvalidHooks => "invalid hooks",
            Self::InvalidHost => "invalid http_get_hosts entry",
            Self::TooManyHosts => "too many http_get_hosts",
            Self::InvalidSignatureFields => "invalid signature fields",
        })
    }
}

impl std::error::Error for ManifestError {}

/// Requested capabilities (deny-by-default; nothing outside this struct is ever granted).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    /// Exact lowercase hostnames `host_http_get` may contact.
    #[serde(default)]
    pub http_get_hosts: Vec<String>,
    /// Whether `post_hook` receives completed-download metadata.
    #[serde(default)]
    pub read_completed_metadata: bool,
}

/// Plugin manifest v1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub wasm_file: String,
    pub wasm_sha256: String,
    pub hooks: Vec<Hook>,
    pub capabilities: Capabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_ed25519_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_pubkey_ed25519_b64: Option<String>,
}

impl Manifest {
    /// Parses and fully validates a manifest.
    ///
    /// # Errors
    /// [`ManifestError`] describing the first violated rule.
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| ManifestError::Malformed)?;
        let m: Self = serde_json::from_str(text).map_err(|_| ManifestError::Malformed)?;
        m.validate()?;
        Ok(m)
    }

    /// Validates every field.
    ///
    /// # Errors
    /// [`ManifestError`] describing the first violated rule.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema != 1 {
            return Err(ManifestError::UnsupportedSchema);
        }
        validate_id(&self.id)?;
        validate_text(&self.name, MAX_TEXT, false)?;
        validate_text(&self.author, MAX_TEXT, false)?;
        validate_text(&self.description, MAX_DESCRIPTION, true)?;
        validate_version(&self.version)?;
        validate_wasm_file(&self.wasm_file)?;
        validate_sha256_hex(&self.wasm_sha256)?;
        if self.hooks.is_empty() || self.hooks.len() > 2 {
            return Err(ManifestError::InvalidHooks);
        }
        if self.hooks.len() == 2 && self.hooks[0] == self.hooks[1] {
            return Err(ManifestError::InvalidHooks);
        }
        if self.capabilities.http_get_hosts.len() > MAX_HTTP_HOSTS {
            return Err(ManifestError::TooManyHosts);
        }
        for (i, h) in self.capabilities.http_get_hosts.iter().enumerate() {
            validate_host(h)?;
            if self.capabilities.http_get_hosts[..i].contains(h) {
                return Err(ManifestError::InvalidHost);
            }
        }
        match (&self.signature_ed25519_b64, &self.signer_pubkey_ed25519_b64) {
            (None, None) => {}
            (Some(sig), Some(pk)) => {
                let sig_ok = B64.decode(sig).is_ok_and(|b| b.len() == 64);
                let pk_ok = B64.decode(pk).is_ok_and(|b| b.len() == 32);
                if !(sig_ok && pk_ok) {
                    return Err(ManifestError::InvalidSignatureFields);
                }
            }
            _ => return Err(ManifestError::InvalidSignatureFields),
        }
        Ok(())
    }

    /// Canonical bytes covered by the Ed25519 signature: a domain tag plus every manifest field
    /// except the two signature fields, with `hooks` and `http_get_hosts` sorted so reordering
    /// cannot change meaning. Field order is the declaration order of [`SignedView`].
    ///
    /// # Errors
    /// [`ManifestError::Malformed`] if serialisation fails (never for validated manifests).
    pub fn canonical_signed_bytes(&self) -> Result<Vec<u8>, ManifestError> {
        let mut hooks: Vec<&str> = self.hooks.iter().map(|h| h.as_str()).collect();
        hooks.sort_unstable();
        let mut hosts: Vec<&str> = self
            .capabilities
            .http_get_hosts
            .iter()
            .map(String::as_str)
            .collect();
        hosts.sort_unstable();
        let view = SignedView {
            domain: "downdeck-plugin-manifest-v1",
            schema: self.schema,
            id: &self.id,
            name: &self.name,
            version: &self.version,
            description: &self.description,
            author: &self.author,
            wasm_file: &self.wasm_file,
            wasm_sha256: &self.wasm_sha256,
            hooks,
            http_get_hosts: hosts,
            read_completed_metadata: self.capabilities.read_completed_metadata,
        };
        serde_json::to_vec(&view).map_err(|_| ManifestError::Malformed)
    }

    /// Whether `hook` is declared.
    #[must_use]
    pub fn has_hook(&self, hook: Hook) -> bool {
        self.hooks.contains(&hook)
    }
}

#[derive(Serialize)]
struct SignedView<'a> {
    domain: &'static str,
    schema: u32,
    id: &'a str,
    name: &'a str,
    version: &'a str,
    description: &'a str,
    author: &'a str,
    wasm_file: &'a str,
    wasm_sha256: &'a str,
    hooks: Vec<&'a str>,
    http_get_hosts: Vec<&'a str>,
    read_completed_metadata: bool,
}

/// `[a-z0-9][a-z0-9._-]{1,63}` (2..=64 chars).
pub fn validate_id(id: &str) -> Result<(), ManifestError> {
    let b = id.as_bytes();
    let ok = (2..=64).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-'))
        && !id.contains("..")
        // Reserved: collides with the static `POST /v1/plugins/install` route.
        && id != "install";
    if ok {
        Ok(())
    } else {
        Err(ManifestError::InvalidId)
    }
}

fn validate_text(s: &str, max: usize, allow_empty: bool) -> Result<(), ManifestError> {
    if (s.is_empty() && !allow_empty) || s.len() > max || s.chars().any(char::is_control) {
        return Err(ManifestError::InvalidText);
    }
    Ok(())
}

/// Strict `MAJOR.MINOR.PATCH` (decimal, no leading zeros except `0`).
pub fn validate_version(v: &str) -> Result<(), ManifestError> {
    parse_version(v)
        .map(|_| ())
        .ok_or(ManifestError::InvalidVersion)
}

/// Parses `MAJOR.MINOR.PATCH` for monotonicity checks.
#[must_use]
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.split('.');
    let mut next = || {
        let p = it.next()?;
        if p.is_empty() || p.len() > 9 || (p.len() > 1 && p.starts_with('0')) {
            return None;
        }
        if !p.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        p.parse::<u64>().ok()
    };
    let t = (next()?, next()?, next()?);
    if it.next().is_some() { None } else { Some(t) }
}

/// Safe single filename ending in `.wasm`.
pub fn validate_wasm_file(f: &str) -> Result<(), ManifestError> {
    let ok = (6..=64).contains(&f.len())
        && std::path::Path::new(f).extension() == Some(std::ffi::OsStr::new("wasm"))
        && !f.starts_with('.')
        && !f.contains("..")
        && f.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(ManifestError::InvalidWasmFile)
    }
}

/// 64 lowercase hex characters.
pub fn validate_sha256_hex(h: &str) -> Result<(), ManifestError> {
    if h.len() == 64 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(ManifestError::InvalidHash)
    }
}

/// Top-level labels that only ever name local or private networks.
const FORBIDDEN_SUFFIXES: &[&str] = &[
    "localhost",
    "local",
    "internal",
    "intranet",
    "lan",
    "home",
    "corp",
    "private",
    "localdomain",
    "arpa",
    "onion",
];

/// Exact public-looking hostname: lowercase LDH labels, `>= 2` labels, a non-numeric TLD, no
/// wildcard, no IP literal (including `127.1` / hex / octal / decimal tricks), no ports, no
/// loopback/private/internal suffixes.
pub fn validate_host(h: &str) -> Result<(), ManifestError> {
    let bad = Err(ManifestError::InvalidHost);
    if h.is_empty() || h.len() > 253 || h.parse::<std::net::IpAddr>().is_ok() {
        return bad;
    }
    let labels: Vec<&str> = h.split('.').collect();
    if labels.len() < 2 {
        return bad;
    }
    for l in &labels {
        let b = l.as_bytes();
        let ok = (1..=63).contains(&b.len())
            && b.iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
            && b[0] != b'-'
            && b[b.len() - 1] != b'-';
        if !ok {
            return bad;
        }
    }
    // Numeric / hex-looking final label means an IPv4 spelling (`127.1`, `0x7f.1`, `1.2.3.4`).
    let tld = labels[labels.len() - 1];
    if tld.bytes().all(|c| c.is_ascii_digit()) || tld.starts_with("0x") {
        return bad;
    }
    if FORBIDDEN_SUFFIXES.contains(&tld) {
        return bad;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> serde_json::Value {
        serde_json::json!({
            "schema": 1, "id": "example-extractor", "name": "Ex", "version": "1.0.0",
            "description": "d", "author": "a", "wasm_file": "plugin.wasm",
            "wasm_sha256": "0".repeat(64), "hooks": ["extract"],
            "capabilities": { "http_get_hosts": ["cdn.example.test"], "read_completed_metadata": false }
        })
    }

    fn parse(v: &serde_json::Value) -> Result<Manifest, ManifestError> {
        Manifest::parse(v.to_string().as_bytes())
    }

    #[test]
    fn valid_manifest_parses() {
        assert!(parse(&base()).is_ok());
    }

    #[test]
    fn rejects_bad_fields() {
        let mut v = base();
        v["id"] = "../x".into();
        assert_eq!(parse(&v), Err(ManifestError::InvalidId));
        for f in [
            "a/b.wasm",
            "a\\b.wasm",
            "..wasm",
            "c:x.wasm",
            ".hidden.wasm",
            "x.exe",
            "a b.wasm",
        ] {
            let mut v = base();
            v["wasm_file"] = f.into();
            assert_eq!(parse(&v), Err(ManifestError::InvalidWasmFile), "{f}");
        }
        let mut v = base();
        v["wasm_sha256"] = "ABC".into();
        assert_eq!(parse(&v), Err(ManifestError::InvalidHash));
        let mut v = base();
        v["hooks"] = serde_json::json!([]);
        assert_eq!(parse(&v), Err(ManifestError::InvalidHooks));
        let mut v = base();
        v["extra"] = 1.into();
        assert_eq!(parse(&v), Err(ManifestError::Malformed));
    }

    #[test]
    fn host_allowlist_rules() {
        for h in [
            "*",
            "*.example.test",
            "127.0.0.1",
            "::1",
            "169.254.169.254",
            "127.1",
            "0x7f.1",
            "2130706433",
            "localhost",
            "a.localhost",
            "nas.local",
            "x.internal",
            "Example.test",
            "exa mple.test",
            "single",
            "a..b.test",
            "-a.test",
            "host.test:8080",
            "a.b.0",
        ] {
            assert!(validate_host(h).is_err(), "{h}");
        }
        for h in ["cdn.example.test", "a-b.example.org", "x1.y2.example.co"] {
            assert!(validate_host(h).is_ok(), "{h}");
        }
        let mut v = base();
        v["capabilities"]["http_get_hosts"] = serde_json::Value::Array(
            (0..17)
                .map(|i| format!("h{i}.example.test").into())
                .collect(),
        );
        assert_eq!(parse(&v), Err(ManifestError::TooManyHosts));
    }

    #[test]
    fn signature_fields_are_all_or_nothing_and_sized() {
        let mut v = base();
        v["signature_ed25519_b64"] = B64.encode([0u8; 64]).into();
        assert_eq!(parse(&v), Err(ManifestError::InvalidSignatureFields));
        v["signer_pubkey_ed25519_b64"] = B64.encode([0u8; 32]).into();
        assert!(parse(&v).is_ok());
        v["signer_pubkey_ed25519_b64"] = B64.encode([0u8; 31]).into();
        assert_eq!(parse(&v), Err(ManifestError::InvalidSignatureFields));
    }

    #[test]
    fn version_parsing() {
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        for v in ["1.2", "1.2.3.4", "01.2.3", "1.2.x", "", "1..3", "-1.0.0"] {
            assert!(parse_version(v).is_none(), "{v}");
        }
    }

    #[test]
    fn canonical_bytes_ignore_order_and_signature() {
        let a = parse(&base()).unwrap();
        let mut b = a.clone();
        b.signature_ed25519_b64 = Some("x".into());
        assert_eq!(a.canonical_signed_bytes(), b.canonical_signed_bytes());
        let mut c = a.clone();
        c.capabilities.read_completed_metadata = true;
        assert_ne!(a.canonical_signed_bytes(), c.canonical_signed_bytes());
    }

    #[test]
    fn oversized_manifest_rejected() {
        assert_eq!(
            Manifest::parse(&vec![b' '; MAX_MANIFEST_BYTES + 1]),
            Err(ManifestError::TooLarge)
        );
    }
}
