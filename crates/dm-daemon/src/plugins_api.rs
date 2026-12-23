//! Daemon side of the WASM plugin SDK (feature `plugins`, default OFF).
//!
//! Owns the approval registry under `<data>/plugins` and the `downdeck-plugin-host` supervisor. Every
//! invocation re-verifies the installed module (`verify_for_invoke`) immediately before spawning.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dm_ipc::ApiError;
use dm_net::SecureHttpTransport;
use dm_plugins::error::PluginError;
use dm_plugins::proto::Hook;
use dm_plugins::registry::{InstalledPlugin, PluginRegistry};
use dm_plugins::supervisor::{InvokeResult, NetFetcher, PluginSupervisor};
use dm_protocol::ErrorCode;
use dm_protocol::v1::{
    PluginCapabilitiesView, PluginExtractResponse, PluginInstallRequest, PluginInstallResponse,
    PluginListResponse, PluginView,
};

/// Platform file name of the sandbox binary (installed next to `downdeck-daemon`).
pub const HOST_BINARY: &str = if cfg!(windows) {
    "downdeck-plugin-host.exe"
} else {
    "downdeck-plugin-host"
};

const MAX_EXTRACT_URL_BYTES: usize = 8192;

/// Non-secret metadata of a finished download handed to `post_hook` plugins.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CompletedMetadata {
    pub filename: String,
    pub total_bytes: u64,
    pub blake3: String,
    pub sha256: String,
    pub category: String,
}

/// Registry + supervisor pair used by the daemon.
#[derive(Clone)]
pub struct PluginService {
    registry: Arc<PluginRegistry>,
    supervisor: Arc<PluginSupervisor>,
}

impl PluginService {
    /// Production wiring: registry in `<data_dir>/plugins`, host binary next to this executable
    /// (never looked up on `PATH`), network through the daemon's own transport.
    ///
    /// # Errors
    /// If the daemon executable path cannot be resolved.
    pub fn new(data_dir: &Path, transport: &SecureHttpTransport) -> Result<Self, PluginError> {
        let exe = std::env::current_exe().map_err(|_| PluginError::SpawnFailed)?;
        let dir = exe.parent().ok_or(PluginError::SpawnFailed)?;
        Ok(Self::with_transport(
            data_dir.join("plugins"),
            dir.join(HOST_BINARY),
            transport,
        ))
    }

    /// Wiring against a shared transport: plugin requests follow its live `DoH`, NIC binding and
    /// VPN kill-switch settings.
    #[must_use]
    pub fn with_transport(root: PathBuf, host: PathBuf, transport: &SecureHttpTransport) -> Self {
        let fetcher = Arc::new(NetFetcher::with_transport(transport.clone()));
        Self::with_parts(root, PluginSupervisor::new(host, fetcher))
    }

    /// Explicit wiring (tests inject the host path and a fetcher).
    #[must_use]
    pub fn with_parts(root: PathBuf, supervisor: PluginSupervisor) -> Self {
        Self {
            registry: Arc::new(PluginRegistry::open(root)),
            supervisor: Arc::new(supervisor),
        }
    }

    /// The approval registry.
    #[must_use]
    pub fn registry(&self) -> &PluginRegistry {
        &self.registry
    }

    /// Runs file/registry work off the async executor.
    async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(&PluginRegistry) -> Result<T, PluginError> + Send + 'static,
    ) -> Result<T, PluginError> {
        let reg = Arc::clone(&self.registry);
        tokio::task::spawn_blocking(move || f(&reg))
            .await
            .map_err(|_| PluginError::Internal)?
    }

    /// `GET /v1/plugins`: every entry is re-verified so tampering is visible.
    pub async fn list(&self) -> Result<PluginListResponse, ApiError> {
        self.blocking(|reg| {
            let items = reg
                .list()?
                .into_iter()
                .map(|p| {
                    let integrity = reg
                        .verify(&p.id)
                        .map_or_else(|e| e.code(), |_| "ok")
                        .to_owned();
                    PluginView {
                        integrity,
                        ..view(p)
                    }
                })
                .collect();
            Ok(PluginListResponse { items })
        })
        .await
        .map_err(|e| api_error(&e))
    }

    /// `POST /v1/plugins/install`: preview, or install when `approve_sha256` is present.
    pub async fn install(
        &self,
        req: PluginInstallRequest,
    ) -> Result<PluginInstallResponse, ApiError> {
        self.blocking(move |reg| {
            let dir = PathBuf::from(&req.dir);
            if !dir.is_absolute() {
                return Err(PluginError::UnsafeFile);
            }
            let (preview, _) = reg.preview(&dir, req.allow_unsigned)?;
            let upgrade_from = preview.upgrade_from.clone();
            let wasm_bytes = preview.wasm_bytes;
            if let Some(sha) = req.approve_sha256.as_deref() {
                let installed = reg.install(&dir, req.allow_unsigned, sha)?;
                return Ok(PluginInstallResponse {
                    installed: true,
                    plugin: PluginView {
                        integrity: "ok".to_owned(),
                        ..view(installed)
                    },
                    wasm_bytes,
                    upgrade_from,
                });
            }
            let m = preview.manifest;
            let signer_fingerprint = match &preview.signature {
                dm_plugins::signing::SignatureStatus::Verified { signer_fingerprint } => {
                    Some(signer_fingerprint.clone())
                }
                dm_plugins::signing::SignatureStatus::Unsigned => None,
            };
            Ok(PluginInstallResponse {
                installed: false,
                plugin: PluginView {
                    id: m.id,
                    name: m.name,
                    version: m.version,
                    description: m.description,
                    author: m.author,
                    hooks: m.hooks.iter().map(|h| h.as_str().to_owned()).collect(),
                    capabilities: PluginCapabilitiesView {
                        http_get_hosts: m.capabilities.http_get_hosts,
                        read_completed_metadata: m.capabilities.read_completed_metadata,
                    },
                    wasm_sha256: m.wasm_sha256,
                    signature_status: preview.signature.as_str().to_owned(),
                    signer_fingerprint,
                    enabled: false,
                    installed_at_ms: 0,
                    integrity: String::new(),
                },
                wasm_bytes,
                upgrade_from,
            })
        })
        .await
        .map_err(|e| api_error(&e))
    }

    /// Enable / disable.
    pub async fn set_enabled(&self, id: String, enabled: bool) -> Result<PluginView, ApiError> {
        self.blocking(move |reg| reg.set_enabled(&id, enabled).map(view))
            .await
            .map_err(|e| api_error(&e))
    }

    /// Remove.
    pub async fn remove(&self, id: String) -> Result<(), ApiError> {
        self.blocking(move |reg| reg.remove(&id))
            .await
            .map_err(|e| api_error(&e))
    }

    /// Re-verifies `id` and runs `hook` once inside the sandbox.
    ///
    /// # Errors
    /// Every registry and containment outcome as [`PluginError`].
    pub async fn invoke(
        &self,
        id: &str,
        hook: Hook,
        input: String,
    ) -> Result<InvokeResult, PluginError> {
        let owned = id.to_owned();
        let plugin = self
            .blocking(move |reg| reg.verify_for_invoke(&owned, hook))
            .await?;
        self.supervisor.invoke(&plugin, hook, input).await
    }

    /// `POST /v1/plugins/{id}/extract`: one explicitly requested `extract` run. Nothing calls
    /// this automatically.
    pub async fn extract(&self, id: String, url: &str) -> Result<PluginExtractResponse, ApiError> {
        let parsed = (url.len() <= MAX_EXTRACT_URL_BYTES)
            .then(|| url::Url::parse(url).ok())
            .flatten()
            .filter(|u| {
                matches!(u.scheme(), "http" | "https")
                    && u.username().is_empty()
                    && u.password().is_none()
            })
            .ok_or_else(|| {
                ApiError::bad_request(
                    ErrorCode::InvalidUrl,
                    "extract needs an http(s) URL without credentials",
                )
            })?;
        let input = serde_json::json!({ "url": parsed.as_str() }).to_string();
        let run = self
            .invoke(&id, Hook::Extract, input)
            .await
            .map_err(|e| api_error(&e))?;
        let output = serde_json::from_str(&run.output).map_err(|_| {
            ApiError::conflict(
                ErrorCode::Conflict,
                "plugin_invalid_output: the plugin did not return JSON",
            )
        })?;
        Ok(PluginExtractResponse {
            plugin_id: id,
            output,
            http_calls: run.http_calls,
            fuel_used: run.fuel_used,
        })
    }

    /// Runs every enabled `post_hook` plugin that was granted `read_completed_metadata`.
    /// Failures are logged by closed code and never affect the download.
    pub async fn run_post_hooks(&self, meta: &CompletedMetadata) -> Vec<(String, InvokeResult)> {
        let Ok(plugins) = self.blocking(PluginRegistry::list).await else {
            tracing::warn!("plugin registry unavailable; post hooks skipped");
            return Vec::new();
        };
        let Ok(input) = serde_json::to_string(meta) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for p in plugins.into_iter().filter(|p| {
            p.enabled && p.hooks.contains(&Hook::PostHook) && p.capabilities.read_completed_metadata
        }) {
            match self.invoke(&p.id, Hook::PostHook, input.clone()).await {
                Ok(r) => {
                    tracing::info!(plugin = %p.id, output_bytes = r.output.len(), "post_hook plugin completed");
                    out.push((p.id, r));
                }
                Err(e) => {
                    tracing::warn!(plugin = %p.id, code = e.code(), "post_hook plugin failed");
                }
            }
        }
        out
    }
}

fn view(p: InstalledPlugin) -> PluginView {
    PluginView {
        id: p.id,
        name: p.name,
        version: p.version,
        description: p.description,
        author: p.author,
        hooks: p.hooks.iter().map(|h| h.as_str().to_owned()).collect(),
        capabilities: PluginCapabilitiesView {
            http_get_hosts: p.capabilities.http_get_hosts,
            read_completed_metadata: p.capabilities.read_completed_metadata,
        },
        wasm_sha256: p.wasm_sha256,
        signature_status: p.signature_status,
        signer_fingerprint: p.signer_fingerprint,
        enabled: p.enabled,
        installed_at_ms: p.installed_at_ms,
        integrity: String::new(),
    }
}

/// Maps the closed plugin error set onto the closed API envelope (fixed messages only).
fn api_error(e: &PluginError) -> ApiError {
    let message = format!("{}: {e}", e.code());
    match e {
        PluginError::NotFound => ApiError::not_found(message),
        PluginError::Io | PluginError::Internal | PluginError::SpawnFailed => {
            ApiError::internal(message)
        }
        _ => ApiError::conflict(ErrorCode::Conflict, message),
    }
}
