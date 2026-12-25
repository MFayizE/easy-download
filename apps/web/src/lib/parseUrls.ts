const MAX_BATCH = 500;
const WILDCARD_RE = /\[(?:(\d+)-(\d+)|([a-z])-([a-z])|([A-Z])-([A-Z]))(?::(\d+))?\]/;

function expandLine(raw: string): string[] {
  const schemeEnd = raw.indexOf("://");
  const pathStart = schemeEnd >= 0 ? raw.indexOf("/", schemeEnd + 3) : -1;
  if (pathStart < 0 || !WILDCARD_RE.test(raw.slice(pathStart))) return [raw];
  const prefix = raw.slice(0, pathStart);
  let results = [raw.slice(pathStart)];
  while (results.length > 0 && WILDCARD_RE.test(results[0]!)) {
    const next: string[] = [];
    for (const part of results) {
      const m = WILDCARD_RE.exec(part);
      if (!m) {
        next.push(part);
        continue;
      }
      const step = m[7] ? Number.parseInt(m[7], 10) : 1;
      if (!Number.isSafeInteger(step) || step <= 0) return [raw];
      const head = part.slice(0, m.index);
      const tail = part.slice(m.index + m[0].length);
      if (m[1] !== undefined && m[2] !== undefined) {
        const start = Number.parseInt(m[1], 10);
        const end = Number.parseInt(m[2], 10);
        const pad = m[1].startsWith("0") && m[1].length > 1 ? m[1].length : 0;
        const dir = start <= end ? 1 : -1;
        const count = Math.floor(Math.abs(end - start) / step) + 1;
        if (next.length + count > MAX_BATCH) return [raw];
        for (let i = 0; i < count; i++) {
          const n = start + i * step * dir;
          next.push(`${head}${pad > 0 ? String(n).padStart(pad, "0") : String(n)}${tail}`);
        }
      } else {
        const a = (m[3] ?? m[5])!.charCodeAt(0);
        const b = (m[4] ?? m[6])!.charCodeAt(0);
        const dir = a <= b ? 1 : -1;
        const count = Math.floor(Math.abs(b - a) / step) + 1;
        if (next.length + count > MAX_BATCH) return [raw];
        for (let i = 0; i < count; i++) {
          next.push(`${head}${String.fromCharCode(a + i * step * dir)}${tail}`);
        }
      }
    }
    results = next;
  }
  return results.map((r) => `${prefix}${r}`);
}

/** One URL per non-empty line, expanding batch wildcards (`[01-10]`, `[a-f]`); surrounding whitespace is dropped. */
export function parseUrls(raw: string): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    for (const url of expandLine(trimmed)) {
      if (seen.has(url)) continue;
      seen.add(url);
      out.push(url);
    }
  }
  return out;
}
