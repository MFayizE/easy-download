//! Caller verification (defence in depth; the browser already enforces `allowed_origins` /
//! `allowed_extensions` before launching the host). Runs **before any stdin read**.
//!
//! * Chromium: exactly one non-flag argument equal to `chrome-extension://<id>/` with `<id>` in the
//!   compiled-in allowlist; `--parent-window=<decimal digits>` (Windows) is tolerated once, in any
//!   position.
//! * Firefox: exactly two non-flag arguments: an existing `.json` path and the gecko ID.
//! * Anything else (missing, unknown, multiple, extra flags) is refused.

use crate::ids::{self, FIREFOX_GECKO_ID};

/// Which kind of browser launched the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    Chromium { id: String },
    Firefox,
}

/// Why verification failed. The process exits `3` for every variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CallerError {
    #[error("no caller identity argument")]
    Missing,
    #[error("malformed caller arguments")]
    Invalid,
    #[error("unknown extension identity")]
    Unknown,
    #[error("multiple caller identities")]
    Multiple,
}

/// The identities a build accepts.
#[derive(Debug, Clone)]
pub struct AllowList {
    pub chromium: Vec<String>,
    pub gecko: String,
}

impl AllowList {
    /// The allowlist compiled into this binary (production IDs, plus dev IDs only when compiled in).
    #[must_use]
    pub fn compiled() -> Self {
        Self {
            chromium: ids::compiled_chromium_ids()
                .into_iter()
                .map(str::to_owned)
                .collect(),
            gecko: FIREFOX_GECKO_ID.to_owned(),
        }
    }
}

const ORIGIN_PREFIX: &str = "chrome-extension://";
const PARENT_WINDOW_PREFIX: &str = "--parent-window=";

fn parent_window_ok(arg: &str) -> bool {
    arg.strip_prefix(PARENT_WINDOW_PREFIX)
        .is_some_and(|v| !v.is_empty() && v.len() <= 20 && v.bytes().all(|b| b.is_ascii_digit()))
}

/// Extracts the extension ID from `chrome-extension://<32 a-p>/`.
fn origin_id(arg: &str) -> Option<&str> {
    let id = arg.strip_prefix(ORIGIN_PREFIX)?.strip_suffix('/')?;
    ids::is_valid_chromium_id(id).then_some(id)
}

/// Verifies `args` (= `argv[1..]`). `json_exists` is injected so tests need no filesystem.
pub fn verify_caller(
    args: &[String],
    allow: &AllowList,
    json_exists: impl Fn(&str) -> bool,
) -> Result<Caller, CallerError> {
    let mut parent_windows = 0usize;
    let mut positional: Vec<&str> = Vec::new();
    for arg in args {
        if arg.starts_with('-') {
            if parent_window_ok(arg) {
                parent_windows += 1;
            } else {
                return Err(CallerError::Invalid);
            }
        } else {
            positional.push(arg);
        }
    }
    if parent_windows > 1 {
        return Err(CallerError::Invalid);
    }
    let Some(first) = positional.first().copied() else {
        return Err(CallerError::Missing);
    };

    if first.starts_with(ORIGIN_PREFIX) {
        if positional.len() > 1 {
            return Err(CallerError::Multiple);
        }
        let id = origin_id(first).ok_or(CallerError::Invalid)?;
        return if allow.chromium.iter().any(|a| a == id) {
            Ok(Caller::Chromium { id: id.to_owned() })
        } else {
            Err(CallerError::Unknown)
        };
    }

    // Firefox form: <manifest.json> <gecko-id>; Firefox never passes `--parent-window`.
    if parent_windows != 0 || positional.len() != 2 {
        return Err(if positional.len() > 2 {
            CallerError::Multiple
        } else {
            CallerError::Invalid
        });
    }
    let (manifest, gecko) = (positional[0], positional[1]);
    if !std::path::Path::new(manifest)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        || !json_exists(manifest)
    {
        return Err(CallerError::Invalid);
    }
    if gecko == allow.gecko {
        Ok(Caller::Firefox)
    } else {
        Err(CallerError::Unknown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "abcdefghijklmnopabcdefghijklmnop";
    const OTHER: &str = "ponmlkjihgfedcbaponmlkjihgfedcba";

    fn allow() -> AllowList {
        AllowList {
            chromium: vec![GOOD.to_owned()],
            gecko: FIREFOX_GECKO_ID.to_owned(),
        }
    }
    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }
    fn exists(_: &str) -> bool {
        true
    }
    fn missing(_: &str) -> bool {
        false
    }
    fn origin(id: &str) -> String {
        format!("chrome-extension://{id}/")
    }

    #[test]
    fn chromium_accepts_exactly_one_allowed_origin() {
        assert_eq!(
            verify_caller(&args(&[&origin(GOOD)]), &allow(), exists),
            Ok(Caller::Chromium {
                id: GOOD.to_owned()
            })
        );
    }

    #[test]
    fn parent_window_is_tolerated_in_any_position_but_only_once() {
        let o = origin(GOOD);
        assert!(verify_caller(&args(&[&o, "--parent-window=0"]), &allow(), exists).is_ok());
        assert!(verify_caller(&args(&["--parent-window=123456", &o]), &allow(), exists).is_ok());
        assert_eq!(
            verify_caller(
                &args(&[&o, "--parent-window=0", "--parent-window=1"]),
                &allow(),
                exists
            ),
            Err(CallerError::Invalid)
        );
        for bad in [
            "--parent-window=",
            "--parent-window=abc",
            "--parent-window=1 2",
            "--parent-window=-1",
            "--parent-window=123456789012345678901",
        ] {
            assert_eq!(
                verify_caller(&args(&[&o, bad]), &allow(), exists),
                Err(CallerError::Invalid),
                "{bad}"
            );
        }
    }

    #[test]
    fn missing_unknown_multiple_and_extra_are_refused() {
        assert_eq!(
            verify_caller(&[], &allow(), exists),
            Err(CallerError::Missing)
        );
        assert_eq!(
            verify_caller(&args(&["--parent-window=0"]), &allow(), exists),
            Err(CallerError::Missing)
        );
        assert_eq!(
            verify_caller(&args(&[&origin(OTHER)]), &allow(), exists),
            Err(CallerError::Unknown)
        );
        assert_eq!(
            verify_caller(&args(&[&origin(GOOD), &origin(GOOD)]), &allow(), exists),
            Err(CallerError::Multiple)
        );
        assert_eq!(
            verify_caller(&args(&[&origin(GOOD), &origin(OTHER)]), &allow(), exists),
            Err(CallerError::Multiple)
        );
        assert_eq!(
            verify_caller(&args(&[&origin(GOOD), "extra"]), &allow(), exists),
            Err(CallerError::Multiple)
        );
        assert_eq!(
            verify_caller(&args(&[&origin(GOOD), "--help"]), &allow(), exists),
            Err(CallerError::Invalid)
        );
        assert_eq!(
            verify_caller(&args(&["-x", &origin(GOOD)]), &allow(), exists),
            Err(CallerError::Invalid)
        );
    }

    #[test]
    fn malformed_origins_are_refused() {
        for bad in [
            "chrome-extension://abc/",
            &format!("chrome-extension://{GOOD}"), // no trailing slash
            &format!("chrome-extension://{GOOD}/path"),
            &format!("chrome-extension://{GOOD}//"),
            &format!("CHROME-EXTENSION://{GOOD}/"),
            &format!("chrome-extension://{}/", GOOD.to_uppercase()),
            &format!("moz-extension://{GOOD}/"),
            &format!("https://{GOOD}/"),
        ] {
            assert!(
                verify_caller(&args(&[bad]), &allow(), exists).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn firefox_form_requires_json_path_and_exact_gecko_id() {
        let a = args(&[
            "/home/u/.mozilla/native-messaging-hosts/io.github.mfayize.downdeck.native_host.json",
            FIREFOX_GECKO_ID,
        ]);
        assert_eq!(verify_caller(&a, &allow(), exists), Ok(Caller::Firefox));
        assert_eq!(
            verify_caller(&a, &allow(), missing),
            Err(CallerError::Invalid)
        );
        assert_eq!(
            verify_caller(&args(&["m.json", "other@example.org"]), &allow(), exists),
            Err(CallerError::Unknown)
        );
        assert_eq!(
            verify_caller(&args(&["m.txt", FIREFOX_GECKO_ID]), &allow(), exists),
            Err(CallerError::Invalid)
        );
        assert_eq!(
            verify_caller(&args(&["m.json"]), &allow(), exists),
            Err(CallerError::Invalid)
        );
        assert_eq!(
            verify_caller(&args(&["m.json", FIREFOX_GECKO_ID, "x"]), &allow(), exists),
            Err(CallerError::Multiple)
        );
        assert_eq!(
            verify_caller(
                &args(&["m.json", FIREFOX_GECKO_ID, "--parent-window=0"]),
                &allow(),
                exists
            ),
            Err(CallerError::Invalid)
        );
        assert_eq!(
            verify_caller(&args(&["m.JSON", FIREFOX_GECKO_ID]), &allow(), exists),
            Ok(Caller::Firefox)
        );
    }

    #[test]
    fn chromium_origin_never_matches_gecko_list_and_vice_versa() {
        assert_eq!(
            verify_caller(&args(&[FIREFOX_GECKO_ID]), &allow(), exists),
            Err(CallerError::Invalid)
        );
    }

    #[cfg(any(debug_assertions, feature = "dev-extension-ids"))]
    #[test]
    fn compiled_allowlist_contains_the_dev_id_only_when_compiled_in() {
        let l = AllowList::compiled();
        assert!(
            l.chromium
                .iter()
                .any(|i| ids::DEV_EXTENSION_IDS.contains(&i.as_str()))
        );
        let o = origin(ids::DEV_EXTENSION_IDS[0]);
        assert!(verify_caller(&args(&[&o]), &l, exists).is_ok());
    }

    #[cfg(not(any(debug_assertions, feature = "dev-extension-ids")))]
    #[test]
    fn release_allowlist_has_no_dev_ids_and_accepts_the_extension_of_the_application() {
        let l = AllowList::compiled();
        assert_eq!(
            l.chromium.len(),
            ids::PRODUCTION_CHROMIUM_IDS.len() + ids::MANUAL_EXTENSION_IDS.len()
        );
        let manual = origin(ids::MANUAL_EXTENSION_IDS[0]);
        assert!(verify_caller(&args(&[&manual]), &l, exists).is_ok());
        assert_eq!(
            verify_caller(&args(&[&origin(GOOD)]), &l, exists),
            Err(CallerError::Unknown)
        );
    }
}
