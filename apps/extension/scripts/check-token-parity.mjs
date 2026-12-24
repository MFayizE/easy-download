// Verifies that every declaration in the extension's `src/styles/tokens.css` exists, verbatim,
// in `apps/desktop/src/styles/tokens.css` (the single source of truth for design tokens).
//
//   node scripts/check-token-parity.mjs      # run from apps/extension
//
// Parser: comments stripped; rules and at-rules (`@media`, `@supports`) are walked recursively;
// every declaration becomes `context | property` -> whitespace-normalised value, where `context`
// is the at-rule chain plus the selector list. The extension may be a *subset* of the desktop file
// but may never add, rename or re-value a declaration.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const norm = (s) => s.replace(/\s+/g, " ").replace(/\s*,\s*/g, ", ").trim();

function stripComments(css) {
  return css.replace(/\/\*[\s\S]*?\*\//g, "");
}

/** Splits a declaration block body on top-level `;` (ignoring `;` inside parens or strings). */
function splitDeclarations(body) {
  const out = [];
  let depth = 0;
  let quote = null;
  let cur = "";
  for (const ch of body) {
    if (quote) {
      cur += ch;
      if (ch === quote) quote = null;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
      cur += ch;
    } else if (ch === "(") {
      depth++;
      cur += ch;
    } else if (ch === ")") {
      depth--;
      cur += ch;
    } else if (ch === ";" && depth === 0) {
      out.push(cur);
      cur = "";
    } else cur += ch;
  }
  if (cur.trim()) out.push(cur);
  return out;
}

/**
 * Parses CSS into `Map<"context | property", value[]>` (arrays expose duplicate declarations).
 * @returns {Map<string, string[]>}
 */
export function parseTokens(css) {
  const text = stripComments(css);
  const map = new Map();
  const add = (ctx, decl) => {
    const idx = decl.indexOf(":");
    if (idx < 0) return;
    const prop = decl.slice(0, idx).trim();
    const value = norm(decl.slice(idx + 1));
    if (!prop) return;
    const key = `${ctx} | ${prop}`;
    map.set(key, [...(map.get(key) ?? []), value]);
  };
  const walk = (src, ctx) => {
    let i = 0;
    while (i < src.length) {
      const open = src.indexOf("{", i);
      if (open < 0) break;
      const prelude = norm(src.slice(i, open));
      let depth = 1;
      let j = open + 1;
      while (j < src.length && depth > 0) {
        if (src[j] === "{") depth++;
        else if (src[j] === "}") depth--;
        j++;
      }
      const body = src.slice(open + 1, j - 1);
      if (prelude.startsWith("@")) walk(body, ctx ? `${ctx} > ${prelude}` : prelude);
      else for (const d of splitDeclarations(body)) add(ctx ? `${ctx} > ${prelude}` : prelude, d);
      i = j;
    }
  };
  walk(text, "");
  return map;
}

/** Returns error strings; empty means every extension declaration matches the desktop file. */
export function checkParity(extensionCss, desktopCss) {
  const errors = [];
  const ext = parseTokens(extensionCss);
  const desktop = parseTokens(desktopCss);
  if (ext.size === 0) errors.push("extension tokens.css contains no declarations");
  if (![...ext.keys()].some((k) => k.includes("| --"))) errors.push("extension tokens.css defines no custom properties");
  for (const [key, values] of ext) {
    if (values.length > 1) errors.push(`duplicate declaration in extension tokens.css: ${key}`);
    const want = desktop.get(key);
    if (!want) errors.push(`not present in desktop tokens.css: ${key}`);
    else if (want.length > 1) errors.push(`ambiguous (duplicated) in desktop tokens.css: ${key}`);
    else if (want[0] !== values[values.length - 1]) errors.push(`value differs from desktop: ${key}: "${values[values.length - 1]}" != "${want[0]}"`);
  }
  return errors;
}

/** Files with the same content as in `apps/desktop`. */
export const SHARED_FILES = [
  "src/lib/brand/BrandMark.svelte",
  "src/lib/brand/Icon.svelte",
  "src/lib/brand/icons.ts",
  "src/styles/controls.css",
  "public/licenses/Feather-MIT.txt",
];

/** Reads the repo files (cwd = apps/extension). */
export function loadCss(root = ".") {
  return {
    extensionCss: readFileSync(join(root, "src", "styles", "tokens.css"), "utf8"),
    desktopCss: readFileSync(join(root, "..", "desktop", "src", "styles", "tokens.css"), "utf8"),
  };
}

const invokedDirectly = process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href;
if (invokedDirectly) {
  const { extensionCss, desktopCss } = loadCss();
  const errors = checkParity(extensionCss, desktopCss);
  if (errors.length) {
    console.error("Token parity FAILED:\n - " + errors.join("\n - "));
    process.exit(1);
  }
  for (const file of SHARED_FILES) {
    const [own, desktop] = [file, `../desktop/${file}`].map((p) => readFileSync(p, "utf8").replace(/\r\n/g, "\n"));
    if (own !== desktop) {
      console.error(`${file} differs from the desktop file`);
      process.exit(1);
    }
  }
  console.log(`Token parity PASSED (${parseTokens(extensionCss).size} extension declarations all match apps/desktop verbatim).`);
  console.log(`Shared files PASSED: ${SHARED_FILES.join(", ")}`);
}
