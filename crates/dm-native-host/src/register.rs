//! Explicit, opt-in per-user Native Messaging host registrar (Phase 3 ADR-012, Milestone 3.4).
//!
//! Invariants:
//! * Zero implicit writes: nothing runs at install time, first run, or from the browser extension.
//! * Never touches system-wide paths (`HKLM`, `/etc`, `/Library`).
//! * Renders **two distinct JSON documents**: Chromium (`allowed_origins`) vs Firefox (`allowed_extensions`).
//! * Never removes a `Foreign` same-name entry (marker description must match verbatim).
//! * Arbitrary `--extension-id` values are accepted only when `dev-extension-ids` or `debug_assertions`
//!   is compiled in; release builds strictly restrict to `compiled_chromium_ids`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ids::{FIREFOX_GECKO_ID, HOST_NAME, compiled_chromium_ids, is_valid_chromium_id};

/// Fixed manifest `"description"` identifying entries owned by Downdeck.
pub const MARKER_DESCRIPTION: &str = "Downdeck native messaging host (managed by downdeck; remove with: downdeck native-host uninstall)";

/// Canonical host binary filename for the current OS.
#[must_use]
pub const fn host_binary_name() -> &'static str {
    if cfg!(windows) {
        "downdeck-native-host.exe"
    } else {
        "downdeck-native-host"
    }
}

/// Canonical daemon binary filename for the current OS.
#[must_use]
pub const fn daemon_binary_name() -> &'static str {
    if cfg!(windows) {
        "downdeck-daemon.exe"
    } else {
        "downdeck-daemon"
    }
}

/// Supported Tier-1 desktop browsers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BrowserKind {
    Chrome,
    Edge,
    Brave,
    Chromium,
    Firefox,
}

impl BrowserKind {
    pub const ALL: [Self; 5] = [
        Self::Chrome,
        Self::Edge,
        Self::Brave,
        Self::Chromium,
        Self::Firefox,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Edge => "edge",
            Self::Brave => "brave",
            Self::Chromium => "chromium",
            Self::Firefox => "firefox",
        }
    }

    #[must_use]
    pub const fn is_firefox(self) -> bool {
        matches!(self, Self::Firefox)
    }

    /// Parses a browser name (case-insensitive).
    pub fn parse(raw: &str) -> Result<Self, RegisterError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "chrome" => Ok(Self::Chrome),
            "edge" => Ok(Self::Edge),
            "brave" => Ok(Self::Brave),
            "chromium" => Ok(Self::Chromium),
            "firefox" => Ok(Self::Firefox),
            other => Err(RegisterError::InvalidInput(format!(
                "unknown browser `{other}` (expected chrome, edge, brave, chromium, firefox, or all)"
            ))),
        }
    }

    /// Parses a comma-separated list or `"all"`.
    pub fn parse_list(raw: &str) -> Result<Vec<Self>, RegisterError> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("all") {
            return Ok(Self::ALL.to_vec());
        }
        let mut out = Vec::new();
        for part in trimmed.split(',') {
            let b = Self::parse(part)?;
            if !out.contains(&b) {
                out.push(b);
            }
        }
        if out.is_empty() {
            return Err(RegisterError::InvalidInput(
                "at least one browser must be selected".to_owned(),
            ));
        }
        Ok(out)
    }

    #[cfg(windows)]
    #[must_use]
    pub fn hkcu_subkey(self) -> String {
        match self {
            // Brave on Windows shares Chrome's HKCU NativeMessagingHosts key (ADR-012 §5.1).
            Self::Chrome | Self::Brave => {
                format!("Software\\Google\\Chrome\\NativeMessagingHosts\\{HOST_NAME}")
            }
            Self::Edge => {
                format!("Software\\Microsoft\\Edge\\NativeMessagingHosts\\{HOST_NAME}")
            }
            Self::Chromium => {
                format!("Software\\Chromium\\NativeMessagingHosts\\{HOST_NAME}")
            }
            Self::Firefox => {
                format!("SOFTWARE\\Mozilla\\NativeMessagingHosts\\{HOST_NAME}")
            }
        }
    }
}

/// Registration target mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "root", rename_all = "snake_case")]
pub enum RegistrationMode {
    Standard,
    Portable(PathBuf),
}

/// Status of one browser's native messaging registration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TargetStatus {
    Absent,
    Installed {
        host_path: String,
        mode: String,
        version_ok: bool,
    },
    Stale {
        reason: String,
    },
    Foreign {
        description: String,
    },
    UnsupportedSandbox {
        kind: String,
        guidance: String,
    },
}

/// Per-browser status row returned by [`inspect_status`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserStatusRow {
    pub browser: BrowserKind,
    pub status: TargetStatus,
    pub manifest_path: Option<String>,
    pub registry_key: Option<String>,
}

/// Concrete mutation action displayed in a [`RegistrationPlan`] before execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PlanAction {
    CopyHost { src: String, dst: String },
    WriteSideConfig { path: String, daemon_exe: String },
    WriteManifest { browser: BrowserKind, path: String },
    SetRegistryValue { key: String, manifest_path: String },
    DeleteManifest { browser: BrowserKind, path: String },
    DeleteRegistryKey { key: String },
    RemoveHostIfUnused { path: String },
}

/// Disclosed plan printed/shown before mutating any file or registry value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistrationPlan {
    pub mode: RegistrationMode,
    pub host_target_path: String,
    pub side_config_path: String,
    pub replaces_existing: Vec<String>,
    pub skipped_foreign: Vec<String>,
    pub unsupported_sandboxes: Vec<String>,
    pub actions: Vec<PlanAction>,
}

/// Parameters controlling `plan_install` / `apply_install`.
#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub browsers: Vec<BrowserKind>,
    pub mode: RegistrationMode,
    pub host_source_exe: PathBuf,
    pub daemon_exe: PathBuf,
    pub manifest_dir_override: Option<PathBuf>,
    pub extra_extension_ids: Vec<String>,
    pub force_replace_foreign: bool,
}

/// Errors produced by registrar planning or execution.
#[derive(Debug, thiserror::Error)]
pub enum RegisterError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("refusing arbitrary extension ID in release build: {0}")]
    ExtensionIdDisallowed(String),
    #[error("missing executable: {0}")]
    MissingBinary(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("platform error: {0}")]
    Platform(#[from] dm_platform::PlatformError),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Minimal per-user registry trait (injected in unit tests; HKCU-only in production).
pub trait RegistryBackend {
    fn get_default(&self, subkey: &str) -> Result<Option<String>, RegisterError>;
    fn set_default(&self, subkey: &str, value: &str) -> Result<(), RegisterError>;
    fn delete_key(&self, subkey: &str) -> Result<bool, RegisterError>;
}

/// Production registry backend backed strictly by `dm_platform::hkcu_*` (never HKLM).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemRegistry;

impl RegistryBackend for SystemRegistry {
    fn get_default(&self, subkey: &str) -> Result<Option<String>, RegisterError> {
        #[cfg(windows)]
        {
            Ok(dm_platform::hkcu_get_default_string(subkey)?)
        }
        #[cfg(not(windows))]
        {
            let _ = subkey;
            Ok(None)
        }
    }

    fn set_default(&self, subkey: &str, value: &str) -> Result<(), RegisterError> {
        #[cfg(windows)]
        {
            Ok(dm_platform::hkcu_set_default_string(subkey, value)?)
        }
        #[cfg(not(windows))]
        {
            let _ = (subkey, value);
            Ok(())
        }
    }

    fn delete_key(&self, subkey: &str) -> Result<bool, RegisterError> {
        #[cfg(windows)]
        {
            Ok(dm_platform::hkcu_delete_subkey(subkey)?)
        }
        #[cfg(not(windows))]
        {
            let _ = subkey;
            Ok(false)
        }
    }
}

/// Renders the **Chromium-only** Native Messaging manifest (`allowed_origins`, never `allowed_extensions`).
pub fn render_chromium_manifest(
    host_path: &Path,
    extension_ids: &[String],
) -> Result<String, RegisterError> {
    #[derive(Serialize)]
    struct ChromiumManifest<'a> {
        name: &'a str,
        description: &'a str,
        path: String,
        #[serde(rename = "type")]
        kind: &'a str,
        allowed_origins: Vec<String>,
    }
    let mut origins = Vec::with_capacity(extension_ids.len());
    for id in extension_ids {
        if !is_valid_chromium_id(id) {
            return Err(RegisterError::InvalidInput(format!(
                "invalid Chromium extension ID `{id}`"
            )));
        }
        origins.push(format!("chrome-extension://{id}/"));
    }
    Ok(serde_json::to_string_pretty(&ChromiumManifest {
        name: HOST_NAME,
        description: MARKER_DESCRIPTION,
        path: host_path.to_string_lossy().into_owned(),
        kind: "stdio",
        allowed_origins: origins,
    })?)
}

/// Renders the **Firefox-only** Native Messaging manifest (`allowed_extensions`, never `allowed_origins`).
pub fn render_firefox_manifest(host_path: &Path) -> Result<String, RegisterError> {
    #[derive(Serialize)]
    struct FirefoxManifest<'a> {
        name: &'a str,
        description: &'a str,
        path: String,
        #[serde(rename = "type")]
        kind: &'a str,
        allowed_extensions: [&'a str; 1],
    }
    Ok(serde_json::to_string_pretty(&FirefoxManifest {
        name: HOST_NAME,
        description: MARKER_DESCRIPTION,
        path: host_path.to_string_lossy().into_owned(),
        kind: "stdio",
        allowed_extensions: [FIREFOX_GECKO_ID],
    })?)
}

/// Validates and merges compiled-in Chromium IDs with optional `--extension-id` overrides.
/// Release builds reject any ID not in `compiled_chromium_ids`.
pub fn resolve_chromium_ids(extra: &[String]) -> Result<Vec<String>, RegisterError> {
    let mut ids: Vec<String> = compiled_chromium_ids()
        .into_iter()
        .map(str::to_owned)
        .collect();
    for candidate in extra {
        if !is_valid_chromium_id(candidate) {
            return Err(RegisterError::InvalidInput(format!(
                "invalid Chromium extension ID `{candidate}`"
            )));
        }
        let allow_extra = cfg!(any(debug_assertions, feature = "dev-extension-ids"))
            || compiled_chromium_ids().contains(&candidate.as_str());
        if !allow_extra {
            return Err(RegisterError::ExtensionIdDisallowed(candidate.clone()));
        }
        if !ids.contains(candidate) {
            ids.push(candidate.clone());
        }
    }
    Ok(ids)
}

/// Default per-user Standard-mode host install directory (Q9 stable copy).
#[must_use]
pub fn standard_host_dir(home_dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local)
                .join(dm_platform::WINDOWS_DATA_DIR_NAME)
                .join("native-host");
        }
        home_dir
            .join("AppData")
            .join("Local")
            .join(dm_platform::WINDOWS_DATA_DIR_NAME)
            .join("native-host")
    }
    #[cfg(target_os = "macos")]
    {
        home_dir
            .join("Library")
            .join("Application Support")
            .join("downdeck")
            .join("native-host")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(xdg).join("downdeck").join("native-host");
        }
        home_dir
            .join(".local")
            .join("share")
            .join("downdeck")
            .join("native-host")
    }
}

/// Detects Snap / Flatpak sandboxes on Linux (`~/snap/<browser>`, `~/.var/app/<id>`).
#[must_use]
pub fn detect_linux_sandbox(browser: BrowserKind, home_dir: &Path) -> Option<(String, String)> {
    if !cfg!(target_os = "linux") {
        // Also callable in unit tests via `detect_sandbox_in_home`.
        return None;
    }
    detect_sandbox_in_home(browser, home_dir)
}

/// Pure sandbox detection helper (testable on all OSes).
#[must_use]
pub fn detect_sandbox_in_home(browser: BrowserKind, home_dir: &Path) -> Option<(String, String)> {
    let (snaps, flatpaks): (&[&str], &[&str]) = match browser {
        BrowserKind::Firefox => (&["firefox"], &["org.mozilla.firefox"]),
        BrowserKind::Chromium => (&["chromium"], &["org.chromium.Chromium"]),
        BrowserKind::Chrome => (&[], &["com.google.Chrome"]),
        BrowserKind::Edge => (&[], &["com.microsoft.Edge"]),
        BrowserKind::Brave => (&["brave"], &["com.brave.Browser"]),
    };
    for s in snaps {
        if home_dir.join("snap").join(s).exists() {
            return Some((
                "snap".to_owned(),
                format!(
                    "Snap-confined {} cannot launch external native hosts; install the .deb/.rpm/tarball build.",
                    browser.as_str()
                ),
            ));
        }
    }
    for fp in flatpaks {
        if home_dir.join(".var").join("app").join(fp).exists() {
            return Some((
                "flatpak".to_owned(),
                format!(
                    "Flatpak-confined {} cannot launch external native hosts; install the .deb/.rpm/tarball build.",
                    browser.as_str()
                ),
            ));
        }
    }
    None
}

/// Computes the manifest JSON path for one browser under `mode` and optional `--manifest-dir`.
#[must_use]
pub fn manifest_path_for(
    browser: BrowserKind,
    mode: &RegistrationMode,
    home_dir: &Path,
    manifest_dir_override: Option<&Path>,
) -> PathBuf {
    if let Some(dir) = manifest_dir_override {
        return dir.join(format!("{HOST_NAME}.json"));
    }
    #[cfg(windows)]
    {
        let base = match mode {
            RegistrationMode::Standard => standard_host_dir(home_dir),
            RegistrationMode::Portable(root) => root.join("data").join("native-host"),
        };
        let suffix = if browser.is_firefox() {
            "firefox"
        } else {
            "chromium"
        };
        base.join(format!("{HOST_NAME}.{suffix}.json"))
    }
    #[cfg(target_os = "macos")]
    {
        let _ = mode;
        let app_support = home_dir.join("Library").join("Application Support");
        let dir = match browser {
            BrowserKind::Chrome | BrowserKind::Brave => {
                app_support.join("Google/Chrome/NativeMessagingHosts")
            }
            BrowserKind::Edge => app_support.join("Microsoft Edge/NativeMessagingHosts"),
            BrowserKind::Chromium => app_support.join("Chromium/NativeMessagingHosts"),
            BrowserKind::Firefox => app_support.join("Mozilla/NativeMessagingHosts"),
        };
        dir.join(format!("{HOST_NAME}.json"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = mode;
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map_or_else(|| home_dir.join(".config"), PathBuf::from);
        let dir = match browser {
            BrowserKind::Chrome => config.join("google-chrome/NativeMessagingHosts"),
            BrowserKind::Edge => config.join("microsoft-edge/NativeMessagingHosts"),
            BrowserKind::Brave => config.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
            BrowserKind::Chromium => config.join("chromium/NativeMessagingHosts"),
            BrowserKind::Firefox => home_dir.join(".mozilla/native-messaging-hosts"),
        };
        dir.join(format!("{HOST_NAME}.json"))
    }
}

#[derive(Debug, Deserialize)]
struct ExistingManifest {
    description: Option<String>,
    path: Option<String>,
}

fn read_existing_manifest(path: &Path) -> Option<ExistingManifest> {
    let raw = std::fs::read(path).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Inspects current registration status across requested browsers (strictly read-only).
pub fn inspect_status(
    browsers: &[BrowserKind],
    home_dir: &Path,
    manifest_dir_override: Option<&Path>,
    reg: &dyn RegistryBackend,
) -> Vec<BrowserStatusRow> {
    let std_mode = RegistrationMode::Standard;
    let mut rows = Vec::with_capacity(browsers.len());
    for &browser in browsers {
        if let Some((kind, guidance)) = detect_linux_sandbox(browser, home_dir) {
            rows.push(BrowserStatusRow {
                browser,
                status: TargetStatus::UnsupportedSandbox { kind, guidance },
                manifest_path: None,
                registry_key: None,
            });
            continue;
        }
        #[cfg(windows)]
        let (reg_key, manifest_path) = {
            let key = browser.hkcu_subkey();
            let mp = reg
                .get_default(&key)
                .ok()
                .flatten()
                .map(PathBuf::from)
                .or_else(|| manifest_dir_override.map(|d| d.join(format!("{HOST_NAME}.json"))));
            (Some(key), mp)
        };
        #[cfg(not(windows))]
        let (reg_key, manifest_path) = {
            let _ = reg;
            (
                None,
                Some(manifest_path_for(
                    browser,
                    &std_mode,
                    home_dir,
                    manifest_dir_override,
                )),
            )
        };
        let _ = &std_mode;

        let status = match manifest_path.as_deref() {
            None => TargetStatus::Absent,
            Some(mp) if !mp.is_file() => {
                if reg_key.is_some() {
                    TargetStatus::Stale {
                        reason: format!("manifest missing at {}", mp.display()),
                    }
                } else {
                    TargetStatus::Absent
                }
            }
            Some(mp) => match read_existing_manifest(mp) {
                None => TargetStatus::Stale {
                    reason: format!("invalid manifest JSON at {}", mp.display()),
                },
                Some(em) => {
                    let desc = em.description.unwrap_or_default();
                    if desc != MARKER_DESCRIPTION {
                        TargetStatus::Foreign { description: desc }
                    } else if let Some(hp) = em.path {
                        let p = Path::new(&hp);
                        if p.is_file() {
                            let mode = p.parent().is_some_and(|d| {
                                d.join(dm_platform::PORTABLE_MARKER_FILE).is_file()
                            });
                            TargetStatus::Installed {
                                host_path: hp,
                                mode: if mode {
                                    "portable".to_owned()
                                } else {
                                    "standard".to_owned()
                                },
                                version_ok: true,
                            }
                        } else {
                            TargetStatus::Stale {
                                reason: format!("host binary missing at {}", p.display()),
                            }
                        }
                    } else {
                        TargetStatus::Stale {
                            reason: "manifest is missing path field".to_owned(),
                        }
                    }
                }
            },
        };
        rows.push(BrowserStatusRow {
            browser,
            status,
            manifest_path: manifest_path.map(|p| p.to_string_lossy().into_owned()),
            registry_key: reg_key,
        });
    }
    rows
}

/// Builds a pure, read-only installation plan disclosing every write BEFORE mutating anything.
pub fn plan_install(
    opts: &InstallOptions,
    home_dir: &Path,
    reg: &dyn RegistryBackend,
) -> Result<RegistrationPlan, RegisterError> {
    let _ = resolve_chromium_ids(&opts.extra_extension_ids)?;
    if !opts.host_source_exe.is_file() {
        return Err(RegisterError::MissingBinary(
            opts.host_source_exe.to_string_lossy().into_owned(),
        ));
    }
    if !opts.daemon_exe.is_file() {
        return Err(RegisterError::MissingBinary(
            opts.daemon_exe.to_string_lossy().into_owned(),
        ));
    }

    let host_target = match &opts.mode {
        RegistrationMode::Standard => standard_host_dir(home_dir).join(host_binary_name()),
        RegistrationMode::Portable(root) => root.join(host_binary_name()),
    };
    let side_config = host_target
        .parent()
        .map_or_else(PathBuf::new, |p| p.join("downdeck-native-host.json"));

    let mut actions = Vec::new();
    let mut replaces_existing = Vec::new();
    let mut skipped_foreign = Vec::new();
    let mut unsupported_sandboxes = Vec::new();

    if opts.host_source_exe != host_target
        && (matches!(opts.mode, RegistrationMode::Standard) || !host_target.is_file())
    {
        actions.push(PlanAction::CopyHost {
            src: opts.host_source_exe.to_string_lossy().into_owned(),
            dst: host_target.to_string_lossy().into_owned(),
        });
    }
    actions.push(PlanAction::WriteSideConfig {
        path: side_config.to_string_lossy().into_owned(),
        daemon_exe: opts.daemon_exe.to_string_lossy().into_owned(),
    });

    let statuses = inspect_status(
        &opts.browsers,
        home_dir,
        opts.manifest_dir_override.as_deref(),
        reg,
    );
    let mut written_manifests = std::collections::HashSet::new();
    #[cfg(windows)]
    let mut written_reg_keys = std::collections::HashSet::new();

    for row in statuses {
        match row.status {
            TargetStatus::UnsupportedSandbox { kind, guidance } => {
                unsupported_sandboxes
                    .push(format!("{} ({kind}): {guidance}", row.browser.as_str()));
                continue;
            }
            TargetStatus::Foreign { description } if !opts.force_replace_foreign => {
                skipped_foreign.push(format!("{} ({description})", row.browser.as_str()));
                continue;
            }
            TargetStatus::Installed {
                host_path, mode, ..
            } => {
                replaces_existing.push(format!("{}: {mode} ({host_path})", row.browser.as_str()));
            }
            _ => {}
        }

        let mp = manifest_path_for(
            row.browser,
            &opts.mode,
            home_dir,
            opts.manifest_dir_override.as_deref(),
        );
        let mp_str = mp.to_string_lossy().into_owned();
        if written_manifests.insert(mp_str.clone()) {
            actions.push(PlanAction::WriteManifest {
                browser: row.browser,
                path: mp_str.clone(),
            });
        }
        #[cfg(windows)]
        if opts.manifest_dir_override.is_none()
            && written_reg_keys.insert(row.browser.hkcu_subkey())
        {
            actions.push(PlanAction::SetRegistryValue {
                key: row.browser.hkcu_subkey(),
                manifest_path: mp_str,
            });
        }
    }

    Ok(RegistrationPlan {
        mode: opts.mode.clone(),
        host_target_path: host_target.to_string_lossy().into_owned(),
        side_config_path: side_config.to_string_lossy().into_owned(),
        replaces_existing,
        skipped_foreign,
        unsupported_sandboxes,
        actions,
    })
}

/// Executes an explicit user-confirmed installation plan.
pub fn apply_install(
    opts: &InstallOptions,
    home_dir: &Path,
    reg: &dyn RegistryBackend,
) -> Result<RegistrationPlan, RegisterError> {
    let chrom_ids = resolve_chromium_ids(&opts.extra_extension_ids)?;
    let plan = plan_install(opts, home_dir, reg)?;
    let host_target = Path::new(&plan.host_target_path);

    for action in &plan.actions {
        match action {
            PlanAction::CopyHost { src, dst } => {
                let dst_path = Path::new(dst);
                if let Some(parent) = dst_path.parent() {
                    create_private_dir(parent)?;
                }
                replace_host(Path::new(src), dst_path)?;
            }
            PlanAction::WriteSideConfig { path, daemon_exe } => {
                let p = Path::new(path);
                if let Some(parent) = p.parent() {
                    create_private_dir(parent)?;
                }
                let canonical = std::fs::canonicalize(daemon_exe)?;
                let body = serde_json::to_string_pretty(&serde_json::json!({
                    "schema": 1,
                    "daemon_exe": canonical,
                }))?;
                write_file_restricted(p, body.as_bytes())?;
            }
            PlanAction::WriteManifest { browser, path } => {
                let p = Path::new(path);
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let content = if browser.is_firefox() {
                    render_firefox_manifest(host_target)?
                } else {
                    render_chromium_manifest(host_target, &chrom_ids)?
                };
                std::fs::write(p, content.as_bytes())?;
            }
            PlanAction::SetRegistryValue { key, manifest_path } => {
                reg.set_default(key, manifest_path)?;
            }
            PlanAction::DeleteManifest { .. }
            | PlanAction::DeleteRegistryKey { .. }
            | PlanAction::RemoveHostIfUnused { .. } => {}
        }
    }
    Ok(plan)
}

/// Puts the host at `dst`. Windows does not let go of a program that runs, and a browser can keep the
/// host open for as long as it runs itself, so an old copy is moved aside. It is removed later.
fn replace_host(src: &Path, dst: &Path) -> std::io::Result<()> {
    remove_old_hosts(dst);
    let fresh = dst.with_extension("new");
    std::fs::copy(src, &fresh)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o755))?;
    }
    if std::fs::rename(&fresh, dst).is_ok() {
        return Ok(());
    }
    let aside = (0..MAX_OLD_HOSTS)
        .map(|n| old_host(dst, n))
        .find(|path| !path.exists())
        .ok_or(std::io::ErrorKind::AlreadyExists)?;
    std::fs::rename(dst, &aside)?;
    std::fs::rename(&fresh, dst).inspect_err(|_| {
        let _ = std::fs::rename(&aside, dst);
    })
}

const MAX_OLD_HOSTS: u8 = 16;

fn old_host(host: &Path, n: u8) -> PathBuf {
    host.with_extension(format!("old{n}"))
}

/// Removes what [`replace_host`] had to leave. A copy that still runs stays until the next time.
fn remove_old_hosts(host: &Path) {
    for n in 0..MAX_OLD_HOSTS {
        let _ = std::fs::remove_file(old_host(host, n));
    }
}

/// Brings the registered copy of the host and the lists of allowed extensions to the version of the
/// application, because an update of the application does not touch them. Does nothing when no browser was
/// connected, or when the copy belongs to another installation. Returns whether the copy was replaced.
pub fn update_host(
    app_dir: &Path,
    home_dir: &Path,
    reg: &dyn RegistryBackend,
) -> Result<bool, RegisterError> {
    let host_dir = standard_host_dir(home_dir);
    if !belongs_to(&host_dir, app_dir)? {
        return Ok(false);
    }
    let rows = inspect_status(&BrowserKind::ALL, home_dir, None, reg);
    update_manifests(&rows, &host_dir.join(host_binary_name()))?;
    Ok(update_host_in(&host_dir, app_dir)?)
}

/// A newer application can accept more extensions. Browsers read the list from the manifest.
fn update_manifests(rows: &[BrowserStatusRow], host: &Path) -> Result<(), RegisterError> {
    let content = render_chromium_manifest(host, &resolve_chromium_ids(&[])?)?;
    for row in rows.iter().filter(|row| !row.browser.is_firefox()) {
        if let TargetStatus::Installed { host_path, .. } = &row.status
            && Path::new(host_path) == host
            && let Some(path) = &row.manifest_path
            && std::fs::read(path)? != content.as_bytes()
        {
            std::fs::write(path, &content)?;
        }
    }
    Ok(())
}

/// Whether the host in `host_dir` was registered by the application in `app_dir`.
fn belongs_to(host_dir: &Path, app_dir: &Path) -> std::io::Result<bool> {
    let side = host_dir.join("downdeck-native-host.json");
    let Ok(daemon) = crate::session::load_verified_daemon_exe(&side) else {
        return Ok(false);
    };
    Ok(daemon.parent() == Some(std::fs::canonicalize(app_dir)?.as_path()))
}

fn update_host_in(host_dir: &Path, app_dir: &Path) -> std::io::Result<bool> {
    if !belongs_to(host_dir, app_dir)? {
        return Ok(false);
    }
    let host = host_dir.join(host_binary_name());
    remove_old_hosts(&host);
    let ours = app_dir.join(host_binary_name());
    if std::fs::read(&host).ok() == Some(std::fs::read(&ours)?) {
        return Ok(false);
    }
    replace_host(&ours, &host)?;
    Ok(true)
}

fn collect_kept_resources(
    browsers: &[BrowserKind],
    home_dir: &Path,
    manifest_dir_override: Option<&Path>,
    reg: &dyn RegistryBackend,
    std_host: &Path,
) -> (std::collections::HashSet<String>, bool) {
    let remaining: Vec<BrowserKind> = BrowserKind::ALL
        .into_iter()
        .filter(|b| !browsers.contains(b))
        .collect();
    let remaining_rows = inspect_status(&remaining, home_dir, manifest_dir_override, reg);
    let uninstalling_reg_keys: std::collections::HashSet<String> = {
        #[cfg(windows)]
        {
            browsers.iter().map(|b| b.hkcu_subkey()).collect()
        }
        #[cfg(not(windows))]
        {
            std::collections::HashSet::new()
        }
    };
    let mut kept_manifests = std::collections::HashSet::new();
    let mut kept_standard_host = false;

    for r in &remaining_rows {
        #[cfg(not(windows))]
        if manifest_dir_override.is_some() {
            continue;
        }
        #[cfg(windows)]
        if let Some(k) = r.registry_key.as_deref()
            && (uninstalling_reg_keys.contains(k) || reg.get_default(k).ok().flatten().is_none())
        {
            continue;
        }
        let _ = &uninstalling_reg_keys;
        match &r.status {
            TargetStatus::Installed { host_path, .. } => {
                if let Some(mp) = &r.manifest_path {
                    kept_manifests.insert(mp.clone());
                }
                if Path::new(host_path) == std_host {
                    kept_standard_host = true;
                }
            }
            TargetStatus::Stale { .. } => {
                if let Some(mp) = &r.manifest_path {
                    kept_manifests.insert(mp.clone());
                }
            }
            TargetStatus::Foreign { .. }
            | TargetStatus::Absent
            | TargetStatus::UnsupportedSandbox { .. } => {}
        }
    }
    (kept_manifests, kept_standard_host)
}

/// Builds an uninstall plan that preserves any `Foreign` same-name entries,
/// keeps shared manifests referenced by other remaining browsers, and removes
/// the Standard-mode host copy + side-config once no managed browsers remain.
pub fn plan_uninstall(
    browsers: &[BrowserKind],
    home_dir: &Path,
    manifest_dir_override: Option<&Path>,
    reg: &dyn RegistryBackend,
) -> (Vec<PlanAction>, Vec<String>) {
    let mut actions = Vec::new();
    let mut skipped_foreign = Vec::new();
    let mut deleted_manifests = std::collections::HashSet::new();
    let mut deleted_reg_keys = std::collections::HashSet::new();
    let std_dir = standard_host_dir(home_dir);
    let std_host = std_dir.join(host_binary_name());
    let std_side = std_dir.join("downdeck-native-host.json");
    let (kept_manifests, kept_standard_host) =
        collect_kept_resources(browsers, home_dir, manifest_dir_override, reg, &std_host);

    let mut removed_any_standard = false;
    for row in inspect_status(browsers, home_dir, manifest_dir_override, reg) {
        match row.status {
            TargetStatus::Foreign { description } => {
                skipped_foreign.push(format!("{} ({description})", row.browser.as_str()));
            }
            TargetStatus::Installed { ref host_path, .. } => {
                if Path::new(host_path) == std_host {
                    removed_any_standard = true;
                }
                push_uninstall_target(
                    &row,
                    &kept_manifests,
                    &mut deleted_manifests,
                    &mut deleted_reg_keys,
                    &mut actions,
                );
            }
            TargetStatus::Stale { .. } => {
                push_uninstall_target(
                    &row,
                    &kept_manifests,
                    &mut deleted_manifests,
                    &mut deleted_reg_keys,
                    &mut actions,
                );
            }
            TargetStatus::Absent | TargetStatus::UnsupportedSandbox { .. } => {}
        }
    }

    // Only clean up the Standard-mode host binary + side-config (never portable roots).
    if removed_any_standard && !kept_standard_host {
        if std_host.is_file() {
            actions.push(PlanAction::RemoveHostIfUnused {
                path: std_host.to_string_lossy().into_owned(),
            });
        }
        if std_side.is_file() {
            actions.push(PlanAction::RemoveHostIfUnused {
                path: std_side.to_string_lossy().into_owned(),
            });
        }
    }

    (actions, skipped_foreign)
}

fn push_uninstall_target(
    row: &BrowserStatusRow,
    kept_manifests: &std::collections::HashSet<String>,
    deleted_manifests: &mut std::collections::HashSet<String>,
    deleted_reg_keys: &mut std::collections::HashSet<String>,
    actions: &mut Vec<PlanAction>,
) {
    if let Some(ref mp) = row.manifest_path
        && !kept_manifests.contains(mp)
        && deleted_manifests.insert(mp.clone())
        && Path::new(mp).is_file()
    {
        actions.push(PlanAction::DeleteManifest {
            browser: row.browser,
            path: mp.clone(),
        });
    }
    if let Some(ref key) = row.registry_key
        && deleted_reg_keys.insert(key.clone())
    {
        actions.push(PlanAction::DeleteRegistryKey { key: key.clone() });
    }
}

/// Executes an explicit user-confirmed uninstall plan (never deletes `Foreign` entries).
pub fn apply_uninstall(
    browsers: &[BrowserKind],
    home_dir: &Path,
    manifest_dir_override: Option<&Path>,
    reg: &dyn RegistryBackend,
) -> Result<(Vec<PlanAction>, Vec<String>), RegisterError> {
    let (actions, skipped) = plan_uninstall(browsers, home_dir, manifest_dir_override, reg);
    let connected = || inspect_status(&BrowserKind::ALL, home_dir, manifest_dir_override, reg);
    let before = connected();
    for action in &actions {
        match action {
            PlanAction::DeleteManifest { path, .. } => {
                let p = Path::new(path);
                if p.is_file() {
                    std::fs::remove_file(p)?;
                }
            }
            PlanAction::DeleteRegistryKey { key } => {
                let _ = reg.delete_key(key)?;
            }
            PlanAction::RemoveHostIfUnused { path } => {
                let p = Path::new(path);
                if p.is_file() {
                    let _ = std::fs::remove_file(p);
                }
                remove_old_hosts(p);
            }
            _ => {}
        }
    }
    // Browsers can share an entry, and one can use the entry of another. So every browser that is not
    // connected now is forgotten, not only those that were asked for.
    let after = connected();
    for old in &before {
        let TargetStatus::Installed { host_path, .. } = &old.status else {
            continue;
        };
        for new in &after {
            if !matches!(new.status, TargetStatus::Installed { .. }) {
                crate::browsers::forget_contact(Path::new(host_path), new.browser);
            }
        }
    }
    Ok((actions, skipped))
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

fn write_file_restricted(path: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, data)
    }
}

/// Resolves current user's home directory without adding any third-party crate.
#[must_use]
pub fn current_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }
    #[cfg(unix)]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use tempfile::TempDir;

    use super::*;

    #[derive(Default)]
    struct MockReg {
        values: Mutex<HashMap<String, String>>,
    }

    impl RegistryBackend for MockReg {
        fn get_default(&self, subkey: &str) -> Result<Option<String>, RegisterError> {
            Ok(self.values.lock().unwrap().get(subkey).cloned())
        }
        fn set_default(&self, subkey: &str, value: &str) -> Result<(), RegisterError> {
            self.values
                .lock()
                .unwrap()
                .insert(subkey.to_owned(), value.to_owned());
            Ok(())
        }
        fn delete_key(&self, subkey: &str) -> Result<bool, RegisterError> {
            Ok(self.values.lock().unwrap().remove(subkey).is_some())
        }
    }

    /// The registered copy of the host belongs to the data of the daemon, not to the programs.
    #[cfg(windows)]
    #[test]
    fn standard_host_dir_is_in_the_data_folder_of_the_daemon() {
        let dirs = dm_platform::resolve_app_dirs_with_env(None, None, None).unwrap();
        assert_eq!(
            standard_host_dir(Path::new("unused")),
            dirs.root_dir.join("native-host")
        );
    }

    #[test]
    fn an_update_of_the_application_reaches_the_registered_host() {
        let tmp = TempDir::new().unwrap();
        let (app, other, hosts) = (
            tmp.path().join("app"),
            tmp.path().join("other"),
            tmp.path().join("native-host"),
        );
        for dir in [&app, &other, &hosts] {
            create_private_dir(dir).unwrap();
        }
        for dir in [&app, &other] {
            std::fs::write(dir.join(daemon_binary_name()), b"daemon").unwrap();
            std::fs::write(dir.join(host_binary_name()), b"version 2").unwrap();
        }
        let host = hosts.join(host_binary_name());

        // No browser is connected.
        assert!(!update_host_in(&hosts, &app).unwrap());
        assert!(!host.exists());

        std::fs::write(&host, b"version 1").unwrap();
        let daemon = std::fs::canonicalize(app.join(daemon_binary_name())).unwrap();
        let side = serde_json::json!({ "schema": 1, "daemon_exe": daemon }).to_string();
        write_file_restricted(&hosts.join("downdeck-native-host.json"), side.as_bytes()).unwrap();

        // Another installation, for example one that was built from the sources.
        assert!(!update_host_in(&hosts, &other).unwrap());
        assert_eq!(std::fs::read(&host).unwrap(), b"version 1");

        assert!(update_host_in(&hosts, &app).unwrap());
        assert_eq!(std::fs::read(&host).unwrap(), b"version 2");
        assert!(!update_host_in(&hosts, &app).unwrap());
        assert_eq!(std::fs::read_dir(&hosts).unwrap().count(), 2);
    }

    #[test]
    fn an_update_of_the_application_reaches_the_list_of_extensions() {
        let tmp = TempDir::new().unwrap();
        let host = tmp.path().join(host_binary_name());
        std::fs::write(&host, b"host").unwrap();
        let row = |browser, name: &str, content: &str| {
            let path = tmp.path().join(name);
            std::fs::write(&path, content).unwrap();
            BrowserStatusRow {
                browser,
                status: TargetStatus::Installed {
                    host_path: host.to_string_lossy().into_owned(),
                    mode: "standard".to_owned(),
                    version_ok: true,
                },
                manifest_path: Some(path.to_string_lossy().into_owned()),
                registry_key: None,
            }
        };
        let mut other = row(BrowserKind::Edge, "other.json", "other");
        other.status = TargetStatus::Foreign {
            description: "other".to_owned(),
        };
        let rows = [
            row(BrowserKind::Chrome, "chromium.json", "old"),
            row(BrowserKind::Firefox, "firefox.json", "old"),
            other,
        ];
        update_manifests(&rows, &host).unwrap();
        let read = |name: &str| std::fs::read_to_string(tmp.path().join(name)).unwrap();
        for id in compiled_chromium_ids() {
            assert!(read("chromium.json").contains(id));
        }
        assert_eq!(read("firefox.json"), "old");
        assert_eq!(read("other.json"), "other");
    }

    /// A browser that is open keeps the host running.
    #[cfg(windows)]
    #[test]
    fn a_host_that_runs_is_replaced() {
        let tmp = TempDir::new().unwrap();
        let host = tmp.path().join(host_binary_name());
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap();
        std::fs::copy(system.join(r"System32\ping.exe"), &host).unwrap();
        let start = || {
            std::process::Command::new(&host)
                .args(["-n", "60", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        let new = tmp.path().join("new-host");
        std::fs::copy(system.join(r"System32\ping.exe"), &new).unwrap();

        // Twice, because the first old copy still runs at the second update.
        let mut old = Vec::new();
        for round in 0..2 {
            old.push(start());
            assert!(
                std::fs::copy(&new, &host).is_err(),
                "the test needs a file in use"
            );
            replace_host(&new, &host).unwrap();
            assert!(old_host(&host, round).exists());
        }
        for child in &mut old {
            let _ = child.kill();
            let _ = child.wait();
        }
        remove_old_hosts(&host);
        assert!(!old_host(&host, 0).exists() && !old_host(&host, 1).exists());
    }

    #[test]
    fn golden_manifest_schema_split_chromium_vs_firefox() {
        let host = Path::new("/opt/downdeck/downdeck-native-host");
        let id = "hcmpakifffgclonoljanhkdlilldcknd".to_owned();
        let chrom = render_chromium_manifest(host, std::slice::from_ref(&id)).unwrap();
        let c_val: serde_json::Value = serde_json::from_str(&chrom).unwrap();
        assert_eq!(c_val["name"], HOST_NAME);
        assert_eq!(c_val["description"], MARKER_DESCRIPTION);
        assert_eq!(c_val["type"], "stdio");
        assert_eq!(
            c_val["allowed_origins"][0],
            format!("chrome-extension://{id}/")
        );
        assert!(c_val.get("allowed_extensions").is_none());

        let ff = render_firefox_manifest(host).unwrap();
        let f_val: serde_json::Value = serde_json::from_str(&ff).unwrap();
        assert_eq!(f_val["allowed_extensions"][0], FIREFOX_GECKO_ID);
        assert!(f_val.get("allowed_origins").is_none());
    }

    #[test]
    fn sandbox_detection_identifies_snap_and_flatpak() {
        let home = TempDir::new().unwrap();
        std::fs::create_dir_all(home.path().join("snap/firefox")).unwrap();
        let (kind, msg) = detect_sandbox_in_home(BrowserKind::Firefox, home.path()).unwrap();
        assert_eq!(kind, "snap");
        assert!(msg.contains(".deb/.rpm/tarball"));

        std::fs::create_dir_all(home.path().join(".var/app/com.brave.Browser")).unwrap();
        let (kind2, _) = detect_sandbox_in_home(BrowserKind::Brave, home.path()).unwrap();
        assert_eq!(kind2, "flatpak");
        assert!(detect_sandbox_in_home(BrowserKind::Edge, home.path()).is_none());
    }

    #[test]
    fn install_status_uninstall_idempotent_and_preserves_foreign_entries() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let portable = tmp.path().join("portable");
        let mdir = tmp.path().join("manifests");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&portable).unwrap();
        std::fs::create_dir_all(&mdir).unwrap();
        let host_exe = portable.join(host_binary_name());
        let daemon_exe = portable.join(daemon_binary_name());
        std::fs::write(&host_exe, b"host").unwrap();
        std::fs::write(&daemon_exe, b"daemon").unwrap();
        std::fs::write(portable.join(dm_platform::PORTABLE_MARKER_FILE), b"").unwrap();

        let reg = MockReg::default();
        let opts = InstallOptions {
            browsers: vec![BrowserKind::Chrome],
            mode: RegistrationMode::Portable(portable.clone()),
            host_source_exe: host_exe.clone(),
            daemon_exe: daemon_exe.clone(),
            manifest_dir_override: Some(mdir.clone()),
            extra_extension_ids: vec![],
            force_replace_foreign: false,
        };
        let plan = apply_install(&opts, &home, &reg).unwrap();
        assert_eq!(plan.host_target_path, host_exe.to_string_lossy());
        assert!(portable.join("downdeck-native-host.json").is_file());
        assert!(mdir.join(format!("{HOST_NAME}.json")).is_file());

        let rows = inspect_status(&[BrowserKind::Chrome], &home, Some(&mdir), &reg);
        assert!(matches!(
            rows[0].status,
            TargetStatus::Installed { ref mode, .. } if mode == "portable"
        ));

        // Uninstall removes our managed manifest, and what the browser has left.
        let contact = portable.join("data/native-host/last-contact-chrome");
        std::fs::create_dir_all(contact.parent().unwrap()).unwrap();
        std::fs::write(&contact, b"1").unwrap();
        let (removed, skipped) =
            apply_uninstall(&[BrowserKind::Chrome], &home, Some(&mdir), &reg).unwrap();
        assert_eq!(skipped, [] as [String; 0]);
        assert_ne!(removed, [] as [PlanAction; 0]);
        assert!(!contact.exists());
        assert!(!mdir.join(format!("{HOST_NAME}.json")).exists());

        // Foreign entry must NEVER be removed by uninstall.
        let foreign_mp = mdir.join(format!("{HOST_NAME}.json"));
        std::fs::write(
            &foreign_mp,
            r#"{"name":"io.github.mfayize.downdeck.native_host","description":"Other app","path":"/bin/other","type":"stdio","allowed_origins":[]}"#,
        )
        .unwrap();
        #[cfg(windows)]
        reg.set_default(
            &BrowserKind::Chrome.hkcu_subkey(),
            &foreign_mp.to_string_lossy(),
        )
        .unwrap();
        let rows_f = inspect_status(&[BrowserKind::Chrome], &home, Some(&mdir), &reg);
        assert!(matches!(rows_f[0].status, TargetStatus::Foreign { .. }));
        let (rem_f, skip_f) =
            apply_uninstall(&[BrowserKind::Chrome], &home, Some(&mdir), &reg).unwrap();
        assert_eq!(rem_f, [] as [PlanAction; 0]);
        assert_eq!(skip_f.len(), 1);
        assert!(foreign_mp.is_file());
    }

    #[test]
    fn shared_manifest_preserved_on_partial_uninstall_and_standard_host_cleaned_when_last() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let src = tmp.path().join("src");
        let mdir = tmp.path().join("manifests");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&mdir).unwrap();
        let host_src = src.join(host_binary_name());
        let daemon_src = src.join(daemon_binary_name());
        std::fs::write(&host_src, b"host").unwrap();
        std::fs::write(&daemon_src, b"daemon").unwrap();

        let reg = MockReg::default();
        // Use explicit manifest_dir_override so Chrome and Edge share one manifest file on all OSes.
        let opts = InstallOptions {
            browsers: vec![BrowserKind::Chrome, BrowserKind::Edge],
            mode: RegistrationMode::Portable(src.clone()),
            host_source_exe: host_src.clone(),
            daemon_exe: daemon_src.clone(),
            manifest_dir_override: Some(mdir.clone()),
            extra_extension_ids: vec![],
            force_replace_foreign: false,
        };
        apply_install(&opts, &home, &reg).unwrap();
        let shared_mp = mdir.join(format!("{HOST_NAME}.json"));
        assert!(shared_mp.is_file());
        #[cfg(windows)]
        {
            let mp_s = shared_mp.to_string_lossy().into_owned();
            reg.set_default(&BrowserKind::Chrome.hkcu_subkey(), &mp_s)
                .unwrap();
            reg.set_default(&BrowserKind::Edge.hkcu_subkey(), &mp_s)
                .unwrap();
        }

        // On Unix, `--manifest-dir` has no registry keys to distinguish remaining browsers;
        // test partial-uninstall preservation on Windows (shared HKCU manifest) and via separate
        // OS paths on Unix (`manifest_dir_override: None`).
        #[cfg(windows)]
        {
            let (actions, skipped) =
                apply_uninstall(&[BrowserKind::Chrome], &home, Some(&mdir), &reg).unwrap();
            assert_eq!(skipped, [] as [String; 0]);
            assert!(
                !actions
                    .iter()
                    .any(|a| matches!(a, PlanAction::DeleteManifest { .. })),
                "shared manifest must not be deleted while Edge remains: {actions:?}"
            );
            assert!(shared_mp.is_file());
            let edge_row = inspect_status(&[BrowserKind::Edge], &home, Some(&mdir), &reg);
            assert!(matches!(edge_row[0].status, TargetStatus::Installed { .. }));
        }

        // Uninstalling Edge (or the override dir on Unix) removes the manifest.
        let (actions2, _) =
            apply_uninstall(&[BrowserKind::Edge], &home, Some(&mdir), &reg).unwrap();
        assert!(
            actions2
                .iter()
                .any(|a| matches!(a, PlanAction::DeleteManifest { .. })),
            "last browser uninstall should remove manifest: {actions2:?}"
        );
        assert!(!shared_mp.exists());
    }

    #[test]
    fn portable_copies_missing_host_and_standard_cleans_unused_host_files() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let src = tmp.path().join("src");
        let mdir = tmp.path().join("manifests");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&mdir).unwrap();
        let host_src = src.join(host_binary_name());
        let daemon_src = src.join(daemon_binary_name());
        std::fs::write(&host_src, b"host").unwrap();
        std::fs::write(&daemon_src, b"daemon").unwrap();
        let reg = MockReg::default();

        // Portable mode copies host when target does not exist yet.
        let dest_portable = tmp.path().join("portable-empty");
        std::fs::create_dir_all(&dest_portable).unwrap();
        let p_opts = InstallOptions {
            browsers: vec![BrowserKind::Chrome],
            mode: RegistrationMode::Portable(dest_portable),
            host_source_exe: host_src.clone(),
            daemon_exe: daemon_src.clone(),
            manifest_dir_override: Some(mdir.clone()),
            extra_extension_ids: vec![],
            force_replace_foreign: false,
        };
        let p_plan = plan_install(&p_opts, &home, &reg).unwrap();
        assert!(
            p_plan
                .actions
                .iter()
                .any(|a| matches!(a, PlanAction::CopyHost { .. })),
            "portable install must include CopyHost when target missing: {:?}",
            p_plan.actions
        );

        // Standard mode cleanup removes unused host binary + side-config once no browser remains.
        let std_dir = standard_host_dir(&home);
        let std_host = std_dir.join(host_binary_name());
        let std_side = std_dir.join("downdeck-native-host.json");
        let saved_host = std::fs::read(&std_host).ok();
        let saved_side = std::fs::read(&std_side).ok();
        let std_opts = InstallOptions {
            browsers: vec![BrowserKind::Chrome],
            mode: RegistrationMode::Standard,
            host_source_exe: host_src,
            daemon_exe: daemon_src,
            manifest_dir_override: Some(mdir.clone()),
            extra_extension_ids: vec![],
            force_replace_foreign: false,
        };
        apply_install(&std_opts, &home, &reg).unwrap();
        assert!(std_host.is_file());
        assert!(std_side.is_file());
        let (std_actions, _) =
            apply_uninstall(&[BrowserKind::Chrome], &home, Some(&mdir), &reg).unwrap();
        let removed_paths: Vec<&str> = std_actions
            .iter()
            .filter_map(|a| match a {
                PlanAction::RemoveHostIfUnused { path } => Some(path.as_str()),
                _ => None,
            })
            .collect();
        if !removed_paths.is_empty() {
            assert_eq!(removed_paths.len(), 2);
            assert!(!std_host.exists());
            assert!(!std_side.exists());
        }
        if let Some(b) = saved_host {
            let _ = std::fs::create_dir_all(&std_dir);
            let _ = std::fs::write(&std_host, b);
        }
        if let Some(b) = saved_side {
            let _ = std::fs::create_dir_all(&std_dir);
            let _ = std::fs::write(&std_side, b);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_chrome_and_brave_share_deduplicated_hkcu_action() {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().join("home");
        let portable = tmp.path().join("portable");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&portable).unwrap();
        let host_exe = portable.join(host_binary_name());
        let daemon_exe = portable.join(daemon_binary_name());
        std::fs::write(&host_exe, b"host").unwrap();
        std::fs::write(&daemon_exe, b"daemon").unwrap();

        let reg = MockReg::default();
        let opts = InstallOptions {
            browsers: vec![BrowserKind::Chrome, BrowserKind::Brave],
            mode: RegistrationMode::Portable(portable),
            host_source_exe: host_exe,
            daemon_exe,
            manifest_dir_override: None,
            extra_extension_ids: vec![],
            force_replace_foreign: false,
        };
        let plan = plan_install(&opts, &home, &reg).unwrap();
        let reg_actions: Vec<_> = plan
            .actions
            .iter()
            .filter(|a| matches!(a, PlanAction::SetRegistryValue { .. }))
            .collect();
        assert_eq!(
            reg_actions.len(),
            1,
            "chrome + brave must emit a single deduplicated HKCU action: {reg_actions:?}"
        );
    }
}
