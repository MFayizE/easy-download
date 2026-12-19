// Gzip budget gate for the built frontend: JS <= 120 KB, CSS <= 20 KB (KB = 1000 bytes, strict).
import { readdirSync, readFileSync, statSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { join, extname } from "node:path";
import { fileURLToPath } from "node:url";

const LIMITS = { ".js": 120_000, ".css": 20_000 };
const root = fileURLToPath(new URL("../dist/", import.meta.url));
const walk = (dir) =>
  readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });

const totals = { ".js": 0, ".css": 0 };
for (const file of walk(root)) {
  const ext = extname(file);
  if (!(ext in totals)) continue;
  const raw = readFileSync(file);
  const gz = gzipSync(raw, { level: 9 }).length;
  totals[ext] += gz;
  console.log(`${file.replace(/\\/g, "/").split("/dist/")[1]}: raw=${raw.length} B gzip=${gz} B`);
}

let failed = false;
for (const [ext, limit] of Object.entries(LIMITS)) {
  const ok = totals[ext] <= limit;
  console.log(`TOTAL ${ext} gzip=${totals[ext]} B (limit ${limit} B) -> ${ok ? "PASS" : "FAIL"}`);
  if (!ok) failed = true;
}
process.exit(failed ? 1 : 0);
