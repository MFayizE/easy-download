/** Hard cap per wildcard line so a typo like `[1-1000000]` never stalls the UI or daemon. */
export const MAX_BATCH_EXPANSION = 500;

const WILDCARD_RE = /\[(?:(\d+)-(\d+)|([a-z])-([a-z])|([A-Z])-([A-Z]))(?::(\d+))?\]/;

/**
 * Expands number and letter ranges (`[01-24]`, `[001-100:2]`, `[a-f]`)
 * in the path, query, or fragment of a URL. Leaves IPv6 host brackets untouched.
 */
export function expandWildcardUrl(raw: string): { urls: string[]; problem?: string } {
  // Never touch brackets inside the scheme/authority (e.g. IPv6 `http://[::1]:8080/`).
  const schemeEnd = raw.indexOf("://");
  const pathStart = schemeEnd >= 0 ? raw.indexOf("/", schemeEnd + 3) : -1;
  if (pathStart < 0 || !WILDCARD_RE.test(raw.slice(pathStart))) {
    return { urls: [raw] };
  }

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
      if (!Number.isSafeInteger(step) || step <= 0) {
        return { urls: [], problem: "The step of the pattern must be a positive number." };
      }
      const head = part.slice(0, m.index);
      const tail = part.slice(m.index + m[0].length);
      const values: string[] = [];

      if (m[1] !== undefined && m[2] !== undefined) {
        const start = Number.parseInt(m[1], 10);
        const end = Number.parseInt(m[2], 10);
        const pad = m[1].startsWith("0") && m[1].length > 1 ? m[1].length : 0;
        const dir = start <= end ? 1 : -1;
        const count = Math.floor(Math.abs(end - start) / step) + 1;
        if (next.length + count > MAX_BATCH_EXPANSION) {
          return {
            urls: [],
            problem: `This pattern stands for more than ${MAX_BATCH_EXPANSION} links.`,
          };
        }
        for (let i = 0; i < count; i++) {
          const n = start + i * step * dir;
          values.push(pad > 0 ? String(n).padStart(pad, "0") : String(n));
        }
      } else {
        const a = (m[3] ?? m[5])!.charCodeAt(0);
        const b = (m[4] ?? m[6])!.charCodeAt(0);
        const dir = a <= b ? 1 : -1;
        const count = Math.floor(Math.abs(b - a) / step) + 1;
        if (next.length + count > MAX_BATCH_EXPANSION) {
          return {
            urls: [],
            problem: `This pattern stands for more than ${MAX_BATCH_EXPANSION} links.`,
          };
        }
        for (let i = 0; i < count; i++) {
          values.push(String.fromCharCode(a + i * step * dir));
        }
      }

      for (const v of values) {
        next.push(`${head}${v}${tail}`);
        if (next.length > MAX_BATCH_EXPANSION) {
          return {
            urls: [],
            problem: `This pattern stands for more than ${MAX_BATCH_EXPANSION} links.`,
          };
        }
      }
    }
    results = next;
  }

  return { urls: results.map((r) => `${prefix}${r}`) };
}
