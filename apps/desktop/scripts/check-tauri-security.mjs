// Static Tauri security assertions (Phase 2 specs: tauri-desktop-shell / desktop-release-and-slos).
// Fails CI if the WebView attack surface or the thin-client boundary is widened.
//
//   node scripts/check-tauri-security.mjs          # run from apps/desktop (checks the repo files)
//
// `checkAll(inputs)` is pure so scripts/check-tauri-security.test.mjs can feed negative fixtures.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const TAURI_DIR = "src-tauri";

/** Permission prefixes that must never be granted to the WebView (plugins are Rust-side only). */
export const BANNED_PERMISSION_PREFIXES = [
  "http:",
  "fs:",
  "shell:",
  "dialog:",
  "opener:",
  "notification:",
  "updater:",
  "process:",
  "global-shortcut:",
  "clipboard-manager:",
  "os:",
  "store:",
  "window-state:",
];

/** Crates that must never appear in the desktop dependency graph or manifest. */
export const FORBIDDEN_MANIFEST_CRATES = [
  "tauri-plugin-http",
  "tauri-plugin-updater",
  "tauri-plugin-shell",
  "tauri-plugin-fs",
  "tauri-plugin-process",
  "tauri-plugin-global-shortcut",
  "tauri-plugin-clipboard-manager",
  "dm-core",
  "dm-db",
  "dm-net",
  "dm-storage",
  "dm-postproc",
  "dm-protocols",
  "roxmltree",
  "librqbit",
  "librqbit-bencode",
  "librqbit-core",
  "librqbit-dht",
  "librqbit-peer-protocol",
  "librqbit-utp",
  "librqbit-tracker-comms",
  "russh",
  "russh-sftp",
  "suppaftp",
  "hickory-resolver",
  "ssh2",
  "libssh2-sys",
  "axum-extra",
  "keyring-core",
  "reqwest",
  "ring",
  "openssl",
  "openssl-sys",
  "native-tls",
];

/**
 * Forbidden names in Cargo.lock. `reqwest` is deliberately absent: tauri 2.13.1 declares it for
 * android/ios only, so it appears in the lockfile but is never compiled for a Tier-1 desktop
 * target (enforced per target by `cargo tree` + `cargo deny` in ci.yml, finding F1).
 * `tauri-plugin-fs` is absent too: tauri-plugin-dialog depends on it for scope handling; it is
 * never registered (no `.plugin(tauri_plugin_fs::init())`, asserted on the sources below).
 */
export const FORBIDDEN_LOCK_CRATES = [
  "tauri-plugin-http",
  "tauri-plugin-updater",
  "tauri-plugin-shell",
  "tauri-plugin-clipboard-manager",
  "dm-core",
  "dm-db",
  "dm-net",
  "dm-storage",
  "dm-postproc",
  "dm-protocols",
  "roxmltree",
  "librqbit",
  "librqbit-bencode",
  "librqbit-core",
  "librqbit-dht",
  "librqbit-peer-protocol",
  "librqbit-utp",
  "librqbit-tracker-comms",
  "russh",
  "russh-sftp",
  "suppaftp",
  "hickory-resolver",
  "ssh2",
  "libssh2-sys",
  "axum-extra",
  "keyring-core",
  "ring",
  "openssl",
  "openssl-sys",
  "native-tls",
];

/** P7c: explicit opt-in native host commands required in main window only (never drop-basket). */
export const NATIVE_HOST_COMMANDS = [
  "native_host_status",
  "native_host_install_plan",
  "native_host_install",
  "native_host_uninstall",
];

/**
 * Exact least-privilege permission allow-list for the secondary on-demand drop-basket window.
 * The window has no title bar, so it may start a move of itself. No other `core:window:*`
 * permission is allowed, here or in the main window.
 */
export const DROP_BASKET_PERMISSIONS = [
  "core:event:allow-listen",
  "core:event:allow-unlisten",
  "core:window:allow-start-dragging",
  "allow-add-url",
  "allow-get-stats",
  "allow-get-connection-state",
  "allow-close-drop-basket",
  "allow-get-basket-recent",
];

/** Commands that only the window that asks where to save browser downloads may call. */
const SAVE_COMMANDS = [
  "allow-get-save-prompt",
  "allow-pick-save-folder",
  "allow-finish-save-prompt",
  "allow-discard-save-prompt",
];

/** Commands that only the window with the progress of new downloads may call. */
const PROGRESS_COMMANDS = [
  "allow-get-progress-window",
  "allow-arrange-progress-window",
  "allow-set-progress-options",
  "allow-dismiss-progress",
  "allow-open-downdeck",
  "allow-set-speed-limit",
];

/** The save window: its own commands and nothing else. */
export const SAVE_PERMISSIONS = [
  "core:event:allow-listen",
  "core:event:allow-unlisten",
  ...SAVE_COMMANDS,
];

/**
 * The progress window: its own commands, and of the main window's commands only those that act on
 * one download by its id.
 */
export const PROGRESS_PERMISSIONS = [
  "core:event:allow-listen",
  "core:event:allow-unlisten",
  ...PROGRESS_COMMANDS,
  "allow-set-inspected-download",
  "allow-pause-download",
  "allow-resume-download",
  "allow-cancel-download",
  "allow-open-file",
  "allow-reveal-in-folder",
];

/** Each secondary window with exactly the permissions it has. */
const SECONDARY = {
  "drop-basket": DROP_BASKET_PERMISSIONS,
  save: SAVE_PERMISSIONS,
  progress: PROGRESS_PERMISSIONS,
};

/** `["get_health", ...]` from build.rs `APP_COMMANDS`. */
export function parseBuildCommands(buildRs) {
  const m = /APP_COMMANDS\s*:\s*&\[&str\]\s*=\s*&\[([\s\S]*?)\]\s*;/.exec(buildRs);
  if (!m) return null;
  return [...m[1].matchAll(/"([a-z0-9_]+)"/g)].map((x) => x[1]);
}

/** `["get_health", ...]` from `generate_handler![commands::get_health, ...]` in lib.rs. */
export function parseHandlerCommands(libRs) {
  const m = /generate_handler!\s*\[([\s\S]*?)\]/.exec(libRs);
  if (!m) return null;
  return [...m[1].matchAll(/commands::([a-z0-9_]+)/g)].map((x) => x[1]);
}

/** Dependency crate names declared in any `[*dependencies]` table of a Cargo.toml (+ raw lines). */
export function parseManifestDeps(cargoToml) {
  const deps = new Map();
  let inDeps = false;
  for (const raw of cargoToml.split(/\r?\n/)) {
    const line = raw.trim();
    const table = /^\[(.+)\]$/.exec(line);
    if (table) {
      inDeps = /(^|\.)(dev-|build-)?dependencies$/.test(table[1]);
      // `[dependencies.foo]` style
      const sub = /(?:^|\.)(?:dev-|build-)?dependencies\.([A-Za-z0-9_-]+)$/.exec(table[1]);
      if (sub) deps.set(sub[1], "");
      continue;
    }
    if (!inDeps) continue;
    const kv = /^([A-Za-z0-9_-]+)\s*=\s*(.*)$/.exec(line);
    if (kv) deps.set(kv[1], kv[2]);
  }
  return deps;
}

function parseCsp(csp) {
  const directives = {};
  for (const part of csp.split(";").map((s) => s.trim()).filter(Boolean)) {
    const [name, ...vals] = part.split(/\s+/);
    directives[name] = vals;
  }
  return directives;
}

function checkConf(conf, fail) {
  const app = conf.app ?? {};
  const sec = app.security ?? {};
  if (app.withGlobalTauri !== false) fail("app.withGlobalTauri must be false");
  if (sec.freezePrototype !== true) fail("app.security.freezePrototype must be true");
  for (const k of [
    "dangerousDisableAssetCspModification",
    "dangerousRemoteDomainIpcAccess",
    "assetProtocol",
    "capabilities",
  ]) {
    if (sec[k] !== undefined && sec[k] !== false && !(Array.isArray(sec[k]) && sec[k].length === 0))
      fail(`app.security.${k} must be absent/false`);
  }
  const windows = app.windows ?? [];
  const main = windows.find((w) => w.label === "main");
  if (!main) fail('tauri.conf.json must declare a window labelled "main"');
  else if (main.create !== false)
    fail('windows[main].create must be false (the window is built in Rust by create_main_window)');
  if (windows.some((w) => w.label !== "main")) fail('only the "main" window may be declared');
  if (conf.build?.devUrl && !/^http:\/\/127\.0\.0\.1:\d+\/?$/.test(conf.build.devUrl))
    fail("build.devUrl must be loopback http://127.0.0.1:<port>");
  if (
    JSON.stringify(conf.bundle?.externalBin) !==
    JSON.stringify(["binaries/downdeck-daemon", "binaries/downdeck-native-host"])
  )
    fail('bundle.externalBin must be ["binaries/downdeck-daemon", "binaries/downdeck-native-host"]');

  // Only the third-party notices are installed beside the programs.
  if (JSON.stringify(conf.bundle?.resources) !== JSON.stringify({ "../public/licenses/*": "licenses/" }))
    fail('bundle.resources must be {"../public/licenses/*": "licenses/"}');

  const csp = typeof sec.csp === "string" ? sec.csp : null;
  if (!csp) return fail("app.security.csp must be a string");
  const d = parseCsp(csp);
  if (JSON.stringify(d["default-src"]) !== JSON.stringify(["'none'"])) fail("CSP default-src must be 'none'");
  for (const [name, vals] of Object.entries(d)) {
    for (const v of vals) {
      if (v === "'unsafe-eval'" || v === "'wasm-unsafe-eval'") fail(`CSP ${name} contains ${v}`);
      if (v === "'unsafe-inline'" && name !== "style-src-attr")
        fail(`CSP 'unsafe-inline' only allowed in style-src-attr (found in ${name})`);
      if ((v === "data:" || v === "blob:") && ["script-src", "script-src-elem", "script-src-attr", "default-src", "worker-src"].includes(name))
        fail(`CSP ${name} contains ${v} (CVE-2026-95626)`);
      if (v === "*" || /^https?:\/\/(?!ipc\.localhost$)/.test(v) || /^wss?:/.test(v))
        fail(`CSP ${name} allows remote origin ${v}`);
    }
  }
  if (d["script-src"]?.join(" ") !== "'self'") fail("CSP script-src must be exactly 'self'");
  if (!d["style-src-attr"]?.includes("'unsafe-inline'"))
    fail("CSP style-src-attr must allow 'unsafe-inline' (virtualizer transforms)");
  for (const n of ["style-src", "style-src-elem"])
    if (d[n]?.join(" ") !== "'self'") fail(`CSP ${n} must be exactly 'self'`);
  if (d["connect-src"]?.join(" ") !== "ipc: http://ipc.localhost")
    fail("CSP connect-src must be exactly `ipc: http://ipc.localhost`");
}

const CORE_PERMISSIONS = ["core:event:allow-listen", "core:event:allow-unlisten"];

function checkCapabilities(capabilities, buildCommands, fail) {
  const allowedPlain = new Set(buildCommands.map((c) => `allow-${c.replaceAll("_", "-")}`));
  const notMain = [...SAVE_COMMANDS, ...PROGRESS_COMMANDS];
  const allowedMain = new Set([...CORE_PERMISSIONS, ...allowedPlain]);
  for (const p of notMain) allowedMain.delete(p);
  const grantedMain = new Set();
  const entries = Object.entries(capabilities);
  if (entries.length === 0) fail("no capability files found");
  for (const [file, cap] of entries) {
    if (cap.remote) fail(`capabilities/${file}: remote capability not allowed`);
    if (cap.webviews) fail(`capabilities/${file}: webviews scoping is not used`);
    const wins = JSON.stringify(cap.windows);
    const isMain = file === "default.json";
    const label = file.replace(/\.json$/, "");
    const exact = Object.hasOwn(SECONDARY, label) ? SECONDARY[label] : undefined;
    if (isMain) {
      if (wins !== JSON.stringify(["main"]))
        fail(`capabilities/${file}: windows must be exactly ["main"]`);
    } else if (exact) {
      if (wins !== JSON.stringify([label]))
        fail(`capabilities/${file}: windows must be exactly ["${label}"]`);
    } else {
      fail(`capabilities/${file}: unexpected capability file (windows must be strictly ["main"], ["drop-basket"], ["save"] or ["progress"])`);
    }
    const allowSet = exact ? new Set(exact) : allowedMain;
    const seen = new Set();
    for (const p of cap.permissions ?? []) {
      const id = typeof p === "string" ? p : p?.identifier;
      if (typeof id !== "string") {
        fail(`capabilities/${file}: malformed permission entry`);
        continue;
      }
      if (typeof p !== "string") fail(`capabilities/${file}: scoped permission objects are not allowed (${id})`);
      const banned = BANNED_PERMISSION_PREFIXES.find((b) => id.startsWith(b));
      if (banned) fail(`capabilities/${file}: banned permission ${id}`);
      else if (!allowSet.has(id)) fail(`capabilities/${file}: permission ${id} is not on the allow-list`);
      seen.add(id);
      if (isMain) grantedMain.add(id);
    }
    for (const req of exact ?? []) {
      if (!seen.has(req)) fail(`capabilities/${file}: missing required minimal permission ${req}`);
    }
  }
  for (const label of Object.keys(SECONDARY))
    if (!capabilities[`${label}.json`]) fail(`capabilities/${label}.json is missing`);
  for (const c of allowedPlain) if (!notMain.includes(c) && !grantedMain.has(c)) fail(`no capability grants ${c} (command would be uncallable)`);
}

/** Pure checker. Returns an array of error strings (empty = pass). */
export function checkAll(inputs) {
  const errors = [];
  const fail = (m) => errors.push(m);
  const { conf, capabilities, pkg, cargoToml, cargoLock, buildRs, sources, ipcTs } = inputs;

  checkConf(conf, fail);

  const buildCommands = parseBuildCommands(buildRs);
  if (!buildCommands) {
    fail("build.rs: APP_COMMANDS list not found");
  } else {
    checkCapabilities(capabilities, buildCommands, fail);
    for (const cmd of NATIVE_HOST_COMMANDS) {
      if (!buildCommands.includes(cmd))
        fail(`build.rs: APP_COMMANDS missing required P7c command ${cmd}`);
    }
    const libRs = sources["src/lib.rs"] ?? "";
    const handler = parseHandlerCommands(libRs);
    if (!handler) fail("src/lib.rs: generate_handler! not found");
    else if (JSON.stringify([...handler].sort()) !== JSON.stringify([...buildCommands].sort()))
      fail("generate_handler! commands differ from build.rs APP_COMMANDS");
  }

  for (const sect of ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"]) {
    for (const name of Object.keys(pkg[sect] ?? {})) {
      if (name.startsWith("@tauri-apps/plugin-"))
        fail(`package.json ${sect}: ${name} (plugins are Rust-side only)`);
    }
  }

  const deps = parseManifestDeps(cargoToml);
  for (const c of FORBIDDEN_MANIFEST_CRATES) if (deps.has(c)) fail(`Cargo.toml depends on forbidden crate ${c}`);
  const tauriDecl = deps.get("tauri");
  if (tauriDecl === undefined) fail("Cargo.toml: tauri dependency missing");
  else {
    if (!/default-features\s*=\s*false/.test(tauriDecl)) fail("Cargo.toml: tauri must set default-features = false");
    if (/rustls-tls|"http"|native-tls|reqwest/.test(tauriDecl)) fail("Cargo.toml: tauri enables a network/TLS feature");
  }
  if (!/unsafe_code\s*=\s*"deny"/.test(cargoToml)) fail('Cargo.toml: [lints.rust] unsafe_code = "deny" required');
  if (!/unwrap_used\s*=\s*"deny"/.test(cargoToml)) fail('Cargo.toml: [lints.clippy] unwrap_used = "deny" required');

  const lockCrates = new Set([...cargoLock.matchAll(/^name = "([^"]+)"/gm)].map((m) => m[1]));
  for (const c of FORBIDDEN_LOCK_CRATES) if (lockCrates.has(c)) fail(`Cargo.lock contains forbidden crate ${c}`);

  for (const [path, src] of Object.entries(sources)) {
    const code = src.replace(/\/\/.*$/gm, "");
    if (/tauri_plugin_(http|updater|shell|fs|process|global_shortcut|clipboard_manager)\b/.test(code))
      fail(`${path}: forbidden plugin referenced`);
    if (/\bunsafe\s*(\{|fn\b|impl\b|trait\b)/.test(code)) fail(`${path}: unsafe code`);
  }
  // On Windows, a command on the main thread that creates a window waits for itself forever.
  const commandsRs = (sources["src/commands.rs"] ?? "").replace(/\/\/.*$/gm, "");
  for (const [, name, body] of commandsRs.matchAll(/#\[tauri::command\]\s*pub fn (\w+)([\s\S]*?)^}/gm)) {
    if (/\b(toggle_drop_basket_window|create_\w*window|show_main_window|WebviewWindowBuilder)\b/.test(body))
      fail(`src/commands.rs: ${name} creates a window and must be #[tauri::command(async)]`);
  }
  // An event that Rust never sends would leave the interface waiting in silence.
  const rust = Object.values(sources).join("\n").replace(/\/\/.*$/gm, "");
  const listened = [...ipcTs.matchAll(/\blisten<[^>]*(?:<[^>]*>)?[^>]*>\(\s*"([\w-]+)"/g)].map((m) => m[1]);
  if (listened.length === 0) fail("src/lib/ipc.ts: no event found");
  for (const name of listened)
    if (!new RegExp(`\\.emit\\(\\s*"${name}"`).test(rust)) fail(`src/lib/ipc.ts: Rust never sends the event "${name}"`);

  const windowRs = sources["src/window.rs"] ?? "";
  const navCount = (windowRs.match(/\.on_navigation\(/g) ?? []).length;
  const newWinCount = (windowRs.match(/\.on_new_window\(/g) ?? []).length;
  const windowCount = (windowRs.match(/WebviewWindowBuilder::(new|from_config)\(/g) ?? []).length;
  if (windowCount < 1) fail("src/window.rs: no window is built here");
  if (navCount !== windowCount) fail("src/window.rs: a window has no on_navigation guard");
  if (newWinCount !== windowCount) fail("src/window.rs: a window has no on_new_window deny");
  if (!/\.destroy\(\)/.test(windowRs)) fail("src/window.rs: window.destroy() missing (tray lifecycle)");
  if (/\.hide\(\)/.test(windowRs.replace(/\/\/.*$/gm, "")))
    fail("src/window.rs: window.hide() is forbidden (tray lifecycle must destroy the window)");
  if (/\.data_directory\(/.test(windowRs)) fail("src/window.rs: data_directory must stay unset (portable override)");
  if (!/prevent_exit\(\)/.test(sources["src/lib.rs"] ?? "")) fail("src/lib.rs: ExitRequested prevent_exit() guard missing");

  return errors;
}

function walkRs(dir, base = dir) {
  const out = {};
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) Object.assign(out, walkRs(p, base));
    else if (e.name.endsWith(".rs")) out[p.slice(base.length + 1).replaceAll("\\", "/")] = readFileSync(p, "utf8");
  }
  return out;
}

/** Reads the repo files (cwd = apps/desktop). */
export function loadInputs(root = ".") {
  const t = join(root, TAURI_DIR);
  const capDir = join(t, "capabilities");
  const capabilities = {};
  for (const f of existsSync(capDir) ? readdirSync(capDir) : []) {
    if (f.endsWith(".json")) capabilities[f] = JSON.parse(readFileSync(join(capDir, f), "utf8"));
  }
  return {
    conf: JSON.parse(readFileSync(join(t, "tauri.conf.json"), "utf8")),
    capabilities,
    pkg: JSON.parse(readFileSync(join(root, "package.json"), "utf8")),
    cargoToml: readFileSync(join(t, "Cargo.toml"), "utf8"),
    cargoLock: readFileSync(join(t, "Cargo.lock"), "utf8"),
    buildRs: readFileSync(join(t, "build.rs"), "utf8"),
    sources: walkRs(join(t, "src"), join(t)),
    ipcTs: readFileSync(join(root, "src/lib/ipc.ts"), "utf8"),
  };
}

const invokedDirectly =
  process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (invokedDirectly) {
  const errors = checkAll(loadInputs());
  if (errors.length) {
    console.error("Tauri security assertions FAILED:\n - " + errors.join("\n - "));
    process.exit(1);
  }
  console.log(
    "Tauri security assertions PASSED (conf, CSP, capability allow-list, handler/build.rs parity, npm plugins, manifest/lock bans, source guards).",
  );
}
