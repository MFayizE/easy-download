//! Author-side signing tool: `sign_plugin keygen <key-file>` /
//! `sign_plugin sign <key-file> <package-dir>`.

use std::path::Path;

use dm_plugins::manifest::{Manifest, validate_wasm_file};
use dm_plugins::signing::{generate_pkcs8, sign_manifest_pkcs8};
use sha2::{Digest, Sha256};

const USAGE: &str = "usage: sign_plugin keygen <key-file> | sign <key-file> <package-dir>";

fn keygen(key: &Path) -> Result<(), String> {
    if key.exists() {
        return Err("key file already exists; refusing to overwrite it".to_owned());
    }
    let pkcs8 = generate_pkcs8().map_err(|e| e.to_string())?;
    dm_platform::write_secret_file_user_only(key, &pkcs8).map_err(|e| e.to_string())
}

fn sign(key: &Path, dir: &Path) -> Result<(), String> {
    let pkcs8 = std::fs::read(key).map_err(|e| e.to_string())?;
    let path = dir.join("manifest.json");
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    // Not `Manifest::parse`: `wasm_sha256` is about to be recomputed and may be a placeholder.
    let mut m: Manifest = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    validate_wasm_file(&m.wasm_file).map_err(|e| e.to_string())?;
    let wasm = std::fs::read(dir.join(&m.wasm_file)).map_err(|e| e.to_string())?;
    m.wasm_sha256 = dm_plugins::proto::hex(&Sha256::digest(&wasm));
    sign_manifest_pkcs8(&mut m, &pkcs8).map_err(|e| e.to_string())?;
    m.validate().map_err(|e| e.to_string())?;
    let out = serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?;
    std::fs::write(path, out).map_err(|e| e.to_string())
}

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [cmd, key] if cmd == "keygen" => keygen(Path::new(key)),
        [cmd, key, dir] if cmd == "sign" => sign(Path::new(key), Path::new(dir)),
        _ => Err(USAGE.to_owned()),
    }
}
