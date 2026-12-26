//! Secret vault abstraction (`OD-4.3`, `T22`).
//!
//! - **Standard Mode:** Persists secrets strictly inside native OS credential stores
//!   (Windows Credential Manager, macOS Keychain, Linux Secret Service via pure-Rust
//!   `secret-service 6.0.0` `crypto-rust` — zero `openssl-sys`, zero `ring`, zero
//!   `RUSTSEC-2026-0370/0371/0372` notices!).
//! - **Portable Mode (`OD-4.3` — LOCKED):** Uses [`MemoryVault`] strictly in process
//!   RAM for the current session; NEVER touches the host OS keychain or USB disk.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use dm_protocol::Redacted;

/// Service namespace used inside OS credential stores.
pub const VAULT_SERVICE_NAME: &str = "io.github.mfayize.downdeck.vault";

/// Typed vault secret identifiers (never logged as plaintext values).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SecretKind {
    VirusTotalApiKey,
    WebhookSecret(String),
    ArchivePassword(String),
    S3AccessKey,
    S3SecretKey,
    HfToken,
    GithubToken,
    SshPrivateKey,
    SshPassphrase,
    SftpPassword,
    FtpPassword,
    /// API key of the saved remote with this id.
    RemoteApiKey(String),
    ProxyPassword,
    /// `name:password` for a site such as `https://example.com:8443`.
    SiteLogin(String),
}

impl SecretKind {
    /// Returns a stable, non-secret account key inside the OS credential store.
    pub fn account_key(&self) -> Result<String, VaultError> {
        match self {
            Self::VirusTotalApiKey => Ok("virustotal_api_key".to_owned()),
            Self::WebhookSecret(name) => {
                validate_secret_label(name)?;
                Ok(format!("webhook:{name}"))
            }
            Self::ArchivePassword(id) => {
                validate_secret_label(id)?;
                Ok(format!("archive_pw:{id}"))
            }
            Self::S3AccessKey => Ok("s3_access_key".to_owned()),
            Self::S3SecretKey => Ok("s3_secret_key".to_owned()),
            Self::HfToken => Ok("hf_token".to_owned()),
            Self::GithubToken => Ok("github_token".to_owned()),
            Self::SshPrivateKey => Ok("ssh_private_key".to_owned()),
            Self::SshPassphrase => Ok("ssh_passphrase".to_owned()),
            Self::SftpPassword => Ok("sftp_password".to_owned()),
            Self::FtpPassword => Ok("ftp_password".to_owned()),
            Self::RemoteApiKey(id) => {
                validate_secret_label(id)?;
                Ok(format!("remote:{id}"))
            }
            Self::ProxyPassword => Ok("proxy_password".to_owned()),
            Self::SiteLogin(site) => {
                // A site has colons of its own. It is the last part, so nothing is mixed up.
                if site.is_empty() || site.len() > 300 || site.chars().any(char::is_control) {
                    return Err(VaultError::InvalidKey(
                        "not the address of a site".to_owned(),
                    ));
                }
                Ok(format!("site_login:{site}"))
            }
        }
    }
}

fn validate_secret_label(label: &str) -> Result<(), VaultError> {
    if label.is_empty() || label.len() > 128 {
        return Err(VaultError::InvalidKey(
            "secret label must be 1..=128 bytes".to_owned(),
        ));
    }
    if label.chars().any(|c| c.is_control() || c == ':') {
        return Err(VaultError::InvalidKey(
            "secret label contains control char or ':'".to_owned(),
        ));
    }
    Ok(())
}

/// Errors returned by [`SecretVault`] operations (never embedding plaintext secrets).
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("invalid secret key: {0}")]
    InvalidKey(String),
    #[error("secret not found")]
    NotFound,
    #[error("OS credential store unavailable: {0}")]
    Unavailable(String),
    #[error("secret vault lock poisoned")]
    Internal,
}

/// Trait implemented by both [`MemoryVault`] (Portable Mode) and [`OsKeyringVault`].
pub trait SecretVault: Send + Sync {
    fn set(&self, kind: &SecretKind, secret: &Redacted<String>) -> Result<(), VaultError>;
    fn get(&self, kind: &SecretKind) -> Result<Option<Redacted<String>>, VaultError>;
    fn has(&self, kind: &SecretKind) -> Result<bool, VaultError> {
        Ok(self.get(kind)?.is_some())
    }
    fn delete(&self, kind: &SecretKind) -> Result<bool, VaultError>;
    /// Returns `true` when this vault is strictly session-memory only (Portable Mode).
    fn is_memory_only(&self) -> bool;
}

/// Session-only in-memory vault used unconditionally in Portable Mode (`OD-4.3`).
#[derive(Debug, Default, Clone)]
pub struct MemoryVault {
    entries: Arc<RwLock<HashMap<String, Redacted<String>>>>,
}

impl MemoryVault {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretVault for MemoryVault {
    fn set(&self, kind: &SecretKind, secret: &Redacted<String>) -> Result<(), VaultError> {
        let key = kind.account_key()?;
        let mut guard = self.entries.write().map_err(|_| VaultError::Internal)?;
        guard.insert(key, secret.clone());
        Ok(())
    }

    fn get(&self, kind: &SecretKind) -> Result<Option<Redacted<String>>, VaultError> {
        let key = kind.account_key()?;
        let guard = self.entries.read().map_err(|_| VaultError::Internal)?;
        Ok(guard.get(&key).cloned())
    }

    fn delete(&self, kind: &SecretKind) -> Result<bool, VaultError> {
        let key = kind.account_key()?;
        let mut guard = self.entries.write().map_err(|_| VaultError::Internal)?;
        Ok(guard.remove(&key).is_some())
    }

    fn is_memory_only(&self) -> bool {
        true
    }
}

/// Native OS credential-store vault used in Standard Mode only.
#[derive(Debug, Default, Clone)]
pub struct OsKeyringVault;

impl OsKeyringVault {
    pub fn new() -> Self {
        Self
    }
}

/// Selects the appropriate vault strictly honoring Portable Mode (`OD-4.3`):
/// - `is_portable == true` -> [`MemoryVault`] (zero OS keychain writes, zero USB disk writes).
/// - `is_portable == false` -> [`OsKeyringVault`].
pub fn build_default_vault(is_portable: bool) -> Arc<dyn SecretVault> {
    if is_portable {
        Arc::new(MemoryVault::new())
    } else {
        Arc::new(OsKeyringVault::new())
    }
}

#[cfg(target_os = "windows")]
mod platform_impl {
    use super::{Redacted, SecretKind, VAULT_SERVICE_NAME, VaultError};

    fn store() -> Result<std::sync::Arc<windows_native_keyring_store::Store>, VaultError> {
        windows_native_keyring_store::Store::new()
            .map_err(|e| VaultError::Unavailable(e.to_string()))
    }

    pub fn set(kind: &SecretKind, secret: &Redacted<String>) -> Result<(), VaultError> {
        use keyring_core::api::CredentialStoreApi as _;
        let account = kind.account_key()?;
        let entry = store()?
            .build(VAULT_SERVICE_NAME, &account, None)
            .map_err(|e| VaultError::Unavailable(e.to_string()))?;
        entry
            .set_password(secret.expose_secret())
            .map_err(|e| VaultError::Unavailable(e.to_string()))
    }

    pub fn get(kind: &SecretKind) -> Result<Option<Redacted<String>>, VaultError> {
        use keyring_core::api::CredentialStoreApi as _;
        let account = kind.account_key()?;
        let entry = store()?
            .build(VAULT_SERVICE_NAME, &account, None)
            .map_err(|e| VaultError::Unavailable(e.to_string()))?;
        match entry.get_password() {
            Ok(pw) => Ok(Some(Redacted::new(pw))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(VaultError::Unavailable(e.to_string())),
        }
    }

    pub fn delete(kind: &SecretKind) -> Result<bool, VaultError> {
        use keyring_core::api::CredentialStoreApi as _;
        let account = kind.account_key()?;
        let entry = store()?
            .build(VAULT_SERVICE_NAME, &account, None)
            .map_err(|e| VaultError::Unavailable(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring_core::Error::NoEntry) => Ok(false),
            Err(e) => Err(VaultError::Unavailable(e.to_string())),
        }
    }
}

#[cfg(target_os = "macos")]
mod platform_impl {
    use super::{Redacted, SecretKind, VAULT_SERVICE_NAME, VaultError};
    use keyring_core::api::CredentialStoreApi as _;

    fn store() -> Result<std::sync::Arc<apple_native_keyring_store::keychain::Store>, VaultError> {
        apple_native_keyring_store::keychain::Store::new()
            .map_err(|e| VaultError::Unavailable(e.to_string()))
    }

    pub fn set(kind: &SecretKind, secret: &Redacted<String>) -> Result<(), VaultError> {
        let account = kind.account_key()?;
        let entry = store()?
            .build(VAULT_SERVICE_NAME, &account, None)
            .map_err(|e| VaultError::Unavailable(e.to_string()))?;
        entry
            .set_password(secret.expose_secret())
            .map_err(|e| VaultError::Unavailable(e.to_string()))
    }

    pub fn get(kind: &SecretKind) -> Result<Option<Redacted<String>>, VaultError> {
        let account = kind.account_key()?;
        let entry = store()?
            .build(VAULT_SERVICE_NAME, &account, None)
            .map_err(|e| VaultError::Unavailable(e.to_string()))?;
        match entry.get_password() {
            Ok(pw) => Ok(Some(Redacted::new(pw))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(VaultError::Unavailable(e.to_string())),
        }
    }

    pub fn delete(kind: &SecretKind) -> Result<bool, VaultError> {
        let account = kind.account_key()?;
        let entry = store()?
            .build(VAULT_SERVICE_NAME, &account, None)
            .map_err(|e| VaultError::Unavailable(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring_core::Error::NoEntry) => Ok(false),
            Err(e) => Err(VaultError::Unavailable(e.to_string())),
        }
    }
}

#[cfg(target_os = "linux")]
mod platform_impl {
    use std::collections::HashMap;

    use super::{Redacted, SecretKind, VAULT_SERVICE_NAME, VaultError};
    use secret_service::{EncryptionType, SecretService};

    fn run_rt<F, T>(fut: F) -> Result<T, VaultError>
    where
        F: std::future::Future<Output = Result<T, VaultError>> + Send + 'static,
        T: Send + 'static,
    {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| VaultError::Unavailable(e.to_string()))?;
                let _ = handle;
                rt.block_on(fut)
            })
            .join()
            .map_err(|_| VaultError::Internal)?
        } else {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            rt.block_on(fut)
        }
    }

    fn attrs_for(account: &str) -> HashMap<&str, &str> {
        let mut map = HashMap::new();
        map.insert("service", VAULT_SERVICE_NAME);
        map.insert("account", account);
        map
    }

    pub fn set(kind: &SecretKind, secret: &Redacted<String>) -> Result<(), VaultError> {
        let account = kind.account_key()?;
        let bytes = secret.expose_secret().as_bytes().to_vec();
        run_rt(async move {
            let ss = SecretService::connect(EncryptionType::Dh)
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            let collection = ss
                .get_default_collection()
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            if collection
                .is_locked()
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?
            {
                collection
                    .unlock()
                    .await
                    .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            }
            let attrs = attrs_for(&account);
            collection
                .create_item(
                    &format!("Downdeck ({account})"),
                    attrs,
                    &bytes,
                    true,
                    "text/plain",
                )
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            Ok(())
        })
    }

    pub fn get(kind: &SecretKind) -> Result<Option<Redacted<String>>, VaultError> {
        let account = kind.account_key()?;
        run_rt(async move {
            let ss = SecretService::connect(EncryptionType::Dh)
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            let collection = ss
                .get_default_collection()
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            let attrs = attrs_for(&account);
            let items = collection
                .search_items(attrs)
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            let Some(item) = items.into_iter().next() else {
                return Ok(None);
            };
            if item
                .is_locked()
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?
            {
                item.unlock()
                    .await
                    .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            }
            let raw = item
                .get_secret()
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            let text = String::from_utf8(raw)
                .map_err(|_| VaultError::Unavailable("non-utf8 secret".to_owned()))?;
            Ok(Some(Redacted::new(text)))
        })
    }

    pub fn delete(kind: &SecretKind) -> Result<bool, VaultError> {
        let account = kind.account_key()?;
        run_rt(async move {
            let ss = SecretService::connect(EncryptionType::Dh)
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            let collection = ss
                .get_default_collection()
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            let attrs = attrs_for(&account);
            let items = collection
                .search_items(attrs)
                .await
                .map_err(|e| VaultError::Unavailable(e.to_string()))?;
            let mut deleted = false;
            for item in items {
                item.delete()
                    .await
                    .map_err(|e| VaultError::Unavailable(e.to_string()))?;
                deleted = true;
            }
            Ok(deleted)
        })
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
mod platform_impl {
    use super::{Redacted, SecretKind, VaultError};
    pub fn set(_kind: &SecretKind, _secret: &Redacted<String>) -> Result<(), VaultError> {
        Err(VaultError::Unavailable("unsupported OS".to_owned()))
    }
    pub fn get(_kind: &SecretKind) -> Result<Option<Redacted<String>>, VaultError> {
        Err(VaultError::Unavailable("unsupported OS".to_owned()))
    }
    pub fn delete(_kind: &SecretKind) -> Result<bool, VaultError> {
        Err(VaultError::Unavailable("unsupported OS".to_owned()))
    }
}

impl SecretVault for OsKeyringVault {
    fn set(&self, kind: &SecretKind, secret: &Redacted<String>) -> Result<(), VaultError> {
        platform_impl::set(kind, secret)
    }

    fn get(&self, kind: &SecretKind) -> Result<Option<Redacted<String>>, VaultError> {
        platform_impl::get(kind)
    }

    fn delete(&self, kind: &SecretKind) -> Result<bool, VaultError> {
        platform_impl::delete(kind)
    }

    fn is_memory_only(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod default_vault_tests {
    use super::build_default_vault;

    /// Only portable mode keeps secrets in memory; an installed daemon uses the system's store.
    #[test]
    fn an_installed_daemon_uses_the_credential_store_of_the_system() {
        assert!(!build_default_vault(false).is_memory_only());
        assert!(build_default_vault(true).is_memory_only());
    }

    /// Writes to the real store, so it runs only where CI asks for it.
    #[cfg(windows)]
    #[test]
    fn the_key_of_a_saved_remote_survives_in_the_system_store() {
        use super::SecretKind;
        use dm_protocol::Redacted;
        if std::env::var_os("DOWNDECK_TEST_OS_KEYRING").is_none() {
            eprintln!("SKIPPED: set DOWNDECK_TEST_OS_KEYRING=1 to use the real credential store");
            return;
        }
        let kind = SecretKind::RemoteApiKey(format!("downdeck-test-{}", std::process::id()));
        let first = build_default_vault(false);
        first
            .set(&kind, &Redacted::new("SENTINEL-KEY".to_owned()))
            .expect("set");
        // Another instance finds it: it is not in the memory of the first.
        let second = build_default_vault(false);
        let found = second.get(&kind).expect("get").expect("a key");
        assert_eq!(found.expose_secret(), "SENTINEL-KEY");
        assert!(second.delete(&kind).expect("delete"));
        assert!(first.get(&kind).expect("get").is_none());
    }
}
