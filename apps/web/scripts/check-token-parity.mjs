// Design-token parity: apps/web/src/styles/tokens.css MUST equal apps/desktop/src/styles/tokens.css
// byte for byte (modulo line endings), so the web UI inherits the same WCAG AA light / dark /
// high-contrast / forced-colors / reduced-motion behaviour that the desktop gate already proves.
import { readFileSync } from "node:fs";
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

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const web = readFileSync(new URL("../src/styles/tokens.css", import.meta.url), "utf8");
  const desktop = readFileSync(new URL("../../desktop/src/styles/tokens.css", import.meta.url), "utf8");
  const diff = compareTokens(web, desktop);
  if (diff) {
    console.error(`Token parity FAILED: ${diff}`);
    process.exit(1);
  }
  console.log("Token parity PASSED: apps/web tokens.css == apps/desktop tokens.css");
}
