//! Daemon-side supervisor: spawns `downdeck-plugin-host` inside a [`ProcessTreeGuard`], mediates its
//! two capability calls and enforces the wall-clock watchdog.
//!
//! Security properties (each covered by `tests/hostile_plugins.rs`):
//! - the host is spawned with a **cleared environment**, piped stdin/stdout and no inherited
//!   secrets/handles; it is told only the module path + pinned SHA-256;
//! - every requested URL is checked against the plugin's approved `http_get_hosts` allow-list
//!   **before** any transport is touched; redirects must stay same-origin; private/loopback/link-local
//!   targets are refused by `dm-net` (`allow_private_network = false`); no cookies/auth headers;
//! - at most [`MAX_HTTP_CALLS`] `host_http_get` calls per invocation;
//! - the whole process tree is killed on timeout / protocol violation and always reaped, leaving
//!   no orphan.

use std::collections::BTreeMap;
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use dm_net::dm_core::error::NetError;
use dm_net::{SecureHttpTransport, TransportConfig};
use dm_platform::ProcessTreeGuard;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::error::PluginError;
use crate::frame::{FrameError, read_frame, write_msg};
use crate::manifest::Capabilities;
use crate::proto::{
    ErrorCode, FromHost, HTTP_CHUNK_BYTES, Hook, HostCall, HttpChunk, HttpFailure, Invoke,
    MAX_HTTP_CALLS, MAX_HTTP_RESPONSE_BYTES, MAX_INPUT_BYTES, MAX_LOG_BYTES, MAX_LOGS_PER_CALL,
    MAX_MEMORY_BYTES, MAX_URL_BYTES, PROTOCOL_VERSION, ToHost,
};
use crate::registry::VerifiedPlugin;

/// Default wall-clock watchdog.
pub const DEFAULT_WATCHDOG: Duration = Duration::from_secs(30);

/// Boxed future (no `async-trait` dependency).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Failure of one mediated fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchError {
    /// SSRF / policy block: aborts the invocation as `capability_denied`.
    Blocked,
    /// Any other failure: the guest sees `-1`.
    Failed,
}

/// Transport used for `host_http_get` (swap-able so tests can count network calls).
pub trait HttpFetcher: Send + Sync + 'static {
    /// Fetches `url` (already allow-list checked); body `<= max_bytes`, 2xx only.
    fn get<'a>(
        &'a self,
        url: &'a str,
        max_bytes: usize,
        deadline: Duration,
    ) -> BoxFuture<'a, Result<Vec<u8>, FetchError>>;
}

/// Production fetcher: `dm-net` [`SecureHttpTransport`] with `allow_private_network = false`,
/// no headers (hence no cookies/auth), same-origin-only redirects.
pub struct NetFetcher {
    transport: SecureHttpTransport,
}

impl NetFetcher {
    /// Builds the transport.
    ///
    /// # Errors
    /// [`PluginError::Internal`] if the TLS/DNS stack cannot initialise.
    pub fn new() -> Result<Self, PluginError> {
        SecureHttpTransport::new(TransportConfig::default())
            .map(|transport| Self { transport })
            .map_err(|_| PluginError::Internal)
    }

    /// Fetches through an existing transport. A clone shares the live DNS mode (`DoH`), NIC
    /// binding and VPN kill-switch, so plugin traffic obeys whatever the daemon has configured.
    #[must_use]
    pub const fn with_transport(transport: SecureHttpTransport) -> Self {
        Self { transport }
    }
}

impl HttpFetcher for NetFetcher {
    fn get<'a>(
        &'a self,
        url: &'a str,
        max_bytes: usize,
        deadline: Duration,
    ) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
        Box::pin(async move {
            let cancel = CancellationToken::new();
            let fut = self.transport.get_bounded(
                url,
                BTreeMap::new(),
                None,
                None,
                false,
                Some(url),
                max_bytes,
                cancel.clone(),
            );
            let Ok(res) = tokio::time::timeout(deadline, fut).await else {
                cancel.cancel();
                return Err(FetchError::Failed);
            };
            match res {
                Ok(resp) if (200..300).contains(&resp.status) => Ok(resp.body),
                Err(NetError::SsrfBlocked(_)) => Err(FetchError::Blocked),
                Ok(_) | Err(_) => Err(FetchError::Failed),
            }
        })
    }
}

/// Result of a successful invocation.
#[derive(Debug, Clone)]
pub struct InvokeResult {
    /// Guest output (JSON text, `<= 1 MiB`).
    pub output: String,
    pub fuel_used: u64,
    pub http_calls: u32,
    /// Sanitised guest log lines (`<= 32`, each `<= 512 B`).
    pub logs: Vec<(u8, String)>,
}

/// Spawns and supervises `downdeck-plugin-host`.
pub struct PluginSupervisor {
    host_exe: PathBuf,
    fetcher: Arc<dyn HttpFetcher>,
    watchdog: Duration,
    fuel: u64,
    max_memory_bytes: u64,
    on_spawn: Option<Arc<dyn Fn(u32) + Send + Sync>>,
}

impl PluginSupervisor {
    /// New supervisor with the production defaults (`30 s` watchdog, `50 M` fuel, `32 MiB`).
    #[must_use]
    pub fn new(host_exe: impl Into<PathBuf>, fetcher: Arc<dyn HttpFetcher>) -> Self {
        Self {
            host_exe: host_exe.into(),
            fetcher,
            watchdog: DEFAULT_WATCHDOG,
            fuel: crate::proto::DEFAULT_FUEL,
            max_memory_bytes: MAX_MEMORY_BYTES as u64,
            on_spawn: None,
        }
    }

    /// Overrides the watchdog (injectable for tests).
    #[must_use]
    pub const fn with_watchdog(mut self, d: Duration) -> Self {
        self.watchdog = d;
        self
    }

    /// Overrides the fuel budget (clamped by the host to `500 M`).
    #[must_use]
    pub const fn with_fuel(mut self, fuel: u64) -> Self {
        self.fuel = fuel;
        self
    }

    /// Observes the spawned host PID (tests use it to prove no orphan survives).
    #[must_use]
    pub fn with_spawn_observer(mut self, f: Arc<dyn Fn(u32) + Send + Sync>) -> Self {
        self.on_spawn = Some(f);
        self
    }

    /// Runs one hook of a [`VerifiedPlugin`] (the caller obtained it from
    /// `PluginRegistry::verify_for_invoke`, i.e. the module was re-hashed immediately before).
    ///
    /// # Errors
    /// [`PluginError`] with the exact containment outcome.
    pub async fn invoke(
        &self,
        plugin: &VerifiedPlugin,
        hook: Hook,
        input: String,
    ) -> Result<InvokeResult, PluginError> {
        if !plugin.hooks.contains(&hook) {
            return Err(PluginError::HookNotDeclared);
        }
        if input.len() > MAX_INPUT_BYTES {
            return Err(PluginError::InvalidRequest);
        }
        let job = Job {
            host_exe: self.host_exe.clone(),
            module: plugin.wasm_path.clone(),
            sha256: plugin.wasm_sha256.clone(),
            caps: plugin.capabilities.clone(),
            fetcher: Arc::clone(&self.fetcher),
            watchdog: self.watchdog,
            request: Invoke {
                v: PROTOCOL_VERSION,
                hook,
                input,
                fuel: self.fuel,
                max_memory_bytes: self.max_memory_bytes,
            },
            on_spawn: self.on_spawn.clone(),
            handle: tokio::runtime::Handle::current(),
        };
        tokio::task::spawn_blocking(move || job.run())
            .await
            .map_err(|_| PluginError::Internal)?
    }
}

struct Job {
    host_exe: PathBuf,
    module: PathBuf,
    sha256: String,
    caps: Capabilities,
    fetcher: Arc<dyn HttpFetcher>,
    watchdog: Duration,
    request: Invoke,
    on_spawn: Option<Arc<dyn Fn(u32) + Send + Sync>>,
    handle: tokio::runtime::Handle,
}

/// Exact-host allow-list check on a guest-supplied URL (before any transport call).
fn url_allowed(raw: &str, caps: &Capabilities) -> bool {
    if raw.len() > MAX_URL_BYTES {
        return false;
    }
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    caps.http_get_hosts.contains(&host)
}

impl Job {
    #[allow(clippy::too_many_lines)]
    fn run(self) -> Result<InvokeResult, PluginError> {
        let mut cmd = Command::new(checked_host_exe(&self.host_exe)?);
        cmd.arg("--module")
            .arg(&self.module)
            .arg("--sha256")
            .arg(&self.sha256)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        dm_platform::configure_command_process_group(&mut cmd);
        let mut child = cmd.spawn().map_err(|_| PluginError::SpawnFailed)?;
        if let Some(obs) = &self.on_spawn {
            obs(child.id());
        }
        let Ok(guard) = ProcessTreeGuard::attach(&child) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(PluginError::SpawnFailed);
        };
        let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = guard.terminate_tree();
            let _ = child.wait();
            return Err(PluginError::SpawnFailed);
        };

        let (tx, rx) = channel::<Result<Vec<u8>, FrameError>>();
        let reader = std::thread::spawn(move || {
            loop {
                let item = read_frame(&mut stdout);
                let stop = item.is_err();
                if tx.send(item).is_err() || stop {
                    break;
                }
            }
        });

        let result = self.drive(&mut stdin, &rx);

        // Always: kill the whole tree, reap the child, join the reader. No orphans.
        let _ = guard.terminate_tree();
        drop(stdin);
        let _ = child.wait();
        let _ = reader.join();
        result
    }

    fn drive<W: Write>(
        &self,
        stdin: &mut W,
        rx: &std::sync::mpsc::Receiver<Result<Vec<u8>, FrameError>>,
    ) -> Result<InvokeResult, PluginError> {
        let start = Instant::now();
        send(stdin, &ToHost::Invoke(self.request.clone()))?;

        let mut http_calls = 0u32;
        let mut logs: Vec<(u8, String)> = Vec::new();

        loop {
            let remaining = self.watchdog.saturating_sub(start.elapsed());
            let frame = match rx.recv_timeout(remaining) {
                Ok(Ok(f)) => f,
                Err(RecvTimeoutError::Timeout) => return Err(PluginError::DeadlineExceeded),
                Ok(Err(FrameError::TooLarge(_))) => return Err(PluginError::FrameTooLarge),
                Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(PluginError::Internal);
                }
            };
            let msg: FromHost = crate::frame::decode(&frame).map_err(|_| PluginError::Internal)?;
            match msg {
                FromHost::Done(outcome) => {
                    if outcome.ok {
                        let output = outcome.output.ok_or(PluginError::Internal)?;
                        return Ok(InvokeResult {
                            output,
                            fuel_used: outcome.fuel_used,
                            http_calls,
                            logs,
                        });
                    }
                    return Err(outcome
                        .error
                        .map_or(PluginError::Internal, PluginError::from));
                }
                FromHost::Call(HostCall::Log(l)) => {
                    if logs.len() < MAX_LOGS_PER_CALL as usize {
                        let mut msg = l.msg;
                        msg.truncate(MAX_LOG_BYTES);
                        logs.push((
                            l.level.min(4),
                            msg.chars().filter(|c| !c.is_control()).collect(),
                        ));
                    }
                }
                FromHost::Call(HostCall::HttpGet(call)) => {
                    http_calls += 1;
                    if http_calls > MAX_HTTP_CALLS {
                        return Err(PluginError::CapabilityLimitExceeded);
                    }
                    // A forbidden request ends the invocation here: the caller kills the
                    // process tree without asking the host to stop itself.
                    let reply = self.mediate_http(&call.url, start)?;
                    Self::send_reply(stdin, &reply)?;
                }
            }
        }
    }

    fn mediate_http(&self, url: &str, start: Instant) -> Result<Reply, PluginError> {
        if !url_allowed(url, &self.caps) {
            return Err(ErrorCode::CapabilityDenied.into());
        }
        let budget = self.watchdog.saturating_sub(start.elapsed());
        if budget.is_zero() {
            return Ok(Reply::Failed);
        }
        // The supervisor itself bounds the fetch by the remaining watchdog budget: a fetcher that
        // never answers can neither stall the invocation nor outlive the wall-clock deadline.
        let fetched = self.handle.block_on(async {
            tokio::time::timeout(
                budget,
                self.fetcher.get(url, MAX_HTTP_RESPONSE_BYTES, budget),
            )
            .await
        });
        match fetched {
            Ok(Ok(body)) => Ok(Reply::Body(body)),
            Ok(Err(FetchError::Blocked)) => Err(ErrorCode::CapabilityDenied.into()),
            Ok(Err(FetchError::Failed)) | Err(_) => Ok(Reply::Failed),
        }
    }

    fn send_reply<W: Write>(stdin: &mut W, reply: &Reply) -> Result<(), PluginError> {
        match reply {
            Reply::Failed => send(
                stdin,
                &ToHost::HttpFailure(HttpFailure {
                    code: ErrorCode::Internal,
                    fatal: false,
                }),
            ),
            Reply::Body(body) => {
                let mut chunks: Vec<&[u8]> = body.chunks(HTTP_CHUNK_BYTES).collect();
                if chunks.is_empty() {
                    chunks.push(&[]);
                }
                let last = chunks.len() - 1;
                for (i, c) in chunks.iter().enumerate() {
                    let seq = u32::try_from(i).map_err(|_| PluginError::Internal)?;
                    send(
                        stdin,
                        &ToHost::HttpResponse(HttpChunk {
                            status: 200,
                            seq,
                            last: i == last,
                            data_b64: B64.encode(c),
                        }),
                    )?;
                }
                Ok(())
            }
        }
    }
}

/// Writes one frame to the host. A pipe failure is not a verdict: a host that refuses the job
/// exits without draining stdin and its final frame is still waiting to be read, so the read loop
/// (bounded by the watchdog) decides the outcome.
fn send<W: Write>(stdin: &mut W, m: &ToHost) -> Result<(), PluginError> {
    match write_msg(stdin, m) {
        Ok(()) | Err(FrameError::Io(_)) => Ok(()),
        Err(FrameError::TooLarge(_)) => Err(PluginError::FrameTooLarge),
        Err(_) => Err(PluginError::Internal),
    }
}

enum Reply {
    Body(Vec<u8>),
    Failed,
}

/// Resolves the sandbox binary without ever consulting `PATH`: the path must be absolute, and a
/// symlink may not lead out of the directory it sits in.
fn checked_host_exe(path: &Path) -> Result<PathBuf, PluginError> {
    if !path.is_absolute() {
        return Err(PluginError::SpawnFailed);
    }
    let dir = path
        .parent()
        .and_then(|d| d.canonicalize().ok())
        .ok_or(PluginError::SpawnFailed)?;
    let real = path.canonicalize().map_err(|_| PluginError::SpawnFailed)?;
    if real.parent() != Some(dir.as_path()) || !real.is_file() {
        return Err(PluginError::SpawnFailed);
    }
    Ok(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(hosts: &[&str]) -> Capabilities {
        Capabilities {
            http_get_hosts: hosts.iter().map(|s| (*s).to_owned()).collect(),
            read_completed_metadata: false,
        }
    }

    #[test]
    fn allow_list_is_exact_and_strict() {
        let c = caps(&["cdn.example.test"]);
        assert!(url_allowed("https://cdn.example.test/a?b=c", &c));
        assert!(url_allowed("http://CDN.example.test:8080/", &c));
        for bad in [
            "https://evil.example.test/",
            "https://cdn.example.test.evil.test/",
            "https://sub.cdn.example.test/",
            "https://user:pw@cdn.example.test/",
            "https://cdn.example.test@evil.test/",
            "ftp://cdn.example.test/",
            "file:///etc/passwd",
            "http://127.0.0.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://[::1]/",
            "not a url",
            "",
        ] {
            assert!(!url_allowed(bad, &c), "{bad}");
        }
        assert!(!url_allowed(
            &format!("https://cdn.example.test/{}", "a".repeat(MAX_URL_BYTES)),
            &c
        ));
    }

    struct Blocking;
    impl HttpFetcher for Blocking {
        fn get<'a>(
            &'a self,
            _url: &'a str,
            _max_bytes: usize,
            _deadline: Duration,
        ) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
            Box::pin(async { Err(FetchError::Blocked) })
        }
    }

    /// A host that asks for something forbidden and then ignores the answer must still be cut
    /// off at once: the supervisor may not wait for it to report `Done`.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_capability_violation_ends_the_invocation_without_the_hosts_cooperation() {
        for url in ["https://evil.example.test/", "https://cdn.example.test/"] {
            let job = Job {
                host_exe: PathBuf::new(),
                module: PathBuf::new(),
                sha256: String::new(),
                caps: caps(&["cdn.example.test"]),
                fetcher: Arc::new(Blocking),
                watchdog: Duration::from_secs(2),
                request: Invoke {
                    v: PROTOCOL_VERSION,
                    hook: Hook::Extract,
                    input: "{}".into(),
                    fuel: 1,
                    max_memory_bytes: 1,
                },
                on_spawn: None,
                handle: tokio::runtime::Handle::current(),
            };
            let (tx, rx) = channel();
            let call = FromHost::Call(HostCall::HttpGet(crate::proto::HttpGetCall {
                url: url.to_owned(),
            }));
            tx.send(Ok(serde_json::to_vec(&call).unwrap())).unwrap();
            let result = tokio::task::spawn_blocking(move || {
                let mut stdin = Vec::new();
                job.drive(&mut stdin, &rx).map(|_| ())
            })
            .await
            .unwrap();
            assert_eq!(result.unwrap_err(), PluginError::CapabilityDenied, "{url}");
            drop(tx);
        }
    }

    #[test]
    fn the_host_binary_is_never_looked_up_on_the_search_path() {
        for bare in ["downdeck-plugin-host", "bin/downdeck-plugin-host", ""] {
            assert_eq!(
                checked_host_exe(std::path::Path::new(bare)).unwrap_err(),
                PluginError::SpawnFailed,
                "{bare}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_host_symlink_may_not_leave_its_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let (inside, outside) = (tmp.path().join("bin"), tmp.path().join("elsewhere"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("evil"), b"x").unwrap();
        std::fs::write(inside.join("real"), b"x").unwrap();
        let link = inside.join("downdeck-plugin-host");

        std::os::unix::fs::symlink(outside.join("evil"), &link).unwrap();
        assert_eq!(
            checked_host_exe(&link).unwrap_err(),
            PluginError::SpawnFailed
        );
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(inside.join("real"), &link).unwrap();
        assert!(checked_host_exe(&link).is_ok());
    }
}
