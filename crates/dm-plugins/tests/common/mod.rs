//! Shared helpers for the dm-plugins integration tests.
#![allow(dead_code, clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use dm_plugins::manifest::{Capabilities, Manifest};
use dm_plugins::proto::Hook;
use dm_plugins::registry::{PluginRegistry, VerifiedPlugin};
use dm_plugins::signing::sign_manifest_seed;
use dm_plugins::supervisor::{BoxFuture, FetchError, HttpFetcher, PluginSupervisor};
use sha2::{Digest, Sha256};

pub const HOST_EXE: &str = env!("CARGO_BIN_EXE_downdeck-plugin-host");
pub const SEED: [u8; 32] = [0x45; 32];

pub fn sha_hex(bytes: &[u8]) -> String {
    dm_plugins::proto::hex(&Sha256::digest(bytes))
}

pub fn wasm(wat_src: &str) -> Vec<u8> {
    wat::parse_str(wat_src).unwrap()
}

/// Writes `<dir>/manifest.json` + `<dir>/plugin.wasm`; signs with `seed` when given.
pub fn write_package(
    dir: &Path,
    id: &str,
    wasm: &[u8],
    hooks: Vec<Hook>,
    hosts: &[&str],
    seed: Option<[u8; 32]>,
) -> Manifest {
    std::fs::create_dir_all(dir).unwrap();
    let mut m = Manifest {
        schema: 1,
        id: id.into(),
        name: format!("{id} test plugin"),
        version: "1.0.0".into(),
        description: "test".into(),
        author: "tests".into(),
        wasm_file: "plugin.wasm".into(),
        wasm_sha256: sha_hex(wasm),
        hooks,
        capabilities: Capabilities {
            http_get_hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
            read_completed_metadata: false,
        },
        signature_ed25519_b64: None,
        signer_pubkey_ed25519_b64: None,
    };
    if let Some(seed) = seed {
        sign_manifest_seed(&mut m, &seed).unwrap();
    }
    m.validate().unwrap();
    std::fs::write(dir.join("plugin.wasm"), wasm).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&m).unwrap(),
    )
    .unwrap();
    m
}

pub struct Env {
    pub tmp: tempfile::TempDir,
    pub registry: PluginRegistry,
}

impl Env {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::open(tmp.path().join("plugins"));
        Self { tmp, registry }
    }

    pub fn src(&self, name: &str) -> PathBuf {
        self.tmp.path().join("src").join(name)
    }

    /// Builds + installs a package and returns it verified for `hook`.
    pub fn install(
        &self,
        id: &str,
        wat_src: &str,
        hook: Hook,
        hosts: &[&str],
        seed: Option<[u8; 32]>,
    ) -> VerifiedPlugin {
        let dir = self.src(id);
        let m = write_package(&dir, id, &wasm(wat_src), vec![hook], hosts, seed);
        self.registry
            .install(&dir, seed.is_none(), &m.wasm_sha256)
            .unwrap();
        self.registry.verify_for_invoke(id, hook).unwrap()
    }
}

/// Counting in-process fetcher (never touches the network).
pub struct MockFetcher {
    pub calls: Arc<AtomicU32>,
    pub body: Vec<u8>,
}

impl MockFetcher {
    pub fn new(body: &[u8]) -> (Arc<Self>, Arc<AtomicU32>) {
        let calls = Arc::new(AtomicU32::new(0));
        (
            Arc::new(Self {
                calls: Arc::clone(&calls),
                body: body.to_vec(),
            }),
            calls,
        )
    }
}

impl HttpFetcher for MockFetcher {
    fn get<'a>(
        &'a self,
        _url: &'a str,
        max_bytes: usize,
        _deadline: Duration,
    ) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let body = self.body.clone();
        Box::pin(async move {
            if body.len() > max_bytes {
                Err(FetchError::Failed)
            } else {
                Ok(body)
            }
        })
    }
}

pub fn supervisor(fetcher: Arc<dyn HttpFetcher>) -> PluginSupervisor {
    PluginSupervisor::new(HOST_EXE, fetcher)
}

pub const ALLOC: &str = r#"
  (global $bump (mut i32) (i32.const 1024))
  (func (export "downdeck_alloc") (param $n i32) (result i32)
    (local $p i32) (local.set $p (global.get $bump))
    (global.set $bump (i32.add (global.get $bump) (local.get $n))) (local.get $p))"#;
