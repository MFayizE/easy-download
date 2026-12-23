//! The rules for request headers that a caller supplies, shared by the daemon and the `curl`
//! import.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::Redacted;

/// How many headers one request may carry.
pub const MAX_REQUEST_HEADERS: usize = 32;
/// Names and values together.
pub const MAX_REQUEST_HEADERS_TOTAL_BYTES: usize = 16 * 1024;

/// How much of a header name a message repeats. A name may be as long as all headers together.
const SHOWN_NAME_CHARS: usize = 64;

/// Why a set of headers is refused. Values never appear in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderProblem {
    TooMany,
    InvalidName,
    /// Names are compared without regard to case.
    Duplicate(String),
    /// The daemon sets this header itself.
    Disallowed(String),
    InvalidValue,
    TooLarge,
}

impl fmt::Display for HeaderProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany => write!(f, "too many request headers (max {MAX_REQUEST_HEADERS})"),
            Self::InvalidName => f.write_str("invalid HTTP header name"),
            Self::Duplicate(name) => {
                write!(
                    f,
                    "duplicate request header `{name:.SHOWN_NAME_CHARS$}` (case-insensitive)"
                )
            }
            Self::Disallowed(name) => {
                write!(f, "disallowed request header `{name:.SHOWN_NAME_CHARS$}`")
            }
            Self::InvalidValue => {
                f.write_str("invalid control or non-ASCII bytes in request header value")
            }
            Self::TooLarge => write!(
                f,
                "request headers exceed {MAX_REQUEST_HEADERS_TOTAL_BYTES} byte limit"
            ),
        }
    }
}

impl std::error::Error for HeaderProblem {}

/// Checks the number, size, names and values of caller-supplied request headers.
pub fn check_request_headers(
    headers: &BTreeMap<String, Redacted<String>>,
) -> Result<(), HeaderProblem> {
    if headers.len() > MAX_REQUEST_HEADERS {
        return Err(HeaderProblem::TooMany);
    }
    let mut seen = BTreeSet::new();
    let mut total_bytes = 0usize;
    for (name, value) in headers {
        if !is_header_name(name) {
            return Err(HeaderProblem::InvalidName);
        }
        let lower = name.to_ascii_lowercase();
        let disallowed = is_disallowed(&lower);
        if !seen.insert(lower) {
            return Err(HeaderProblem::Duplicate(name.clone()));
        }
        if disallowed {
            return Err(HeaderProblem::Disallowed(name.clone()));
        }
        let value = value.expose_secret();
        if !value
            .bytes()
            .all(|b| b == b'\t' || (0x20..=0x7e).contains(&b))
        {
            return Err(HeaderProblem::InvalidValue);
        }
        total_bytes = total_bytes
            .saturating_add(name.len())
            .saturating_add(value.len());
        if total_bytes > MAX_REQUEST_HEADERS_TOTAL_BYTES {
            return Err(HeaderProblem::TooLarge);
        }
    }
    Ok(())
}

/// Whether `name` is an RFC 9110 `token`.
#[must_use]
pub fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Headers that describe the connection or the byte range, which the daemon decides.
fn is_disallowed(lower: &str) -> bool {
    matches!(
        lower,
        "host"
            | "range"
            | "if-range"
            | "content-length"
            | "transfer-encoding"
            | "accept-encoding"
            | "connection"
            | "upgrade"
            | "te"
            | "expect"
    ) || lower.starts_with("proxy-")
}
