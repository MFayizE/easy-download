import { readFileSync } from "node:fs";
import { defineConfig } from "wxt";

/** Strict extension-page CSP (design §4.4). Gate R-4 compares this string verbatim. */
const CSP = [
  "default-src 'none'",
  "script-src 'self'",
  "style-src 'self'",
  "style-src-attr 'unsafe-inline'",
  "img-src 'self'",
  "font-src 'self'",
  "connect-src 'none'",
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
  "frame-ancestors 'none'",
].join("; ");

/** Stable Firefox add-on ID (design Q1). */
const GECKO_ID = "downdeck@mfayize.github.io";

/** Toolbar and store icons, copied from `public/`. */
const ICONS = { 16: "icon-16.png", 32: "icon-32.png", 48: "icon-48.png", 128: "icon-128.png" };

/** Public half of the development keypair; its derived ID is `DEV_EXTENSION_IDS` in ids.rs. */
function devPublicKey(): string {
  return readFileSync(new URL("./dev/dev-public-key.txt", import.meta.url), "utf8").trim();
}

export default defineConfig({
  modules: ["@wxt-dev/module-svelte"],
  zip: {
    // dist-chrome.zip / dist-firefox.zip (gate R-13 and the reproducibility job read these names)
    artifactTemplate: "dist-{{browser}}.zip",
  },
  manifest: ({ browser, mode }) => ({
    name: "Downdeck",
    description: "Send downloads to your local Downdeck manager.",
    icons: ICONS,
    action: { default_icon: ICONS },
    permissions: ["downloads", "nativeMessaging", "storage", "contextMenus", "activeTab", "scripting", "alarms", "webRequest"],
    optional_permissions: ["cookies"],
    // Asked for at installation, so that the button on videos is there from the start.
    host_permissions: ["<all_urls>"],
    commands: {
      "toggle-capture": {
        description: "Toggle automatic download capture",
      },
      "bypass-next": {
        description: "Bypass automatic capture for the next download (10 seconds)",
      },
      "open-stream-picker": {
        suggested_key: { default: "Alt+Shift+V" },
        description: "Choose the quality of a stream on this tab",
      },
    },
    incognito: "not_allowed",
    content_security_policy: { extension_pages: CSP },
    ...(browser === "firefox"
      ? {
          browser_specific_settings: {
            gecko: {
              id: GECKO_ID,
              strict_min_version: "140.0",
              data_collection_permissions: { required: ["none"] },
            },
            // data_collection_permissions is only understood by Firefox for Android >= 142.
            gecko_android: { strict_min_version: "142.0" },
          },
        }
      : {
          minimum_chrome_version: "120",
          // Development/unpacked builds only: pins the extension ID so `allowed_origins` works.
          // Store zips are built in production mode and MUST NOT contain a "key" (gate R-13).
          ...(mode === "development" ? { key: devPublicKey() } : {}),
        }),
  }),
});
