// Design-token parity: apps/web/src/styles/tokens.css MUST equal apps/desktop/src/styles/tokens.css
// byte for byte (modulo line endings), so the web UI inherits the same WCAG AA light / dark /
// high-contrast / forced-colors / reduced-motion behaviour that the desktop gate already proves.
// The icon set, the brand mark, the font, the licence texts and the controls below are shared in the
// same way.
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const normalize = (s) => s.replace(/\r\n/g, "\n");

/** Returns `null` when identical, otherwise a human-readable first difference. */
export function compareTokens(web, desktop) {
  const a = normalize(web).split("\n");
  const b = normalize(desktop).split("\n");
  const n = Math.max(a.length, b.length);
  for (let i = 0; i < n; i++) {
    if (a[i] !== b[i]) {
      return `line ${i + 1}: web=${JSON.stringify(a[i] ?? null)} desktop=${JSON.stringify(b[i] ?? null)}`;
    }
  }
  return null;
}

/** Folders with the same files in both apps. Tests live in the desktop app only. */
export const SHARED = ["src/lib/brand", "src/assets/fonts", "public/licenses"];

/** Files with the same content in both apps. */
export const SHARED_FILES = [
  "src/styles/controls.css",
  "src/lib/focusTrap.ts",
  "src/lib/fileKind.ts",
  "src/lib/slowness.ts",
  "src/lib/format.ts",
  "src/lib/errorRecovery.ts",
  "src/lib/wildcards.ts",
  "src/lib/components/Dialog.svelte",
  "src/lib/components/Menu.svelte",
  "src/lib/components/WhySlow.svelte",
  "src/lib/components/shell/SpeedSparkline.svelte",
];

/** Returns the differences between two `{ name: Buffer }` folders. */
export function compareFolders(web, desktop) {
  const out = [];
  for (const name of new Set([...Object.keys(web), ...Object.keys(desktop)])) {
    if (/\.test\.ts$/.test(name)) continue;
    if (!web[name] || !desktop[name]) out.push(`${name} exists in one app only`);
    else if (/\.woff2$/.test(name) ? !web[name].equals(desktop[name]) : compareTokens(web[name].toString(), desktop[name].toString()))
      out.push(`${name} differs`);
  }
  return out;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const web = readFileSync(new URL("../src/styles/tokens.css", import.meta.url), "utf8");
  const desktop = readFileSync(new URL("../../desktop/src/styles/tokens.css", import.meta.url), "utf8");
  const diff = compareTokens(web, desktop);
  if (diff) {
    console.error(`Token parity FAILED: ${diff}`);
    process.exit(1);
  }
  console.log("Token parity PASSED: apps/web tokens.css == apps/desktop tokens.css");
  const load = (app, dir) => {
    const root = new URL(`../../${app}/${dir}/`, import.meta.url);
    return Object.fromEntries(readdirSync(root).map((name) => [name, readFileSync(new URL(name, root))]));
  };
  for (const dir of SHARED) {
    const diffs = compareFolders(load("web", dir), load("desktop", dir));
    if (diffs.length > 0) {
      console.error(`Shared files FAILED in ${dir}: ${diffs.join("; ")}`);
      process.exit(1);
    }
  }
  for (const file of SHARED_FILES) {
    const [a, b] = ["web", "desktop"].map((app) => readFileSync(new URL(`../../${app}/${file}`, import.meta.url), "utf8"));
    const difference = compareTokens(a, b);
    if (difference) {
      console.error(`Shared files FAILED: ${file}: ${difference}`);
      process.exit(1);
    }
  }
  console.log(`Shared files PASSED: ${[...SHARED, ...SHARED_FILES].join(", ")}`);
}
