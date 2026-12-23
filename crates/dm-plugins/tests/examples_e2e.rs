//! Checked-in example plugins: fixture integrity + the full signed happy path
//! (install -> verify -> invoke -> disable -> remove).
#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use common::{Env, MockFetcher, SEED, sha_hex, supervisor};
use dm_plugins::error::PluginError;
use dm_plugins::manifest::{Capabilities, Manifest};
use dm_plugins::proto::Hook;
use dm_plugins::signing::sign_manifest_seed;

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins")
}

struct Example {
    dir: &'static str,
    id: &'static str,
    name: &'static str,
    description: &'static str,
    hooks: Vec<Hook>,
    hosts: Vec<String>,
    read_meta: bool,
}

fn examples() -> Vec<Example> {
    vec![
        Example {
            dir: "example-extractor",
            id: "example-extractor",
            name: "Example Extractor",
            description: "Fetches an index page from its approved host and returns https:// candidates.",
            hooks: vec![Hook::Extract],
            hosts: vec!["cdn.example.test".into()],
            read_meta: false,
        },
        Example {
            dir: "example-post-hook",
            id: "example-post-hook",
            name: "Example Post-Hook",
            description: "Annotates a completed download with a tag derived from its category.",
            hooks: vec![Hook::PostHook],
            hosts: vec![],
            read_meta: true,
        },
    ]
}

fn expected(e: &Example) -> (Vec<u8>, Manifest) {
    let wat_src = std::fs::read_to_string(examples_dir().join(e.dir).join("plugin.wat")).unwrap();
    let wasm = wat::parse_str(&wat_src).unwrap();
    let mut m = Manifest {
        schema: 1,
        id: e.id.into(),
        name: e.name.into(),
        version: "1.0.0".into(),
        description: e.description.into(),
        author: "Downdeck Contributors".into(),
        wasm_file: "plugin.wasm".into(),
        wasm_sha256: sha_hex(&wasm),
        hooks: e.hooks.clone(),
        capabilities: Capabilities {
            http_get_hosts: e.hosts.clone(),
            read_completed_metadata: e.read_meta,
        },
        signature_ed25519_b64: None,
        signer_pubkey_ed25519_b64: None,
    };
    // PUBLIC TEST KEY: the seed is committed on purpose; it is a fixture signer, never a trust anchor.
    sign_manifest_seed(&mut m, &SEED).unwrap();
    (wasm, m)
}

#[test]
fn checked_in_fixtures_match_their_wat_sources() {
    let regen = std::env::var_os("DOWNDECK_REGEN_FIXTURES").is_some();
    for e in examples() {
        let (wasm, m) = expected(&e);
        let dir = examples_dir().join(e.dir);
        if regen {
            std::fs::write(dir.join("plugin.wasm"), &wasm).unwrap();
            std::fs::write(
                dir.join("manifest.json"),
                serde_json::to_vec_pretty(&m).unwrap(),
            )
            .unwrap();
        }
        assert_eq!(
            std::fs::read(dir.join("plugin.wasm")).unwrap(),
            wasm,
            "{}: plugin.wasm is stale (run with DOWNDECK_REGEN_FIXTURES=1)",
            e.dir
        );
        let on_disk = Manifest::parse(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(on_disk, m, "{}: manifest.json is stale", e.dir);
    }
}

const INDEX_HTML: &[u8] = br#"<html><body>
<a href="https://cdn.example.test/files/a.zip">a</a>
<a href='https://cdn.example.test/files/b.iso'>b</a> plain text https://mirror.example.test/c.tar.gz.
<img src="http://insecure.example.test/ignored.png">
"quoted\" https://cdn.example.test/files/d.bin?x=1&y=2 </body></html>"#;

#[tokio::test(flavor = "multi_thread")]
async fn signed_examples_install_verify_invoke_disable_remove() {
    let env = Env::new();
    for e in examples() {
        let dir = examples_dir().join(e.dir);
        let (_, m) = expected(&e);
        let (preview, _) = env.registry.preview(&dir, false).unwrap();
        assert_eq!(preview.signature.as_str(), "verified");
        let installed = env.registry.install(&dir, false, &m.wasm_sha256).unwrap();
        assert_eq!(installed.signature_status, "verified");
        assert!(installed.enabled);
    }
    assert_eq!(env.registry.list().unwrap().len(), 2);

    // ---- extractor ----
    let (fetcher, calls) = MockFetcher::new(INDEX_HTML);
    let sup = supervisor(fetcher);
    let p = env
        .registry
        .verify_for_invoke("example-extractor", Hook::Extract)
        .unwrap();
    let r = sup
        .invoke(
            &p,
            Hook::Extract,
            r#"{"url":"https://cdn.example.test/"}"#.into(),
        )
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let out: serde_json::Value = serde_json::from_str(&r.output).unwrap();
    let c: Vec<&str> = out["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        c,
        [
            "https://cdn.example.test/files/a.zip",
            "https://cdn.example.test/files/b.iso",
            "https://mirror.example.test/c.tar.gz.",
            "https://cdn.example.test/files/d.bin?x=1&y=2",
        ]
    );
    assert_eq!(r.http_calls, 1);
    assert_eq!(r.logs.len(), 1);
    assert!(r.fuel_used > 0);

    // ---- post hook ----
    let p = env
        .registry
        .verify_for_invoke("example-post-hook", Hook::PostHook)
        .unwrap();
    let meta = r#"{"filename":"a.zip","total_bytes":1234,"blake3":"ab","sha256":"cd","category":"archive"}"#;
    let r = sup.invoke(&p, Hook::PostHook, meta.into()).await.unwrap();
    let out: serde_json::Value = serde_json::from_str(&r.output).unwrap();
    assert_eq!(out["tags"], serde_json::json!(["archive"]));
    assert_eq!(out["note"], "annotated by example-post-hook");
    // Unknown / hostile category falls back safely (no injection into the output JSON).
    for bad in [
        r#"{"category":"Arch\"ive"}"#,
        r#"{"category":"a b"}"#,
        r#"{"category":""}"#,
        r#"{"nothing":1}"#,
        r#"{"category":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#,
    ] {
        let r = sup.invoke(&p, Hook::PostHook, bad.into()).await.unwrap();
        let out: serde_json::Value = serde_json::from_str(&r.output).unwrap();
        assert_eq!(out["tags"], serde_json::json!(["uncategorized"]), "{bad}");
    }

    // ---- disable -> refused; remove -> gone ----
    env.registry
        .set_enabled("example-extractor", false)
        .unwrap();
    assert_eq!(
        env.registry
            .verify_for_invoke("example-extractor", Hook::Extract)
            .unwrap_err(),
        PluginError::Disabled
    );
    env.registry.remove("example-extractor").unwrap();
    env.registry.remove("example-post-hook").unwrap();
    assert_eq!(env.registry.list().unwrap().len(), 0);
    assert!(!env.registry.root().join("example-extractor").exists());
    assert_eq!(
        env.registry.verify("example-extractor").unwrap_err(),
        PluginError::NotFound
    );
}
