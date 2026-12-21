// Budget gate for the built Web UI (KB = 1000 bytes, strict):
//   JS gzip <= 120 KB, CSS gzip <= 20 KB, embedded raw assets (every file in dist/) <= 400 KB.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { join, extname } from "node:path";
import { fileURLToPath } from "node:url";

export const LIMITS = { jsGzip: 120_000, cssGzip: 20_000, rawTotal: 400_000 };

const walk = (dir) =>
  readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });

/** Pure budget evaluation over `[{ path, raw: Buffer }]`. */
export function measure(files) {
  const totals = { jsGzip: 0, cssGzip: 0, rawTotal: 0 };
  for (const { path, raw } of files) {
    totals.rawTotal += raw.length;
    const ext = extname(path);
    if (ext === ".js") totals.jsGzip += gzipSync(raw, { level: 9 }).length;
    if (ext === ".css") totals.cssGzip += gzipSync(raw, { level: 9 }).length;
  }
  const failures = Object.entries(LIMITS)
    .filter(([k, limit]) => totals[k] > limit)
    .map(([k, limit]) => `${k}=${totals[k]} B exceeds ${limit} B`);
  return { totals, failures };
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const root = fileURLToPath(new URL("../dist/", import.meta.url));
  const files = walk(root).map((path) => ({ path, raw: readFileSync(path) }));
  for (const f of files) console.log(`${f.path.replace(/\\/g, "/").split("/dist/")[1]}: raw=${f.raw.length} B`);
  const { totals, failures } = measure(files);
  console.log(
    `TOTAL js gzip=${totals.jsGzip} B (limit ${LIMITS.jsGzip}), css gzip=${totals.cssGzip} B (limit ${LIMITS.cssGzip}), raw=${totals.rawTotal} B (limit ${LIMITS.rawTotal})`,
  );
  if (failures.length > 0) {
    for (const f of failures) console.error(`FAIL ${f}`);
    process.exit(1);
  }
  console.log("Web UI size budgets PASS");
}
