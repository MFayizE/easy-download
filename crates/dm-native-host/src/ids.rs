//! Compiled-in extension identities the host accepts.
//!
//! * Firefox: the fixed gecko ID (Architect decision Q1).
//! * Chromium: **production** Chrome Web Store / Edge Add-ons IDs are added here only when the
//!   listings exist (no placeholders). The **manual** ID belongs to the copy of the extension that the
//!   application carries, for browsers without a listing. Development IDs are attribute-gated so the string is
//!   physically absent from release (`dist`) binaries.

/// Firefox add-on ID declared in the extension manifest (`browser_specific_settings.gecko.id`).
pub const FIREFOX_GECKO_ID: &str = "downdeck@mfayize.github.io";

/// Production Chromium-family extension IDs (Chrome Web Store, Edge Add-ons). Empty until the
/// store listings are created.
pub const PRODUCTION_CHROMIUM_IDS: &[&str] = &[];

/// ID of the extension that the application carries and the user adds by hand. It is derived from
/// `apps/extension/manual/manual-public-key.txt` like the development ID, and its private half was
/// discarded as well. The key is public, so another extension can only take this ID when somebody adds it
/// by hand in the developer mode of the browser. The same is true for the ID of every store listing.
pub const MANUAL_EXTENSION_IDS: &[&str] = &["jobmpfdelbchaaeidnfnjblkefiocghe"];

/// Development extension ID derived from the *public* dev key committed at
/// `apps/extension/dev/dev-public-key.txt` (SHA-256 of the DER SubjectPublicKeyInfo, first 16
/// bytes, hex digits mapped to `a`–`p`). The private half was discarded. Only compiled with
/// `debug_assertions` or feature `dev-extension-ids`.
#[cfg(any(debug_assertions, feature = "dev-extension-ids"))]
pub const DEV_EXTENSION_IDS: &[&str] = &["hcmpakifffgclonoljanhkdlilldcknd"];

/// Native Messaging host name registered with the browsers.
pub const HOST_NAME: &str = "io.github.mfayize.downdeck.native_host";

/// `true` iff `id` is a well-formed Chromium extension ID (32 characters, `a`–`p`).
#[must_use]
pub fn is_valid_chromium_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// All Chromium IDs this build accepts (production, manual, and dev when compiled in).
#[must_use]
pub fn compiled_chromium_ids() -> Vec<&'static str> {
    #[allow(unused_mut)]
    let mut ids: Vec<&'static str> = [PRODUCTION_CHROMIUM_IDS, MANUAL_EXTENSION_IDS].concat();
    #[cfg(any(debug_assertions, feature = "dev-extension-ids"))]
    ids.extend_from_slice(DEV_EXTENSION_IDS);
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_ids_are_well_formed() {
        for id in PRODUCTION_CHROMIUM_IDS.iter().chain(MANUAL_EXTENSION_IDS) {
            assert!(is_valid_chromium_id(id), "{id}");
        }
    }

    #[test]
    fn id_format_rules() {
        assert!(is_valid_chromium_id("abcdefghijklmnopabcdefghijklmnop"));
        assert!(!is_valid_chromium_id("abcdefghijklmnopabcdefghijklmnoq")); // q out of range
        assert!(!is_valid_chromium_id("abcdefghijklmnopabcdefghijklmno")); // 31 chars
        assert!(!is_valid_chromium_id("ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP"));
        assert!(!is_valid_chromium_id(""));
    }

    #[cfg(any(debug_assertions, feature = "dev-extension-ids"))]
    #[test]
    fn dev_ids_are_well_formed() {
        for id in DEV_EXTENSION_IDS {
            assert!(is_valid_chromium_id(id), "{id}");
        }
        assert!(compiled_chromium_ids().len() >= DEV_EXTENSION_IDS.len());
    }

    #[test]
    fn host_name_matches_both_browser_regexes() {
        // Chrome: lowercase alnum, underscore, dot; no leading/trailing/double dot.
        assert!(
            HOST_NAME
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
        );
        assert!(
            !HOST_NAME.starts_with('.') && !HOST_NAME.ends_with('.') && !HOST_NAME.contains("..")
        );
    }
}
