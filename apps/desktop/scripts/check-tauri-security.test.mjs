// Negative-fixture tests: every weakening of the Tauri security posture must fail loudly.
import { describe, expect, it } from "vitest";
import { checkAll, loadInputs, parseBuildCommands, parseHandlerCommands } from "./check-tauri-security.mjs";

const base = () => structuredClone(loadInputs("."));
const failsWith = (mutate, needle) => {
  const inputs = base();
  mutate(inputs);
  const errors = checkAll(inputs);
  expect(errors.length, `expected failure containing "${needle}"`).toBeGreaterThan(0);
  expect(errors.join("\n")).toContain(needle);
};
const setCsp = (inputs, fn) => {
  inputs.conf.app.security.csp = fn(inputs.conf.app.security.csp);
};
const cap = (inputs) => inputs.capabilities["default.json"];
const basketCap = (inputs) => inputs.capabilities["drop-basket.json"];

describe("positive baseline", () => {
  it("passes on the real repository files", () => {
    expect(checkAll(base())).toEqual([]);
  });
  it("parses build.rs commands and handler commands identically", () => {
    const i = base();
    expect([...parseHandlerCommands(i.sources["src/lib.rs"])].sort()).toEqual(
      [...parseBuildCommands(i.buildRs)].sort(),
    );
  });
});

describe("CSP negative fixtures", () => {
  it("rejects data: in script-src", () =>
    failsWith((i) => setCsp(i, (c) => c.replace("script-src 'self'", "script-src 'self' data:")), "CVE-2026-95626"));
  it("rejects blob: in script-src", () =>
    failsWith((i) => setCsp(i, (c) => c.replace("script-src 'self'", "script-src 'self' blob:")), "blob:"));
  it("rejects blob: in default-src", () =>
    failsWith((i) => setCsp(i, (c) => c.replace("default-src 'none'", "default-src 'none' blob:")), "default-src"));
  it("rejects 'unsafe-eval'", () =>
    failsWith((i) => setCsp(i, (c) => c.replace("script-src 'self'", "script-src 'self' 'unsafe-eval'")), "unsafe-eval"));
  it("rejects 'unsafe-inline' in style-src-elem", () =>
    failsWith((i) => setCsp(i, (c) => c.replace("style-src-elem 'self'", "style-src-elem 'self' 'unsafe-inline'")), "style-src-elem"));
  it("rejects 'unsafe-inline' in style-src and script-src", () => {
    failsWith((i) => setCsp(i, (c) => c.replace("style-src 'self'", "style-src 'self' 'unsafe-inline'")), "'unsafe-inline' only allowed in style-src-attr");
    failsWith((i) => setCsp(i, (c) => c.replace("script-src 'self'", "script-src 'self' 'unsafe-inline'")), "'unsafe-inline' only allowed in style-src-attr");
  });
  it("rejects a missing style-src-attr 'unsafe-inline'", () =>
    failsWith((i) => setCsp(i, (c) => c.replace("style-src-attr 'unsafe-inline'", "style-src-attr 'self'")), "style-src-attr"));
  it("rejects remote origins and wildcards", () => {
    failsWith((i) => setCsp(i, (c) => c.replace("connect-src ipc:", "connect-src ipc: https://evil.example")), "remote origin");
    failsWith((i) => setCsp(i, (c) => c.replace("img-src 'self'", "img-src *")), "remote origin");
    failsWith((i) => setCsp(i, (c) => c.replace("connect-src ipc:", "connect-src ws://x.test ipc:")), "remote origin");
  });
  it("rejects a non-'none' default-src and a missing CSP", () => {
    failsWith((i) => setCsp(i, (c) => c.replace("default-src 'none'", "default-src 'self'")), "default-src must be 'none'");
    failsWith((i) => { delete i.conf.app.security.csp; }, "csp must be a string");
  });
});

describe("tauri.conf.json negative fixtures", () => {
  it("rejects withGlobalTauri, dangerous flags, prototype freeze off, bad window/devUrl/sidecar", () => {
    failsWith((i) => { i.conf.app.withGlobalTauri = true; }, "withGlobalTauri");
    failsWith((i) => { i.conf.app.security.dangerousRemoteDomainIpcAccess = [{ domain: "x.test" }]; }, "dangerousRemoteDomainIpcAccess");
    failsWith((i) => { i.conf.app.security.dangerousDisableAssetCspModification = true; }, "dangerousDisableAssetCspModification");
    failsWith((i) => { i.conf.app.security.freezePrototype = false; }, "freezePrototype");
    failsWith((i) => { i.conf.app.windows[0].create = true; }, "create must be false");
    failsWith((i) => { i.conf.app.windows.push({ label: "evil" }); }, "only the \"main\" window");
    failsWith((i) => { i.conf.build.devUrl = "http://0.0.0.0:1420"; }, "devUrl");
    failsWith((i) => { i.conf.bundle.externalBin = ["binaries/other"]; }, "externalBin");
    failsWith((i) => { i.conf.bundle.resources = { "../../../": "all/" }; }, "bundle.resources");
    failsWith((i) => { delete i.conf.bundle.resources; }, "bundle.resources");
    failsWith((i) => { i.conf.bundle.externalBin = ["binaries/downdeck-daemon"]; }, "externalBin");
    failsWith(
      (i) => {
        i.conf.bundle.externalBin = [
          "binaries/downdeck-daemon",
          "binaries/downdeck-native-host",
          "binaries/extra",
        ];
      },
      "externalBin",
    );
  });
});

describe("capability negative fixtures", () => {
  for (const banned of [
    "http:default",
    "fs:default",
    "fs:allow-write-file",
    "shell:allow-execute",
    "dialog:default",
    "dialog:allow-open",
    "opener:default",
    "opener:allow-open-url",
    "notification:default",
    "updater:default",
    "updater:allow-check",
    "process:allow-exit",
    "clipboard-manager:default",
    "clipboard-manager:allow-read-text",
  ]) {
    it(`rejects ${banned}`, () =>
      failsWith((i) => { cap(i).permissions.push(banned); }, `banned permission ${banned}`));
  }
  it("rejects permissions that are not on the allow-list (even if not banned by prefix)", () =>
    failsWith((i) => { cap(i).permissions.push("core:window:allow-close"); }, "not on the allow-list"));
  it("rejects scoped permission objects", () =>
    failsWith((i) => { cap(i).permissions.push({ identifier: "allow-get-health", allow: [{ path: "**" }] }); }, "scoped permission objects"));
  it("rejects remote capabilities, extra windows, and missing command grants", () => {
    failsWith((i) => { cap(i).remote = { urls: ["https://example.com"] }; }, "remote capability");
    failsWith((i) => { cap(i).windows = ["*"]; }, "windows must be exactly");
    failsWith((i) => { cap(i).permissions = cap(i).permissions.filter((p) => p !== "allow-get-health"); }, "allow-get-health");
  });
  it("enforces least-privilege isolation on drop-basket capability", () => {
    failsWith((i) => { basketCap(i).windows = ["*"]; }, 'windows must be exactly ["drop-basket"]');
    failsWith((i) => { basketCap(i).windows = ["main", "drop-basket"]; }, 'windows must be exactly ["drop-basket"]');
    failsWith((i) => { basketCap(i).permissions.push("allow-delete-download"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-open-file"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-relink-download"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-create-rule"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-update-schedule"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-check-for-updates"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-open-downloaded-update"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-native-host-install"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-preview-media"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-vault-set-secret"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-trigger-power-action-now"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-native-host-uninstall"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-native-host-status"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("allow-native-host-install-plan"); }, "not on the allow-list");
    failsWith((i) => { basketCap(i).permissions.push("opener:allow-open-path"); }, "banned permission");
    failsWith((i) => { i.capabilities["extra.json"] = { windows: ["main"], permissions: [] }; }, "unexpected capability file");
  });
  it("gives the save window its own commands, and those to no other window", () => {
    const saveCap = (i) => i.capabilities["save.json"];
    failsWith((i) => { saveCap(i).windows = ["main", "save"]; }, 'windows must be exactly ["save"]');
    for (const other of ["allow-relink-download", "allow-open-file", "allow-pick-directory", "core:window:allow-close"])
      failsWith((i) => { saveCap(i).permissions.push(other); }, "not on the allow-list");
    failsWith((i) => { saveCap(i).permissions.pop(); }, "missing required minimal permission");
    failsWith((i) => { delete i.capabilities["save.json"]; }, "save.json is missing");
    for (const own of ["allow-finish-save-prompt", "allow-discard-save-prompt"]) {
      failsWith((i) => { cap(i).permissions.push(own); }, "not on the allow-list");
      failsWith((i) => { basketCap(i).permissions.push(own); }, "not on the allow-list");
    }
  });
  it("gives the progress window its own commands and those for one download, and no more", () => {
    const progressCap = (i) => i.capabilities["progress.json"];
    const saveCap = (i) => i.capabilities["save.json"];
    failsWith((i) => { progressCap(i).windows = ["main", "progress"]; }, 'windows must be exactly ["progress"]');
    for (const other of [
      "allow-delete-download",
      "allow-relink-download",
      "allow-add-url",
      "allow-update-settings",
      "allow-update-ui-preferences",
      "allow-finish-save-prompt",
      "core:window:allow-set-size",
      "core:window:allow-close",
    ])
      failsWith((i) => { progressCap(i).permissions.push(other); }, "not on the allow-list");
    failsWith((i) => { progressCap(i).permissions.pop(); }, "missing required minimal permission");
    failsWith((i) => { delete i.capabilities["progress.json"]; }, "progress.json is missing");
    for (const own of [
      "allow-get-progress-window",
      "allow-arrange-progress-window",
      "allow-set-progress-options",
      "allow-dismiss-progress",
      "allow-open-downdeck",
      "allow-set-speed-limit",
    ])
      for (const window of [cap, basketCap, saveCap])
        failsWith((i) => { window(i).permissions.push(own); }, "not on the allow-list");
    // The main window needs the commands that both use.
    failsWith((i) => { cap(i).permissions = cap(i).permissions.filter((p) => p !== "allow-pause-download"); }, "no capability grants allow-pause-download");
  });
  it("lets the drop basket start a drag and use no other window permission", () => {
    expect(basketCap(base()).permissions.filter((p) => p.startsWith("core:window:"))).toEqual([
      "core:window:allow-start-dragging",
    ]);
    for (const other of [
      "core:window:default",
      "core:window:allow-close",
      "core:window:allow-create",
      "core:window:allow-hide",
      "core:window:allow-internal-toggle-maximize",
      "core:window:allow-set-always-on-top",
      "core:window:allow-set-position",
      "core:window:allow-set-size",
      "core:window:allow-show",
      "core:window:allow-start-resize-dragging",
      "core:webview:allow-create-webview-window",
    ]) {
      failsWith((i) => { basketCap(i).permissions.push(other); }, `permission ${other} is not on the allow-list`);
      failsWith((i) => { cap(i).permissions.push(other); }, `permission ${other} is not on the allow-list`);
    }
    failsWith((i) => { cap(i).permissions.push("core:window:allow-start-dragging"); }, "not on the allow-list");
    failsWith((i) => {
      basketCap(i).permissions.push({ identifier: "core:window:allow-start-dragging", allow: [{}] });
    }, "scoped permission objects");
    failsWith((i) => {
      basketCap(i).permissions = basketCap(i).permissions.filter((p) => p !== "core:window:allow-start-dragging");
    }, "missing required minimal permission core:window:allow-start-dragging");
  });
  it("keeps the M8.2 commands out of the drop basket", () => {
    for (const command of [
      "allow-get-app-info",
      "allow-enqueue-torrent-file",
      "allow-enqueue-metalink-file",
      "allow-inspect-stream",
      "allow-enqueue-stream",
      "allow-verify-receipt-file",
    ]) {
      failsWith((i) => { basketCap(i).permissions.push(command); }, `permission ${command} is not on the allow-list`);
    }
  });
  it("rejects a handler/build.rs command mismatch or missing P7c native_host command", () => {
    failsWith((i) => { i.sources["src/lib.rs"] = i.sources["src/lib.rs"].replace("commands::quit_app,", ""); }, "differ from build.rs");
    failsWith((i) => { i.buildRs = i.buildRs.replace('"native_host_install",', ""); }, "P7c command native_host_install");
    failsWith((i) => { i.buildRs = i.buildRs.replace('"native_host_uninstall",', ""); }, "P7c command native_host_uninstall");
  });
});

describe("npm / manifest / lockfile / source negative fixtures", () => {
  it("rejects @tauri-apps/plugin-* in any dependency section", () => {
    for (const [sect, name] of [
      ["dependencies", "@tauri-apps/plugin-opener"],
      ["dependencies", "@tauri-apps/plugin-dialog"],
      ["devDependencies", "@tauri-apps/plugin-notification"],
      ["dependencies", "@tauri-apps/plugin-updater"],
      ["dependencies", "@tauri-apps/plugin-http"],
    ]) {
      failsWith((i) => { i.pkg[sect][name] = "2.0.0"; }, name);
    }
  });
  it("rejects forbidden crates in Cargo.toml (plugins, boundary, banned)", () => {
    for (const crate of ["tauri-plugin-http", "tauri-plugin-updater", "tauri-plugin-fs", "tauri-plugin-shell", "tauri-plugin-clipboard-manager", "dm-core", "dm-db", "dm-net", "dm-storage", "dm-postproc", "keyring-core", "reqwest", "ring", "openssl", "native-tls"]) {
      failsWith((i) => { i.cargoToml += `\n[dependencies.${crate}]\nversion = "1"\n`; }, `forbidden crate ${crate}`);
      failsWith((i) => { i.cargoToml = i.cargoToml.replace("[dev-dependencies]", `[dev-dependencies]\n${crate} = "1"`); }, `forbidden crate ${crate}`);
    }
  });
  it("rejects tauri with default features or a TLS/http feature", () => {
    failsWith((i) => { i.cargoToml = i.cargoToml.replace(/default-features = false, features = \["wry"/, 'features = ["wry"'); }, "default-features = false");
    failsWith((i) => { i.cargoToml = i.cargoToml.replace('features = ["wry"', 'features = ["rustls-tls", "wry"'); }, "network/TLS feature");
  });
  it("rejects dropped lint guards", () => {
    failsWith((i) => { i.cargoToml = i.cargoToml.replace('unsafe_code = "deny"', 'unsafe_code = "warn"'); }, "unsafe_code");
    failsWith((i) => { i.cargoToml = i.cargoToml.replace('unwrap_used = "deny"', 'unwrap_used = "warn"'); }, "unwrap_used");
  });
  it("rejects forbidden crates in Cargo.lock but tolerates the mobile-only reqwest entry", () => {
    for (const crate of ["tauri-plugin-http", "tauri-plugin-updater", "tauri-plugin-clipboard-manager", "ring", "openssl", "native-tls", "dm-core", "dm-postproc", "keyring-core"]) {
      failsWith((i) => { i.cargoLock += `\n[[package]]\nname = "${crate}"\nversion = "1.0.0"\n`; }, `Cargo.lock contains forbidden crate ${crate}`);
    }
    const i = base();
    i.cargoLock += '\n[[package]]\nname = "reqwest"\nversion = "0.13.5"\n';
    expect(checkAll(i)).toEqual([]);
  });
  it("rejects forbidden plugin registration, unsafe, hide(), data_directory and missing guards", () => {
    failsWith((i) => { i.sources["src/lib.rs"] += "\nfn x() { tauri::Builder::default().plugin(tauri_plugin_http::init()); }"; }, "forbidden plugin");
    failsWith((i) => { i.sources["src/lib.rs"] += "\nfn x() { tauri::Builder::default().plugin(tauri_plugin_fs::init()); }"; }, "forbidden plugin");
    failsWith((i) => { i.sources["src/lib.rs"] += "\nfn x() { tauri::Builder::default().plugin(tauri_plugin_clipboard_manager::init()); }"; }, "forbidden plugin");
    failsWith((i) => { i.sources["src/commands.rs"] += "\nfn y() { unsafe { core::hint::unreachable_unchecked() } }"; }, "unsafe code");
    failsWith((i) => { i.sources["src/window.rs"] += "\nfn z(w: &W) { w.hide(); }"; }, "hide() is forbidden");
    failsWith((i) => { i.sources["src/window.rs"] += "\nfn z(b: B) { b.data_directory(p); }"; }, "data_directory");
    failsWith((i) => { i.sources["src/commands.rs"] = i.sources["src/commands.rs"].replaceAll("#[tauri::command(async)]", "#[tauri::command]"); }, "toggle_drop_basket creates a window");
    failsWith((i) => { i.sources["src/commands.rs"] = i.sources["src/commands.rs"].replace('app.emit("theme-changed"', 'app.emit("theme"'); }, 'never sends the event "theme-changed"');
    failsWith((i) => { i.ipcTs = ""; }, "no event found");
    failsWith((i) => { i.sources["src/window.rs"] = i.sources["src/window.rs"].replace(".on_navigation(", ".on_page_load("); }, "on_navigation guard");
    failsWith((i) => { i.sources["src/window.rs"] = i.sources["src/window.rs"].replace(".on_new_window(", ".on_other("); }, "on_new_window deny");
    failsWith((i) => { i.sources["src/lib.rs"] = i.sources["src/lib.rs"].replace("prevent_exit()", "noop()"); }, "prevent_exit");
  });
});
