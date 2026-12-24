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

/** One bundled font of at most 40 KB, and the licences of the font and the icons. */
export const FONT_LIMIT = 40_000;
export const NOTICES = ["licenses/Manrope-OFL.txt", "licenses/Feather-MIT.txt"];
export function checkFontAndNotices(files) {
  const fonts = files.filter((f) => /\.(woff2?|ttf|otf)$/.test(f.path));
  const failures = NOTICES.filter((n) => !files.some((f) => f.path === n && f.size > 0)).map((n) => `${n} is missing`);
  if (fonts.length !== 1 || !fonts[0].path.endsWith(".woff2")) failures.push(`expected one .woff2 font, found ${fonts.length} font files`);
  for (const f of fonts) if (f.size > FONT_LIMIT) failures.push(`${f.path} is ${f.size} B, over ${FONT_LIMIT} B`);
  return failures;
}

/** Style sheets may not blur, use gradients, or load anything from another server. */
const BANNED_CSS = [
  /backdrop-filter/i,
  /\bblur\s*\(/i,
  /(linear|radial|conic)-gradient/i,
  /url\(\s*['"]?\s*(https?:)?\/\//i,
  /@import\s+(url\()?\s*['"]?\s*(https?:)?\/\//i,
];
export const checkCss = (text) => BANNED_CSS.filter((rule) => rule.test(text)).map((rule) => `style sheet matches ${rule}`);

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
  const sizes = files.map((f) => ({ path: f.path.replace(/\\/g, "/").split("/dist/")[1], size: f.raw.length }));
  for (const f of sizes) console.log(`${f.path}: raw=${f.size} B`);
  const { totals, failures } = measure(files);
  failures.push(...checkFontAndNotices(sizes));
  for (const f of files) if (extname(f.path) === ".css") failures.push(...checkCss(f.raw.toString("utf8")));
  console.log(
    `TOTAL js gzip=${totals.jsGzip} B (limit ${LIMITS.jsGzip}), css gzip=${totals.cssGzip} B (limit ${LIMITS.cssGzip}), raw=${totals.rawTotal} B (limit ${LIMITS.rawTotal})`,
  );
  if (failures.length > 0) {
    for (const f of failures) console.error(`FAIL ${f}`);
    process.exit(1);
  }
  console.log("Web UI size budgets PASS");
}
