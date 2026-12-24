// Gzip budget gate for the built frontend: JS <= 120 KB, CSS <= 20 KB (KB = 1000 bytes, strict),
// one font <= 40 KB, and the third-party notices.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { join, extname } from "node:path";
import { fileURLToPath } from "node:url";
import { checkCss, checkFontAndNotices, FONT_LIMIT } from "../../web/scripts/check-bundle-size.mjs";

const LIMITS = { ".js": 120_000, ".css": 20_000 };
const root = fileURLToPath(new URL("../dist/", import.meta.url));
const walk = (dir) =>
  readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });

const totals = { ".js": 0, ".css": 0 };
let failed = false;
for (const file of walk(root)) {
  const ext = extname(file);
  if (!(ext in totals)) continue;
  const raw = readFileSync(file);
  const gz = gzipSync(raw, { level: 9 }).length;
  totals[ext] += gz;
  console.log(`${file.replace(/\\/g, "/").split("/dist/")[1]}: raw=${raw.length} B gzip=${gz} B`);
  if (ext === ".css") {
    for (const f of checkCss(raw.toString("utf8"))) {
      console.error(`FAIL ${file}: ${f}`);
      failed = true;
    }
  }
}

for (const [ext, limit] of Object.entries(LIMITS)) {
  const ok = totals[ext] <= limit;
  console.log(`TOTAL ${ext} gzip=${totals[ext]} B (limit ${limit} B) -> ${ok ? "PASS" : "FAIL"}`);
  if (!ok) failed = true;
}
const sizes = walk(root).map((p) => ({ path: p.replace(/\\/g, "/").split("/dist/")[1], size: statSync(p).size }));
const font = sizes.find((f) => f.path.endsWith(".woff2"));
console.log(`FONT ${font?.path}: ${font?.size} B (limit ${FONT_LIMIT} B)`);
for (const f of checkFontAndNotices(sizes)) {
  console.error(`FAIL ${f}`);
  failed = true;
}
process.exit(failed ? 1 : 0);
