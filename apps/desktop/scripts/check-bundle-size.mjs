// Gzip budget gate for the built frontend. Each window loads only its own files, so the limits are
// for each window with all that it can load: JS <= 120 KB, CSS <= 20 KB (KB = 1000 bytes, strict).
// For all of them: one font <= 40 KB, and the third-party notices.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { basename, join, extname } from "node:path";
import { fileURLToPath } from "node:url";
import { checkCss, checkFontAndNotices, FONT_LIMIT } from "../../web/scripts/check-bundle-size.mjs";

const WINDOWS = ["drop-basket.html", "index.html", "progress.html", "save.html"];
const LIMITS = { ".js": 120_000, ".css": 20_000 };
const root = fileURLToPath(new URL("../dist/", import.meta.url));
const walk = (dir) =>
  readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });

let failed = false;
/** Each script and style sheet by its name, which has a hash and stands in every file that loads it. */
const parts = new Map();
const pages = [];
for (const file of walk(root)) {
  const ext = extname(file);
  if (ext === ".html") pages.push(file);
  if (!(ext in LIMITS)) continue;
  const raw = readFileSync(file);
  const gz = gzipSync(raw, { level: 9 }).length;
  parts.set(basename(file), { ext, gz, text: raw.toString("utf8") });
  console.log(`${file.replace(/\\/g, "/").split("/dist/")[1]}: raw=${raw.length} B gzip=${gz} B`);
  if (ext === ".css") {
    for (const f of checkCss(raw.toString("utf8"))) {
      console.error(`FAIL ${file}: ${f}`);
      failed = true;
    }
  }
}

const unused = new Set(parts.keys());
for (const page of pages) {
  const loaded = new Set();
  const follow = (text) => {
    for (const [name, part] of parts) {
      if (loaded.has(name) || !text.includes(name)) continue;
      loaded.add(name);
      unused.delete(name);
      follow(part.text);
    }
  };
  follow(readFileSync(page, "utf8"));
  for (const [ext, limit] of Object.entries(LIMITS)) {
    const own = [...loaded].map((name) => parts.get(name)).filter((part) => part.ext === ext);
    const total = own.reduce((sum, { gz }) => sum + gz, 0);
    // A page without a script means that this check no longer understands the build.
    const ok = own.length > 0 && total <= limit;
    console.log(`${basename(page)} ${ext} gzip=${total} B (limit ${limit} B) -> ${ok ? "PASS" : "FAIL"}`);
    if (!ok) failed = true;
  }
}
if (unused.size > 0) {
  console.error(`FAIL no window loads these files: ${[...unused].join(", ")}`);
  failed = true;
}
const missing = WINDOWS.filter((name) => !pages.some((page) => basename(page) === name));
if (missing.length > 0) {
  console.error(`FAIL the build has no page for: ${missing.join(", ")}`);
  failed = true;
}
const sizes = walk(root).map((p) => ({ path: p.replace(/\\/g, "/").split("/dist/")[1], size: statSync(p).size }));
const font = sizes.find((f) => f.path.endsWith(".woff2"));
console.log(`FONT ${font?.path}: ${font?.size} B (limit ${FONT_LIMIT} B)`);
for (const f of checkFontAndNotices(sizes)) {
  console.error(`FAIL ${f}`);
  failed = true;
}
process.exit(failed ? 1 : 0);
