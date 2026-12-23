//! Deny-by-default static route policy (design §6): `(METHOD, route template) -> RouteClass`.
//!
//! A route absent from [`classify`] is unreachable on the remote listener. The completeness test in
//! `crate::server` walks every route the routers register and fails if one lacks a row (and the
//! reverse), so adding an endpoint without a deliberate classification breaks the build.

use dm_protocol::v1::RemoteScope;

/// Exposure class of one route on the remote listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteClass {
    /// No credential required (login); rate-limited and Origin-checked by its handler.
    Public,
    /// Needs scope `read` or higher.
    Read,
    /// Needs scope `control` or higher.
    Control,
    /// Needs scope `admin` AND the daemon started with `--remote-admin`.
    Admin,
    /// Never served on the remote listener.
    LocalOnly,
}

impl RouteClass {
    /// Minimum key scope needed (`None` for public / local-only).
    #[must_use]
    pub const fn required_scope(self) -> Option<RemoteScope> {
        match self {
            Self::Read => Some(RemoteScope::Read),
            Self::Control => Some(RemoteScope::Control),
            Self::Admin => Some(RemoteScope::Admin),
            Self::Public | Self::LocalOnly => None,
        }
    }
}

/// Classifies `(method, matched route template)`; `None` => not served remotely.
#[must_use]
#[allow(clippy::match_same_arms)] // rows are grouped by exposure class on purpose
pub fn classify(method: &str, template: &str) -> Option<RouteClass> {
    use RouteClass::{Admin, Control, LocalOnly, Public, Read};
    Some(match (method, template) {
        // ---- authentication ----
        ("POST", "/v1/auth/session") => Public,
        ("GET" | "DELETE", "/v1/auth/session") => Read,
        // ---- read ----
        ("GET", "/v1/health" | "/v1/stats" | "/v1/downloads" | "/v1/downloads/{id}") => Read,
        ("GET", "/v1/downloads/{id}/peers" | "/v1/downloads/{id}/diagnostics") => Read,
        // The source address in it has no user information, query or fragment.
        ("GET", "/v1/downloads/{id}/receipt") => Read,
        // Remote callers see only folders inside `--remote-dest-root`.
        ("GET", "/v1/folders/recent") => Read,
        ("GET", "/v1/history/search" | "/v1/rules" | "/v1/schedule" | "/v1/settings") => Read,
        ("GET", "/v1/sidecars" | "/v1/events") => Read,
        ("POST", "/v1/rules/test") => Read,
        // ---- control ----
        ("POST", "/v1/downloads" | "/v1/protocols/metalink" | "/v1/protocols/torrent") => Control,
        (
            "POST",
            "/v1/downloads/{id}/pause"
            | "/v1/downloads/{id}/resume"
            | "/v1/downloads/{id}/cancel"
            | "/v1/downloads/{id}/refresh"
            | "/v1/downloads/{id}/verify"
            | "/v1/downloads/{id}/extract"
            | "/v1/downloads/pause-all"
            | "/v1/downloads/resume-all",
        ) => Control,
        ("DELETE", "/v1/downloads/{id}") => Control,
        // The native engine starts no process, and every request it makes is policed by `dm-net`.
        ("POST", "/v1/streams/inspect" | "/v1/streams") => Control,
        // ---- admin (only with --remote-admin) ----
        // Both run `yt-dlp`, whose redirects the daemon cannot police.
        ("POST", "/v1/media/inspect" | "/v1/media/enqueue") => Admin,
        (
            "PUT",
            "/v1/settings" | "/v1/schedule" | "/v1/postproc/settings" | "/v1/network/settings",
        ) => Admin,
        ("POST", "/v1/rules") => Admin,
        ("PUT" | "DELETE", "/v1/rules/{id}") => Admin,
        ("POST", "/v1/downloads/{id}/relink") => Admin,
        ("DELETE", "/v1/sidecars/{name}") => Admin,
        ("GET", "/v1/postproc/settings" | "/v1/network/settings" | "/v1/network/interfaces") => {
            Admin
        }
        // ---- local-only (never routed remotely) ----
        (
            "POST",
            "/v1/sidecars/{name}/approve-path"
            | "/v1/sidecars/{name}/check-update"
            | "/v1/sidecars/{name}/rollback"
            | "/v1/downloads/{id}/preview"
            | "/v1/power-action",
        ) => LocalOnly,
        ("POST" | "DELETE", "/v1/vault/{kind}") => LocalOnly,
        // Installing runs a caller-named binary; a pinned host key receives the vault password.
        ("POST", "/v1/sidecars/{name}/install" | "/v1/sftp/approve-host-key") => LocalOnly,
        ("POST", "/v1/daemon/shutdown") => LocalOnly,
        ("GET" | "POST", "/v1/remote/keys") => LocalOnly,
        ("DELETE", "/v1/remote/keys/{id8}") => LocalOnly,
        // Saved remotes name other machines and hold credentials; a hand-off uses one.
        ("GET" | "POST", "/v1/remotes") => LocalOnly,
        ("DELETE", "/v1/remotes/{id}") => LocalOnly,
        ("POST", "/v1/downloads/{id}/handoff") => LocalOnly,
        // Which signatures count as valid is decided on the machine that uses the files.
        ("GET" | "POST", "/v1/signing-keys") => LocalOnly,
        ("DELETE", "/v1/signing-keys/{id}") => LocalOnly,
        // Installing/enabling code is a local-machine decision: never remote, even with admin.
        ("GET", "/v1/plugins") => LocalOnly,
        (
            "POST",
            "/v1/plugins/install"
            | "/v1/plugins/{id}/enable"
            | "/v1/plugins/{id}/disable"
            | "/v1/plugins/{id}/extract",
        ) => LocalOnly,
        ("DELETE", "/v1/plugins/{id}") => LocalOnly,
        _ => return None,
    })
}

/// Every `(method, template)` row [`classify`] knows, for the reverse completeness check.
pub const POLICY_ROWS: &[(&str, &str)] = &[
    ("POST", "/v1/auth/session"),
    ("GET", "/v1/auth/session"),
    ("DELETE", "/v1/auth/session"),
    ("GET", "/v1/health"),
    ("GET", "/v1/stats"),
    ("GET", "/v1/downloads"),
    ("GET", "/v1/downloads/{id}"),
    ("GET", "/v1/downloads/{id}/peers"),
    ("GET", "/v1/downloads/{id}/diagnostics"),
    ("GET", "/v1/downloads/{id}/receipt"),
    ("GET", "/v1/folders/recent"),
    ("GET", "/v1/history/search"),
    ("GET", "/v1/rules"),
    ("GET", "/v1/schedule"),
    ("GET", "/v1/settings"),
    ("GET", "/v1/sidecars"),
    ("GET", "/v1/events"),
    ("POST", "/v1/rules/test"),
    ("POST", "/v1/downloads"),
    ("POST", "/v1/protocols/metalink"),
    ("POST", "/v1/protocols/torrent"),
    ("POST", "/v1/media/inspect"),
    ("POST", "/v1/media/enqueue"),
    ("POST", "/v1/streams/inspect"),
    ("POST", "/v1/streams"),
    ("POST", "/v1/downloads/{id}/pause"),
    ("POST", "/v1/downloads/{id}/resume"),
    ("POST", "/v1/downloads/{id}/cancel"),
    ("POST", "/v1/downloads/{id}/refresh"),
    ("POST", "/v1/downloads/{id}/verify"),
    ("POST", "/v1/downloads/{id}/extract"),
    ("POST", "/v1/downloads/pause-all"),
    ("POST", "/v1/downloads/resume-all"),
    ("DELETE", "/v1/downloads/{id}"),
    ("PUT", "/v1/settings"),
    ("PUT", "/v1/schedule"),
    ("PUT", "/v1/postproc/settings"),
    ("PUT", "/v1/network/settings"),
    ("POST", "/v1/rules"),
    ("PUT", "/v1/rules/{id}"),
    ("DELETE", "/v1/rules/{id}"),
    ("POST", "/v1/downloads/{id}/relink"),
    ("DELETE", "/v1/sidecars/{name}"),
    ("POST", "/v1/sidecars/{name}/install"),
    ("GET", "/v1/postproc/settings"),
    ("GET", "/v1/network/settings"),
    ("GET", "/v1/network/interfaces"),
    ("POST", "/v1/sftp/approve-host-key"),
    ("POST", "/v1/sidecars/{name}/approve-path"),
    ("POST", "/v1/sidecars/{name}/check-update"),
    ("POST", "/v1/sidecars/{name}/rollback"),
    ("POST", "/v1/downloads/{id}/preview"),
    ("POST", "/v1/power-action"),
    ("POST", "/v1/vault/{kind}"),
    ("DELETE", "/v1/vault/{kind}"),
    ("POST", "/v1/daemon/shutdown"),
    ("GET", "/v1/remote/keys"),
    ("POST", "/v1/remote/keys"),
    ("DELETE", "/v1/remote/keys/{id8}"),
    ("GET", "/v1/remotes"),
    ("POST", "/v1/remotes"),
    ("DELETE", "/v1/remotes/{id}"),
    ("POST", "/v1/downloads/{id}/handoff"),
    ("GET", "/v1/signing-keys"),
    ("POST", "/v1/signing-keys"),
    ("DELETE", "/v1/signing-keys/{id}"),
    ("GET", "/v1/plugins"),
    ("POST", "/v1/plugins/install"),
    ("POST", "/v1/plugins/{id}/enable"),
    ("POST", "/v1/plugins/{id}/disable"),
    ("POST", "/v1/plugins/{id}/extract"),
    ("DELETE", "/v1/plugins/{id}"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_row_classifies_and_unknown_rows_do_not() {
        for (m, t) in POLICY_ROWS {
            assert!(classify(m, t).is_some(), "{m} {t}");
        }
        assert!(
            classify("GET", "/v1/vault/{kind}").is_none(),
            "vault readback has no row anywhere"
        );
        assert!(classify("GET", "/v1/unknown").is_none());
        assert!(classify("PATCH", "/v1/downloads").is_none());
    }

    #[test]
    fn spot_check_the_architect_approved_classes() {
        use RouteClass::{Admin, Control, LocalOnly, Public, Read};
        assert_eq!(classify("POST", "/v1/auth/session"), Some(Public));
        assert_eq!(classify("GET", "/v1/downloads"), Some(Read));
        assert_eq!(
            classify("POST", "/v1/downloads/{id}/refresh"),
            Some(Control)
        );
        assert_eq!(classify("DELETE", "/v1/rules/{id}"), Some(Admin));
        assert_eq!(classify("POST", "/v1/media/inspect"), Some(Admin));
        for path in ["/v1/sidecars/{name}/install", "/v1/sftp/approve-host-key"] {
            assert_eq!(classify("POST", path), Some(LocalOnly), "{path}");
        }
        assert_eq!(classify("POST", "/v1/media/enqueue"), Some(Admin));
        assert_eq!(classify("POST", "/v1/streams/inspect"), Some(Control));
        assert_eq!(classify("POST", "/v1/streams"), Some(Control));
        assert_eq!(POLICY_ROWS.len(), 72);
        for path in [
            "/v1/folders/recent",
            "/v1/downloads/{id}/diagnostics",
            "/v1/downloads/{id}/receipt",
        ] {
            assert_eq!(classify("GET", path), Some(Read), "{path}");
        }
        assert_eq!(classify("POST", "/v1/downloads/{id}/relink"), Some(Admin));
        assert_eq!(classify("GET", "/v1/postproc/settings"), Some(Admin));
        assert_eq!(classify("GET", "/v1/network/interfaces"), Some(Admin));
        for (m, t) in [
            ("POST", "/v1/power-action"),
            ("POST", "/v1/vault/{kind}"),
            ("DELETE", "/v1/vault/{kind}"),
            ("POST", "/v1/daemon/shutdown"),
            ("POST", "/v1/downloads/{id}/preview"),
            ("POST", "/v1/sidecars/{name}/approve-path"),
            ("POST", "/v1/sidecars/{name}/check-update"),
            ("POST", "/v1/sidecars/{name}/rollback"),
            ("GET", "/v1/remote/keys"),
            ("POST", "/v1/remote/keys"),
            ("DELETE", "/v1/remote/keys/{id8}"),
            ("GET", "/v1/remotes"),
            ("POST", "/v1/remotes"),
            ("DELETE", "/v1/remotes/{id}"),
            ("POST", "/v1/downloads/{id}/handoff"),
            ("GET", "/v1/signing-keys"),
            ("POST", "/v1/signing-keys"),
            ("DELETE", "/v1/signing-keys/{id}"),
            ("GET", "/v1/plugins"),
            ("POST", "/v1/plugins/install"),
            ("POST", "/v1/plugins/{id}/enable"),
            ("POST", "/v1/plugins/{id}/disable"),
            ("POST", "/v1/plugins/{id}/extract"),
            ("DELETE", "/v1/plugins/{id}"),
        ] {
            assert_eq!(classify(m, t), Some(LocalOnly), "{m} {t}");
        }
    }

    #[test]
    fn scope_ordering() {
        assert!(
            RemoteScope::Admin > RemoteScope::Control && RemoteScope::Control > RemoteScope::Read
        );
        assert_eq!(
            RouteClass::Control.required_scope(),
            Some(RemoteScope::Control)
        );
        assert_eq!(RouteClass::LocalOnly.required_scope(), None);
    }
}
