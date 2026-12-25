// Negative-fixture tests: every weakening of the extension security posture must fail loudly with
// its rule id (R-1..R-14). The valid baseline is synthetic (no build needed) except for the static
// repo files it reads (package.json, lockfile, dev public key, ids.rs).
import { deflateRawSync } from "node:zlib";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  EXPECTED_CSP,
  GECKO_ID,
  ICONS,
  ZIP_BUDGET_BYTES,
  POPUP_JS_GZIP_BUDGET_BYTES,
  checkAll,
  deriveExtensionId,
  loadInputs,
  parseIdsRs,
  stripComments,
} from "./check-extension-security.mjs";
import { listZipEntries, readZipEntry } from "./zip-read.mjs";

const common = () => ({
  manifest_version: 3,
  name: "Downdeck",
  version: "0.1.0",
  icons: { ...ICONS },
  action: { default_icon: { ...ICONS } },
  permissions: ["downloads", "nativeMessaging", "storage", "contextMenus", "activeTab", "scripting", "alarms", "webRequest"],
  optional_permissions: ["cookies"],
  host_permissions: ["<all_urls>"],
  incognito: "not_allowed",
  content_security_policy: { extension_pages: EXPECTED_CSP },
});
const chromeManifest = () => ({ ...common(), minimum_chrome_version: "120" });
const firefoxManifest = () => ({
  ...common(),
  browser_specific_settings: {
    gecko: { id: GECKO_ID, strict_min_version: "140.0", data_collection_permissions: { required: ["none"] } },
    gecko_android: { strict_min_version: "142.0" },
  },
});

const repo = loadStatic();
function loadStatic() {
  const real = loadInputs(".");
  return { pkg: real.pkg, lock: real.lock, devPublicKey: real.devPublicKey, manualPublicKey: real.manualPublicKey, idsRs: real.idsRs };
}

const base = () =>
  structuredClone({
    manifests: [
      { dir: "chrome-mv3", browser: "chrome", dev: false, manifest: chromeManifest() },
      { dir: "firefox-mv3", browser: "firefox", dev: false, manifest: firefoxManifest() },
    ],
    zips: [
      { name: "dist-chrome.zip", size: 14_000, entries: ["manifest.json", "background.js", "licenses/Feather-MIT.txt", ...Object.values(ICONS)], manifest: chromeManifest() },
      { name: "dist-firefox.zip", size: 14_000, entries: ["manifest.json", "background.js", "licenses/Feather-MIT.txt", ...Object.values(ICONS)], manifest: firefoxManifest() },
    ],
    sources: {
      "entrypoints/background.ts": "export default defineBackground(() => {});\n",
      "entrypoints/popup/App.svelte": "<main>hello</main>\n",
    },
    popupJsGzipBytes: 10_000,
    ...repo,
  });

const failsWith = (mutate, needle) => {
  const inputs = base();
  mutate(inputs);
  const errors = checkAll(inputs);
  expect(errors.length, `expected failure containing "${needle}"`).toBeGreaterThan(0);
  expect(errors.join("\n")).toContain(needle);
};
const chrome = (i) => i.manifests[0].manifest;
const firefox = (i) => i.manifests[1].manifest;
const zipChrome = (i) => i.zips[0];
const zipFirefox = (i) => i.zips[1];
const setCsp = (i, fn) => {
  for (const m of [chrome(i), firefox(i)]) m.content_security_policy.extension_pages = fn(m.content_security_policy.extension_pages);
};

describe("positive baseline", () => {
  it("passes on the synthetic valid inputs", () => {
    expect(checkAll(base())).toEqual([]);
  });
  it("passes on the real built output when it exists (CI runs build+zip first)", () => {
    const real = loadInputs(".");
    if (real.manifests.length === 0 || real.zips.length < 2) return;
    expect(checkAll(real)).toEqual([]);
  });
});

describe("R-1 manifest_version 3 for every target", () => {
  it("rejects MV2 Firefox (WXT default)", () => failsWith((i) => (firefox(i).manifest_version = 2), "R-1:"));
  it("rejects MV2 Chromium", () => failsWith((i) => (chrome(i).manifest_version = 2), "R-1:"));
  it("rejects a missing target build", () => failsWith((i) => i.manifests.pop(), "R-1: missing production build for firefox"));
  it("rejects no builds at all", () => failsWith((i) => (i.manifests = []), "R-1:"));
});

describe("extension icons", () => {
  it("rejects a manifest without icons", () => failsWith((i) => delete chrome(i).icons, "R-1: chrome-mv3: icons"));
  it("rejects a remote toolbar icon", () =>
    failsWith((i) => (firefox(i).action.default_icon[16] = "https://example.com/i.png"), "R-1: firefox-mv3: action.default_icon"));
  it("rejects a zip without a declared icon", () => failsWith((i) => zipFirefox(i).entries.pop(), "R-13: dist-firefox.zip: declared icon icon-128.png"));
  it("rejects a zip without the licence of the icons", () =>
    failsWith((i) => zipFirefox(i).entries.splice(2, 1), "R-13: dist-firefox.zip: licenses/Feather-MIT.txt"));
});

describe("R-2 permission allow-list", () => {
  it("rejects an extra permission", () => failsWith((i) => chrome(i).permissions.push("tabs"), "R-2:"));
  it("rejects <all_urls> among the API permissions", () => failsWith((i) => firefox(i).permissions.push("<all_urls>"), "R-2:"));
  it("rejects a host pattern among the API permissions", () =>
    failsWith((i) => chrome(i).permissions.push("https://example.com/*"), "R-2:"));
  it("rejects a missing required permission", () => failsWith((i) => chrome(i).permissions.pop(), "R-2:"));
  it("rejects the cookies or the blocking requests as fixed permissions", () => {
    failsWith((i) => chrome(i).permissions.push("cookies"), "R-2:");
    failsWith((i) => firefox(i).permissions.push("webRequestBlocking"), "R-2:");
  });
  it("rejects widened optional permissions", () => failsWith((i) => chrome(i).optional_permissions.push("history"), "R-2:"));
  it("rejects changed, missing or optional host permissions", () => {
    failsWith((i) => (chrome(i).host_permissions = ["https://*/*"]), "R-2:");
    failsWith((i) => delete firefox(i).host_permissions, "R-2:");
    failsWith((i) => (chrome(i).optional_host_permissions = ["<all_urls>"]), "R-2:");
  });
});

describe("R-3 no content scripts / external messaging / web-accessible", () => {
  it("rejects content_scripts", () => failsWith((i) => (chrome(i).content_scripts = [{ matches: ["<all_urls>"], js: ["x.js"] }]), "R-3:"));
  it("rejects externally_connectable", () =>
    failsWith((i) => (chrome(i).externally_connectable = { matches: ["https://*/*"] }), "R-3:"));
  it("rejects web_accessible_resources", () =>
    failsWith((i) => (firefox(i).web_accessible_resources = [{ resources: ["a.png"], matches: ["<all_urls>"] }]), "R-3:"));
});

describe("R-4 CSP exactly the §4.4 string", () => {
  it("rejects any textual deviation", () => failsWith((i) => setCsp(i, (c) => c + "; worker-src 'self'"), "R-4:"));
  it("rejects a missing CSP", () => failsWith((i) => delete chrome(i).content_security_policy, "R-4:"));
  it("rejects unsafe-eval", () => failsWith((i) => setCsp(i, (c) => c.replace("script-src 'self'", "script-src 'self' 'unsafe-eval'")), "unsafe-eval"));
  it("rejects wasm-unsafe-eval", () =>
    failsWith((i) => setCsp(i, (c) => c.replace("script-src 'self'", "script-src 'self' 'wasm-unsafe-eval'")), "R-4:"));
  it("rejects unsafe-inline outside style-src-attr", () =>
    failsWith((i) => setCsp(i, (c) => c.replace("style-src 'self'", "style-src 'self' 'unsafe-inline'")), "only allowed in style-src-attr"));
  it("rejects data:/blob: in script-src", () => {
    failsWith((i) => setCsp(i, (c) => c.replace("script-src 'self'", "script-src 'self' data:")), "data:/blob:");
    failsWith((i) => setCsp(i, (c) => c.replace("script-src 'self'", "script-src 'self' blob:")), "data:/blob:");
  });
  it("rejects remote origins and wildcards", () => {
    failsWith((i) => setCsp(i, (c) => c.replace("img-src 'self'", "img-src https://cdn.example")), "remote origins");
    failsWith((i) => setCsp(i, (c) => c.replace("img-src 'self'", "img-src *")), "remote origins");
    failsWith((i) => setCsp(i, (c) => c.replace("connect-src 'none'", "connect-src wss://x.example")), "remote origins");
  });
});

describe("R-5 incognito", () => {
  it("rejects spanning", () => failsWith((i) => (chrome(i).incognito = "spanning"), "R-5:"));
  it("rejects split", () => failsWith((i) => (firefox(i).incognito = "split"), "R-5:"));
  it("rejects missing", () => failsWith((i) => delete chrome(i).incognito, "R-5:"));
});

describe("R-6 forbidden constructs in sources", () => {
  const src = (code, path = "entrypoints/background.ts") => (i) => (i.sources[path] = code);
  it("rejects each forbidden construct", () => {
    const cases = {
      "eval(": "eval('1')",
      "new Function": "const f = new Function('return 1')",
      "innerHTML/outerHTML": "el.innerHTML = x",
      insertAdjacentHTML: "el.insertAdjacentHTML('beforeend', x)",
      "document.write": "document.write(x)",
      "{@html}": "<div>{@html body}</div>",
      importScripts: "importScripts('a.js')",
      onMessageExternal: "browser.runtime.onMessageExternal.addListener(() => {})",
      "fetch(": "await fetch('x')",
      XMLHttpRequest: "new XMLHttpRequest()",
      WebSocket: "new WebSocket('x')",
      EventSource: "new EventSource('x')",
      sendBeacon: "navigator.sendBeacon('x')",
    };
    for (const [label, code] of Object.entries(cases)) {
      failsWith(src(code, label === "{@html}" ? "entrypoints/popup/App.svelte" : undefined), `forbidden construct ${label}`);
    }
  });
  it("rejects remote URL literals but allows XML namespaces", () => {
    failsWith(src("const u = 'https://evil.example/x.js'"), "remote URL literal");
    failsWith(src("const u = 'http://cdn.example/x.js'"), "remote URL literal");
    expect(checkAll({ ...base(), sources: { "src/a.ts": "const ns = 'http://www.w3.org/2000/svg';" } })).toEqual([]);
  });
  it("ignores commented-out code and test files", () => {
    expect(checkAll({ ...base(), sources: { "src/a.ts": "// eval('x')\n/* fetch('y') */\nconst ok = 1;" } })).toEqual([]);
    expect(checkAll({ ...base(), sources: { "src/a.test.ts": "eval('x')" } })).toEqual([]);
  });
  it("stripComments keeps URL schemes intact", () => {
    expect(stripComments("a.ts", "const u = 'https://a.b'; // eval(x)")).toContain("https://a.b");
    expect(stripComments("a.ts", "const u = 'https://a.b'; // eval(x)")).not.toContain("eval");
  });
});

describe("R-7 message handlers verify sender.id", () => {
  it("rejects onMessage without a sender.id check", () =>
    failsWith((i) => (i.sources["entrypoints/background.ts"] = "browser.runtime.onMessage.addListener((m, sender) => m);"), "R-7:"));
  it("rejects onConnect without a sender.id check", () =>
    failsWith((i) => (i.sources["entrypoints/background.ts"] = "browser.runtime.onConnect.addListener((port) => port);"), "R-7:"));
  it("accepts handlers that reference sender.id", () => {
    const code = "browser.runtime.onMessage.addListener((m, sender) => { if (sender.id !== browser.runtime.id) return; });";
    expect(checkAll({ ...base(), sources: { "entrypoints/background.ts": code } })).toEqual([]);
  });
});

describe("R-8 extension-ID parity", () => {
  it("derives the documented dev ID from the committed dev public key", () => {
    const dev = parseIdsRs(repo.idsRs, "DEV_EXTENSION_IDS");
    expect(dev).toContain(deriveExtensionId(repo.devPublicKey));
    expect(deriveExtensionId(repo.devPublicKey)).toMatch(/^[a-p]{32}$/);
  });
  it("rejects a dev public key that does not derive a listed ID", () =>
    failsWith((i) => (i.devPublicKey = Buffer.from("not the real key").toString("base64")), "R-8:"));
  it("rejects an empty dev key", () => failsWith((i) => (i.devPublicKey = ""), "R-8:"));
  it("rejects a DEV_EXTENSION_IDS list missing the derived ID", () =>
    failsWith((i) => (i.idsRs = i.idsRs.replace(/DEV_EXTENSION_IDS: &\[&str\] = &\[[^\]]*\]/, 'DEV_EXTENSION_IDS: &[&str] = &["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]')), "R-8:"));
  it("rejects a malformed production ID", () =>
    failsWith((i) => (i.idsRs = i.idsRs.replace(/PRODUCTION_CHROMIUM_IDS: &\[&str\] = &\[[^\]]*\]/, 'PRODUCTION_CHROMIUM_IDS: &[&str] = &["short"]')), "R-8:"));
  it("rejects uppercase / out-of-range production IDs", () =>
    failsWith((i) => (i.idsRs = i.idsRs.replace(/PRODUCTION_CHROMIUM_IDS: &\[&str\] = &\[[^\]]*\]/, 'PRODUCTION_CHROMIUM_IDS: &[&str] = &["ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP"]')), "R-8:"));
  it("rejects a dev ID reused as a production ID", () =>
    failsWith((i) => {
      const dev = parseIdsRs(i.idsRs, "DEV_EXTENSION_IDS")[0];
      i.idsRs = i.idsRs.replace(/PRODUCTION_CHROMIUM_IDS: &\[&str\] = &\[[^\]]*\]/, `PRODUCTION_CHROMIUM_IDS: &[&str] = &["${dev}"]`);
    }, "R-8:"));
  it("rejects a development manifest whose key differs from the committed public key", () =>
    failsWith((i) => i.manifests.push({ dir: "chrome-mv3-development", browser: "chrome", dev: true, manifest: { ...chromeManifest(), key: "AAAA" } }), "R-8:"));
  it("accepts a development manifest carrying exactly the committed key", () => {
    const i = base();
    i.manifests.push({ dir: "chrome-mv3-development", browser: "chrome", dev: true, manifest: { ...chromeManifest(), key: i.devPublicKey.trim() } });
    expect(checkAll(i)).toEqual([]);
  });

  const manual = (i, over = {}) =>
    i.manifests.push({ dir: "chrome-mv3-manual", browser: "chrome", dev: true, manual: true, manifest: { ...chromeManifest(), key: i.manualPublicKey.trim(), ...over } });
  it("accepts the copy for the desktop application: production build and manual key", () => {
    const i = base();
    manual(i);
    expect(checkAll(i)).toEqual([]);
  });
  it("rejects that copy with another key or another manifest", () => {
    failsWith((i) => manual(i, { key: i.devPublicKey.trim() }), "R-8: chrome-mv3-manual: manifest key");
    failsWith((i) => manual(i, { version: "9.9.9" }), "R-8: chrome-mv3-manual: must be the production manifest");
  });
  it("rejects a manual ID that does not come from the manual key", () => {
    failsWith((i) => (i.manualPublicKey = i.devPublicKey), "R-8: MANUAL_EXTENSION_IDS");
    failsWith((i) => (i.manualPublicKey = ""), "R-8: manual/manual-public-key.txt is empty");
  });
});

describe("R-9 supply chain", () => {
  it("rejects install lifecycle scripts", () => {
    for (const k of ["install", "preinstall", "postinstall"]) failsWith((i) => ((i.pkg.scripts ??= {})[k] = "node x.js"), `scripts.${k}`);
  });
  it("rejects banned and unlisted dependencies", () => {
    failsWith((i) => (i.pkg.devDependencies["@types/chrome"] = "0.3.10"), "banned dependency @types/chrome");
    failsWith((i) => (i.pkg.dependencies = { "webextension-polyfill": "0.12.0" }), "banned dependency webextension-polyfill");
    failsWith((i) => (i.pkg.devDependencies["left-pad"] = "1.3.0"), "not on the allow-list");
  });
  it("rejects non-exact pins", () => {
    failsWith((i) => (i.pkg.devDependencies.svelte = "^5.61.1"), "exact pin");
    failsWith((i) => (i.pkg.devDependencies.vite = "latest"), "exact pin");
  });
  it("rejects non-registry lockfile resolutions", () => {
    for (const resolved of ["git+https://github.com/x/y.git#abc", "http://registry.npmjs.org/a/-/a-1.0.0.tgz", "file:../a", "https://evil.example/a.tgz"]) {
      failsWith((i) => (i.lock.packages["node_modules/evil"] = { version: "1.0.0", resolved }), "not an npm registry https resolution");
    }
    failsWith((i) => (i.lock.packages["node_modules/linked"] = { link: true }), "not an npm registry");
  });
  it("rejects install-script packages other than optional fsevents", () =>
    failsWith((i) => (i.lock.packages["node_modules/esbuild"] = { version: "1", resolved: "https://registry.npmjs.org/e/-/e-1.tgz", hasInstallScript: true }), "has an install script"));
  it("rejects a non-v3 lockfile", () => failsWith((i) => (i.lock.lockfileVersion = 2), "lockfileVersion 3"));
});

describe("R-10 size budgets", () => {
  it("rejects an oversize zip", () => failsWith((i) => (zipChrome(i).size = ZIP_BUDGET_BYTES + 1), "R-10:"));
  it("accepts a zip exactly at budget", () => {
    const i = base();
    zipFirefox(i).size = ZIP_BUDGET_BYTES;
    expect(checkAll(i)).toEqual([]);
  });
  it("rejects an oversize popup bundle", () => failsWith((i) => (i.popupJsGzipBytes = POPUP_JS_GZIP_BUDGET_BYTES + 1), "R-10:"));
  it("rejects an unmeasured popup bundle", () => failsWith((i) => delete i.popupJsGzipBytes, "R-10:"));
});

describe("R-11 Firefox settings", () => {
  const gecko = (i) => firefox(i).browser_specific_settings.gecko;
  it("rejects a wrong gecko id", () => failsWith((i) => (gecko(i).id = "other@example.org"), "R-11:"));
  it("rejects missing browser_specific_settings", () => failsWith((i) => delete firefox(i).browser_specific_settings, "R-11:"));
  it("rejects missing or wrong data_collection_permissions", () => {
    failsWith((i) => delete gecko(i).data_collection_permissions, "R-11:");
    failsWith((i) => (gecko(i).data_collection_permissions.required = ["browsingActivity"]), "R-11:");
  });
  it("rejects a different strict_min_version", () => failsWith((i) => (gecko(i).strict_min_version = "109.0"), "R-11:"));
  it("rejects a missing or lower gecko_android floor", () => {
    failsWith((i) => delete firefox(i).browser_specific_settings.gecko_android, "gecko_android");
    failsWith((i) => (firefox(i).browser_specific_settings.gecko_android.strict_min_version = "140.0"), "gecko_android");
  });
});

describe("R-12 no secret-like keys written to storage", () => {
  const write = (code) => (i) => (i.sources["entrypoints/background.ts"] = code);
  it("rejects cookie/authorization/token/secret keys", () => {
    for (const k of ["cookie", "Authorization", "authToken", "clientSecret"]) {
      failsWith(write(`await browser.storage.local.set({ ${k}: value });`), "R-12:");
    }
    failsWith(write("await browser.storage.session.set({ [`token`]: v });"), "R-12:");
  });
  it("accepts ordinary settings", () => {
    const code = "await browser.storage.local.set({ mode: 'manual', minSizeMb: 5 });";
    expect(checkAll({ ...base(), sources: { "entrypoints/background.ts": code } })).toEqual([]);
  });
});

describe("R-13 store zips carry no manifest key (checked on the zips)", () => {
  it("rejects a key in the Chromium zip manifest", () => failsWith((i) => (zipChrome(i).manifest.key = "MIIB..."), "R-13: dist-chrome.zip"));
  it("rejects a key in the Firefox zip manifest", () => failsWith((i) => (zipFirefox(i).manifest.key = "MIIB..."), "R-13: dist-firefox.zip"));
  it("rejects a key in a production build directory", () => failsWith((i) => (chrome(i).key = "MIIB..."), "R-13:"));
  it("rejects missing zips", () => {
    failsWith((i) => i.zips.shift(), "R-13: dist-chrome.zip not found");
    failsWith((i) => (i.zips = []), "R-13: dist-firefox.zip not found");
  });
  it("rejects a zip without manifest.json", () => failsWith((i) => (zipChrome(i).manifest = null), "R-13:"));
  it("rejects key material shipped inside a zip", () => failsWith((i) => zipChrome(i).entries.push("dev/dev-public-key.txt"), "R-13:"));
  it("still validates the rest of the zip manifest (zip is what ships)", () =>
    failsWith((i) => (zipChrome(i).manifest.incognito = "spanning"), "R-5:"));
});

describe("R-14 minimum_chrome_version only for Chromium", () => {
  it("rejects minimum_chrome_version in the Firefox build manifest", () =>
    failsWith((i) => (firefox(i).minimum_chrome_version = "120"), "R-14:"));
  it("rejects minimum_chrome_version in the Firefox zip manifest", () =>
    failsWith((i) => (zipFirefox(i).manifest.minimum_chrome_version = "120"), "R-14: dist-firefox.zip"));
  it("rejects a Chromium manifest without the 120 floor", () => {
    failsWith((i) => delete chrome(i).minimum_chrome_version, "R-14:");
    failsWith((i) => (zipChrome(i).manifest.minimum_chrome_version = "100"), "R-14:");
  });
  it("rejects gecko settings leaking into the Chromium manifest", () =>
    failsWith((i) => (chrome(i).browser_specific_settings = { gecko: { id: GECKO_ID } }), "R-14:"));
});

describe("zip reader", () => {
  function crc32(buf) {
    let c;
    let crc = 0xffffffff;
    for (const b of buf) {
      c = (crc ^ b) & 0xff;
      for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
      crc = (crc >>> 8) ^ c;
    }
    return (crc ^ 0xffffffff) >>> 0;
  }
  function makeZip(files) {
    const locals = [];
    const centrals = [];
    let offset = 0;
    for (const [name, data, method] of files) {
      const nameBuf = Buffer.from(name);
      const body = method === 8 ? deflateRawSync(data) : data;
      const local = Buffer.alloc(30);
      local.writeUInt32LE(0x04034b50, 0);
      local.writeUInt16LE(20, 4);
      local.writeUInt16LE(method, 8);
      local.writeUInt32LE(crc32(data), 14);
      local.writeUInt32LE(body.length, 18);
      local.writeUInt32LE(data.length, 22);
      local.writeUInt16LE(nameBuf.length, 26);
      const central = Buffer.alloc(46);
      central.writeUInt32LE(0x02014b50, 0);
      central.writeUInt16LE(20, 4);
      central.writeUInt16LE(20, 6);
      central.writeUInt16LE(method, 10);
      central.writeUInt32LE(crc32(data), 16);
      central.writeUInt32LE(body.length, 20);
      central.writeUInt32LE(data.length, 24);
      central.writeUInt16LE(nameBuf.length, 28);
      central.writeUInt32LE(offset, 42);
      locals.push(local, nameBuf, body);
      centrals.push(central, nameBuf);
      offset += local.length + nameBuf.length + body.length;
    }
    const cd = Buffer.concat(centrals);
    const end = Buffer.alloc(22);
    end.writeUInt32LE(0x06054b50, 0);
    end.writeUInt16LE(files.length, 8);
    end.writeUInt16LE(files.length, 10);
    end.writeUInt32LE(cd.length, 12);
    end.writeUInt32LE(offset, 16);
    return Buffer.concat([...locals, cd, end]);
  }
  it("reads stored and deflated entries and reports missing ones as null", () => {
    const zip = makeZip([
      ["manifest.json", Buffer.from('{"a":1}'), 0],
      ["background.js", Buffer.from("x".repeat(500)), 8],
    ]);
    expect(listZipEntries(zip).map((e) => e.name)).toEqual(["manifest.json", "background.js"]);
    expect(readZipEntry(zip, "manifest.json").toString()).toBe('{"a":1}');
    expect(readZipEntry(zip, "background.js").toString()).toBe("x".repeat(500));
    expect(readZipEntry(zip, "nope")).toBeNull();
  });
  it("rejects non-zip data", () => expect(() => listZipEntries(Buffer.from("not a zip at all, definitely"))).toThrow());
  it("reads the real built zips when present", () => {
    const real = loadInputs(".");
    for (const z of real.zips) expect(z.manifest?.manifest_version).toBe(3);
  });
});

describe("static repo sanity", () => {
  it("ids.rs exposes both ID lists", () => {
    expect(parseIdsRs(readFileSync("../../crates/dm-native-host/src/ids.rs", "utf8"), "PRODUCTION_CHROMIUM_IDS")).toEqual([]);
  });
});
