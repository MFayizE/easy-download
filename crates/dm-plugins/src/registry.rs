//! Approval registry: `<plugins_root>/registry.json` plus `<plugins_root>/<id>/{manifest.json,<wasm>}`.
//!
//! `plugins_root` is `<app_data>/plugins` (Standard) or `<portable_root>/data/plugins` (Portable).
//! Every file is written owner-only (`0600` Unix / current-user DACL Windows) and is re-verified
//! (regular non-symlink file, owner-only, size cap, SHA-256 == pinned `wasm_sha256`) before EVERY
//! invocation by [`PluginRegistry::verify_for_invoke`]; any mismatch is fail-closed
//! ([`PluginError::TamperedWasm`] / [`PluginError::UnsafeFile`]).

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::PluginError;
use crate::manifest::{Capabilities, MAX_MANIFEST_BYTES, Manifest, parse_version};
use crate::proto::hex;
use crate::proto::{Hook, MAX_WASM_BYTES};
use crate::signing::{SignatureStatus, verify_manifest};

const MAX_REGISTRY_BYTES: u64 = 1024 * 1024;
const MAX_PLUGINS: usize = 64;

/// One approved, installed plugin (non-secret metadata only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledPlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub wasm_file: String,
    pub wasm_sha256: String,
    pub hooks: Vec<Hook>,
    pub capabilities: Capabilities,
    /// `"verified"` or `"unsigned"`.
    pub signature_status: String,
    pub signer_fingerprint: Option<String>,
    pub enabled: bool,
    pub installed_at_ms: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryFile {
    schema: u32,
    plugins: Vec<InstalledPlugin>,
}

/// What the user is asked to approve (returned by [`PluginRegistry::preview`]).
#[derive(Debug, Clone)]
pub struct InstallPreview {
    pub manifest: Manifest,
    pub signature: SignatureStatus,
    pub wasm_bytes: u64,
    /// Installed version this would replace, if any.
    pub upgrade_from: Option<String>,
}

/// A plugin that passed every pre-spawn check.
#[derive(Debug, Clone)]
pub struct VerifiedPlugin {
    pub id: String,
    pub version: String,
    pub wasm_path: PathBuf,
    pub wasm_sha256: String,
    pub hooks: Vec<Hook>,
    pub capabilities: Capabilities,
}

/// File-backed approval registry.
#[derive(Debug)]
pub struct PluginRegistry {
    root: PathBuf,
    lock: Mutex<()>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Reads a regular, non-symlink file of at most `cap` bytes (length checked before reading).
fn read_regular(path: &Path, cap: u64) -> Result<Vec<u8>, PluginError> {
    let meta = fs::symlink_metadata(path).map_err(|_| PluginError::Io)?;
    if !meta.file_type().is_file() || meta.len() > cap {
        return Err(PluginError::UnsafeFile);
    }
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    fs::File::open(path)
        .and_then(|f| f.take(cap + 1).read_to_end(&mut buf))
        .map_err(|_| PluginError::Io)?;
    if buf.len() as u64 > cap {
        return Err(PluginError::UnsafeFile);
    }
    Ok(buf)
}

impl PluginRegistry {
    /// Opens (without creating) a registry rooted at `root`.
    #[must_use]
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            lock: Mutex::new(()),
        }
    }

    /// Registry root directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn registry_path(&self) -> PathBuf {
        self.root.join("registry.json")
    }

    fn load(&self) -> Result<RegistryFile, PluginError> {
        let path = self.registry_path();
        if fs::symlink_metadata(&path).is_err() {
            return Ok(RegistryFile {
                schema: 1,
                plugins: Vec::new(),
            });
        }
        if !dm_platform::file_is_owner_only(&path).unwrap_or(false) {
            return Err(PluginError::UnsafeFile);
        }
        let bytes = read_regular(&path, MAX_REGISTRY_BYTES)?;
        let file: RegistryFile = serde_json::from_slice(&bytes).map_err(|_| PluginError::Io)?;
        if file.schema != 1 || file.plugins.len() > MAX_PLUGINS {
            return Err(PluginError::Io);
        }
        Ok(file)
    }

    fn store(&self, file: &RegistryFile) -> Result<(), PluginError> {
        let bytes = serde_json::to_vec_pretty(file).map_err(|_| PluginError::Io)?;
        fs::create_dir_all(&self.root).map_err(|_| PluginError::Io)?;
        dm_platform::write_secret_file_user_only(&self.registry_path(), &bytes)
            .map_err(|_| PluginError::Io)
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Reads and validates a package directory (`manifest.json` + the declared `.wasm`) without
    /// installing anything.
    ///
    /// # Errors
    /// Manifest / signature / hash / rollback / signer failures.
    pub fn preview(
        &self,
        dir: &Path,
        allow_unsigned: bool,
    ) -> Result<(InstallPreview, Vec<u8>), PluginError> {
        let _g = self.guard();
        self.preview_locked(dir, allow_unsigned)
    }

    fn preview_locked(
        &self,
        dir: &Path,
        allow_unsigned: bool,
    ) -> Result<(InstallPreview, Vec<u8>), PluginError> {
        let manifest_bytes = read_regular(&dir.join("manifest.json"), MAX_MANIFEST_BYTES as u64)?;
        let manifest = Manifest::parse(&manifest_bytes)?;
        let wasm = read_regular(&dir.join(&manifest.wasm_file), MAX_WASM_BYTES)?;
        if hex(&Sha256::digest(&wasm)) != manifest.wasm_sha256 {
            return Err(PluginError::TamperedWasm);
        }
        let signature = verify_manifest(&manifest)?;
        if matches!(signature, SignatureStatus::Unsigned) && !allow_unsigned {
            return Err(PluginError::UnsignedNotAllowed);
        }
        let existing = self
            .load()?
            .plugins
            .into_iter()
            .find(|p| p.id == manifest.id);
        let mut upgrade_from = None;
        if let Some(old) = existing {
            let (Some(new_v), Some(old_v)) = (
                parse_version(&manifest.version),
                parse_version(&old.version),
            ) else {
                return Err(PluginError::Rollback);
            };
            if new_v <= old_v {
                return Err(PluginError::Rollback);
            }
            let new_fp = match &signature {
                SignatureStatus::Verified { signer_fingerprint } => Some(signer_fingerprint),
                SignatureStatus::Unsigned => None,
            };
            if old.signer_fingerprint.as_ref() != new_fp {
                return Err(PluginError::SignerMismatch);
            }
            upgrade_from = Some(old.version);
        }
        let wasm_bytes = wasm.len() as u64;
        Ok((
            InstallPreview {
                manifest,
                signature,
                wasm_bytes,
                upgrade_from,
            },
            wasm,
        ))
    }

    /// Installs the package in `dir` after the caller proved explicit approval by passing the
    /// package's exact `wasm_sha256`.
    ///
    /// # Errors
    /// Everything [`Self::preview`] reports, plus [`PluginError::ApprovalMismatch`].
    pub fn install(
        &self,
        dir: &Path,
        allow_unsigned: bool,
        approve_sha256: &str,
    ) -> Result<InstalledPlugin, PluginError> {
        let _g = self.guard();
        let (preview, wasm) = self.preview_locked(dir, allow_unsigned)?;
        if approve_sha256 != preview.manifest.wasm_sha256 {
            return Err(PluginError::ApprovalMismatch);
        }
        let mut file = self.load()?;
        if preview.upgrade_from.is_none() && file.plugins.len() >= MAX_PLUGINS {
            return Err(PluginError::Io);
        }
        let m = preview.manifest;
        let plugin_dir = self.root.join(&m.id);
        fs::create_dir_all(&plugin_dir).map_err(|_| PluginError::Io)?;
        dm_platform::write_secret_file_user_only(&plugin_dir.join(&m.wasm_file), &wasm)
            .map_err(|_| PluginError::Io)?;
        let manifest_json = serde_json::to_vec_pretty(&m).map_err(|_| PluginError::Io)?;
        dm_platform::write_secret_file_user_only(&plugin_dir.join("manifest.json"), &manifest_json)
            .map_err(|_| PluginError::Io)?;
        let entry = InstalledPlugin {
            id: m.id.clone(),
            name: m.name,
            version: m.version,
            description: m.description,
            author: m.author,
            wasm_file: m.wasm_file,
            wasm_sha256: m.wasm_sha256,
            hooks: m.hooks,
            capabilities: m.capabilities,
            signature_status: preview.signature.as_str().to_owned(),
            signer_fingerprint: match preview.signature {
                SignatureStatus::Verified { signer_fingerprint } => Some(signer_fingerprint),
                SignatureStatus::Unsigned => None,
            },
            enabled: true,
            installed_at_ms: now_ms(),
        };
        file.plugins.retain(|p| p.id != entry.id);
        file.plugins.push(entry.clone());
        file.plugins.sort_by(|a, b| a.id.cmp(&b.id));
        self.store(&file)?;
        Ok(entry)
    }

    /// Lists installed plugins.
    ///
    /// # Errors
    /// [`PluginError::UnsafeFile`] if `registry.json` is not owner-only.
    pub fn list(&self) -> Result<Vec<InstalledPlugin>, PluginError> {
        let _g = self.guard();
        Ok(self.load()?.plugins)
    }

    /// Enables or disables a plugin.
    ///
    /// # Errors
    /// [`PluginError::NotFound`] for unknown ids.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<InstalledPlugin, PluginError> {
        let _g = self.guard();
        let mut file = self.load()?;
        let p = file
            .plugins
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or(PluginError::NotFound)?;
        p.enabled = enabled;
        let out = p.clone();
        self.store(&file)?;
        Ok(out)
    }

    /// Removes a plugin and its files.
    ///
    /// # Errors
    /// [`PluginError::NotFound`] for unknown ids.
    pub fn remove(&self, id: &str) -> Result<(), PluginError> {
        crate::manifest::validate_id(id)?;
        let _g = self.guard();
        let mut file = self.load()?;
        let before = file.plugins.len();
        file.plugins.retain(|p| p.id != id);
        if file.plugins.len() == before {
            return Err(PluginError::NotFound);
        }
        self.store(&file)?;
        let dir = self.root.join(id);
        if let Ok(meta) = fs::symlink_metadata(&dir)
            && meta.file_type().is_dir()
        {
            fs::remove_dir_all(&dir).map_err(|_| PluginError::Io)?;
        }
        Ok(())
    }

    /// Re-verifies an installed plugin (file type, permissions, size, pinned SHA-256, on-disk
    /// manifest consistency + signature). Does not require the plugin to be enabled.
    ///
    /// # Errors
    /// [`PluginError::TamperedWasm`], [`PluginError::UnsafeFile`], [`PluginError::NotFound`], ...
    pub fn verify(&self, id: &str) -> Result<VerifiedPlugin, PluginError> {
        crate::manifest::validate_id(id)?;
        let _g = self.guard();
        let entry = self
            .load()?
            .plugins
            .into_iter()
            .find(|p| p.id == id)
            .ok_or(PluginError::NotFound)?;
        let plugin_dir = self.root.join(&entry.id);
        let wasm_path = plugin_dir.join(&entry.wasm_file);
        if !dm_platform::file_is_owner_only(&wasm_path).unwrap_or(false) {
            return Err(PluginError::UnsafeFile);
        }
        let wasm = read_regular(&wasm_path, MAX_WASM_BYTES)?;
        if hex(&Sha256::digest(&wasm)) != entry.wasm_sha256 {
            return Err(PluginError::TamperedWasm);
        }
        let manifest_path = plugin_dir.join("manifest.json");
        if !dm_platform::file_is_owner_only(&manifest_path).unwrap_or(false) {
            return Err(PluginError::UnsafeFile);
        }
        let manifest = Manifest::parse(&read_regular(&manifest_path, MAX_MANIFEST_BYTES as u64)?)?;
        if manifest.id != entry.id
            || manifest.version != entry.version
            || manifest.wasm_sha256 != entry.wasm_sha256
            || manifest.capabilities != entry.capabilities
            || manifest.hooks != entry.hooks
        {
            return Err(PluginError::TamperedWasm);
        }
        let sig = verify_manifest(&manifest)?;
        if sig.as_str() != entry.signature_status {
            return Err(PluginError::SignatureInvalid);
        }
        Ok(VerifiedPlugin {
            id: entry.id,
            version: entry.version,
            wasm_path,
            wasm_sha256: entry.wasm_sha256,
            hooks: entry.hooks,
            capabilities: entry.capabilities,
        })
    }

    /// [`Self::verify`] plus the enabled/hook checks required before spawning the host.
    ///
    /// # Errors
    /// [`PluginError::Disabled`], [`PluginError::HookNotDeclared`] and every [`Self::verify`] error.
    pub fn verify_for_invoke(&self, id: &str, hook: Hook) -> Result<VerifiedPlugin, PluginError> {
        let entry = {
            let _g = self.guard();
            self.load()?
                .plugins
                .into_iter()
                .find(|p| p.id == id)
                .ok_or(PluginError::NotFound)?
        };
        if !entry.enabled {
            return Err(PluginError::Disabled);
        }
        if !entry.hooks.contains(&hook) {
            return Err(PluginError::HookNotDeclared);
        }
        self.verify(id)
    }
}
