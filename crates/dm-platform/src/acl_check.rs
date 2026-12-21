//! Pure (cross-platform, no FFI) evaluation of a Windows DACL in SDDL form.
//!
//! Used by [`crate::file_is_owner_only`] so the policy is unit-tested on every CI OS even though
//! only Windows can produce real SDDL strings.

/// Well-known SDDL aliases that are allowed on an "owner-only" secret file: `SY` (LocalSystem),
/// `BA` (BUILTIN\Administrators), `OW` (Owner Rights) and `CO` (Creator Owner).
const ALLOWED_ALIASES: &[&str] = &["SY", "BA", "OW", "CO"];
/// Numeric forms of the well-known SIDs above.
const ALLOWED_SIDS: &[&str] = &["S-1-5-18", "S-1-5-32-544", "S-1-3-4", "S-1-3-0"];

/// Returns `true` iff every *allow* ACE of the DACL in `sddl` names `user_sid`, `SYSTEM`,
/// `Administrators`, `Owner Rights` or `Creator Owner` (deny, audit and label ACEs are ignored).
///
/// Anything else (`WD` Everyone, `AU` Authenticated Users, `BU` Users, other SIDs, malformed
/// ACEs) makes the file **not** owner-only. A descriptor without a DACL section is rejected
/// (a NULL DACL grants everyone full access).
#[must_use]
pub fn sddl_dacl_is_owner_only(sddl: &str, user_sid: &str) -> bool {
    let Some(start) = sddl.find("D:") else {
        return false;
    };
    let after = &sddl[start + 2..];
    // The DACL section ends at the SACL marker (if any).
    let dacl = after.find("S:").map_or(after, |end| &after[..end]);
    let mut rest = dacl;
    let mut saw_ace = false;
    while let Some(open) = rest.find('(') {
        let Some(close) = rest[open..].find(')') else {
            return false;
        };
        let ace = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let fields: Vec<&str> = ace.split(';').collect();
        if fields.len() < 6 {
            return false;
        }
        let ace_type = fields[0];
        // Only ACE types that GRANT access need a trustee check.
        if !matches!(ace_type, "A" | "OA" | "XA" | "ZA") {
            continue;
        }
        saw_ace = true;
        let trustee = fields[5].trim();
        // Windows abbreviates the built-in local Administrator RID (`-500`) as `LA` in SDDL.
        let is_local_admin_self = trustee.eq_ignore_ascii_case("LA") && user_sid.ends_with("-500");
        let ok = trustee.eq_ignore_ascii_case(user_sid)
            || is_local_admin_self
            || ALLOWED_ALIASES
                .iter()
                .any(|a| trustee.eq_ignore_ascii_case(a))
            || ALLOWED_SIDS.iter().any(|a| trustee.eq_ignore_ascii_case(a));
        if !ok {
            return false;
        }
    }
    // An empty DACL denies everybody, which is safe (but unusable); a DACL with zero allow ACEs
    // is therefore "owner-only" vacuously.
    let _ = saw_ace;
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const ME: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";

    #[test]
    fn default_profile_acl_is_owner_only() {
        let sddl = format!("D:PAI(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{ME})");
        assert!(sddl_dacl_is_owner_only(&sddl, ME));
    }

    #[test]
    fn user_only_sddl_written_by_dm_platform_is_owner_only() {
        assert!(sddl_dacl_is_owner_only(&format!("D:(A;;GA;;;{ME})"), ME));
        assert!(sddl_dacl_is_owner_only(
            &format!("D:P(A;;GA;;;{ME})S:(ML;;NW;;;LW)"),
            ME
        ));
    }

    #[test]
    fn everyone_users_authenticated_and_foreign_sids_are_not_owner_only() {
        for trustee in [
            "WD",
            "AU",
            "BU",
            "IU",
            "S-1-5-21-9-9-9-1002",
            "S-1-1-0",
            "NS",
            "LS",
        ] {
            let sddl = format!("D:PAI(A;;FA;;;SY)(A;;FA;;;{ME})(A;;FR;;;{trustee})");
            assert!(!sddl_dacl_is_owner_only(&sddl, ME), "{trustee}");
        }
    }

    #[test]
    fn deny_and_audit_aces_are_ignored() {
        let sddl = format!("D:(D;;FA;;;WD)(A;;FA;;;{ME})S:(AU;SA;FA;;;WD)");
        assert!(sddl_dacl_is_owner_only(&sddl, ME));
    }

    #[test]
    fn inherited_ace_flags_are_parsed() {
        let sddl = format!("D:AI(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;FA;;;{ME})(A;ID;0x1200a9;;;BU)");
        assert!(!sddl_dacl_is_owner_only(&sddl, ME));
    }

    #[test]
    fn missing_dacl_or_malformed_ace_is_rejected() {
        assert!(!sddl_dacl_is_owner_only("O:BAG:BA", ME));
        assert!(!sddl_dacl_is_owner_only("D:(A;;FA;;;SY", ME));
        assert!(!sddl_dacl_is_owner_only("D:(A;;FA)", ME));
    }

    #[test]
    fn secret_file_written_by_this_crate_reports_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key.pem");
        crate::write_secret_file_user_only(&path, b"secret").unwrap();
        let ok = crate::file_is_owner_only(&path).unwrap();
        #[cfg(windows)]
        assert!(
            ok,
            "expected owner-only DACL for user={}, got sddl={}",
            crate::windows::current_user_sid_string().unwrap_or_default(),
            crate::windows::file_dacl_sddl(&path).unwrap_or_default()
        );
        #[cfg(not(windows))]
        assert!(ok);
        assert!(crate::file_is_owner_only(&dir.path().join("missing.pem")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn group_or_world_readable_file_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key.pem");
        std::fs::write(&path, b"x").unwrap();
        for mode in [0o640, 0o604, 0o644, 0o660] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            assert!(!crate::file_is_owner_only(&path).unwrap(), "{mode:o}");
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(crate::file_is_owner_only(&path).unwrap());
    }

    #[test]
    fn case_insensitive_user_sid() {
        assert!(sddl_dacl_is_owner_only(
            &format!("D:(A;;FA;;;{})", ME.to_lowercase()),
            ME
        ));
    }

    #[test]
    fn la_alias_matches_only_local_admin_rid_500() {
        let admin_sid = "S-1-5-21-550492585-2127130952-1759354641-500";
        assert!(sddl_dacl_is_owner_only("D:P(A;;FA;;;LA)", admin_sid));
        assert!(!sddl_dacl_is_owner_only("D:P(A;;FA;;;LA)", ME));
    }
}
