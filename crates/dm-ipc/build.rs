//! Generates the embedded Web UI asset table (feature `web-ui` only).
//!
//! With `web-ui` OFF this script does nothing at all (no file is read, `apps/web/dist/` need not
//! exist). With `web-ui` ON it embeds every file of `apps/web/dist/` (override with the absolute
//! path in `DOWNDECK_WEB_DIST`) through `include_bytes!` into `$OUT_DIR/web_assets.rs` - no extra crate,
//! and a missing build fails with an actionable message instead of serving an empty UI.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "png" => "image/png",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn collect(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, base, out)?;
        } else if let Ok(rel) = path.strip_prefix(base) {
            let url = format!("/{}", rel.to_string_lossy().replace('\\', "/"));
            out.push((url, path));
        }
    }
    Ok(())
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=DOWNDECK_WEB_DIST");
    if env::var_os("CARGO_FEATURE_WEB_UI").is_none() {
        return;
    }
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let dist = env::var_os("DOWNDECK_WEB_DIST")
        .map_or_else(|| manifest.join("../../apps/web/dist"), PathBuf::from);
    println!("cargo:rerun-if-changed={}", dist.display());
    let dist = fs::canonicalize(&dist).unwrap_or(dist);
    assert!(
        dist.join("index.html").is_file(),
        "feature `web-ui` needs the built Web UI: `{}` has no index.html. \
         Run `npm ci --ignore-scripts && npm run build` in apps/web first \
         (or point DOWNDECK_WEB_DIST at a built dist directory).",
        dist.display()
    );
    let mut files = Vec::new();
    if let Err(e) = collect(&dist, &dist, &mut files) {
        panic!("cannot read the Web UI build `{}`: {e}", dist.display());
    }
    files.sort();
    let mut src = String::from("pub static ASSETS: &[Asset] = &[\n");
    for (url, path) in &files {
        let abs = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        let _ = writeln!(
            src,
            "    Asset {{ path: {url:?}, content_type: {:?}, bytes: include_bytes!({:?}) }},",
            content_type(url),
            abs.to_string_lossy()
        );
    }
    src.push_str("];\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_default()).join("web_assets.rs");
    if let Err(e) = fs::write(&out, src) {
        panic!("cannot write `{}`: {e}", out.display());
    }
}
