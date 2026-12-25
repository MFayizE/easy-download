/** Works out what the text in the "Add download" field is. Rust checks everything again. */

export type InputKind = "link" | "stream" | "magnet";

export interface InputLine {
  text: string;
  kind: InputKind;
  /** Why it cannot be added. */
  problem?: string;
}

/** The daemon downloads these. A web link can also be a stream. */
const LINK_SCHEMES = ["http", "https", "sftp", "ftp", "ftps", "s3", "hf", "gh"];
/** Hard cap per wildcard line so a typo like `[1-1000000]` never stalls the UI or daemon. */
export const MAX_BATCH_EXPANSION = 500;

const WILDCARD_RE = /\[(?:(\d+)-(\d+)|([a-z])-([a-z])|([A-Z])-([A-Z]))(?::(\d+))?\]/;

export const isCurlCommand = (text: string): boolean => /^\s*curl(\.exe)?\s/i.test(text);

/** `URL.parse` is missing in the web view of older macOS versions. */
function parse(text: string): URL | null {
  try {
    return new URL(text);
  } catch {
    return null;
  }
}

/**
 * Expands IDM/JDownloader-style batch sequence wildcards (`[01-24]`, `[001-100:2]`, `[a-f]`)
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
        return { urls: [], problem: "Wildcard step must be a positive number." };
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
            problem: `Batch wildcard expands to more than ${MAX_BATCH_EXPANSION} links.`,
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
            problem: `Batch wildcard expands to more than ${MAX_BATCH_EXPANSION} links.`,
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
            problem: `Batch wildcard expands to more than ${MAX_BATCH_EXPANSION} links.`,
          };
        }
      }
    }
    results = next;
  }

  return { urls: results.map((r) => `${prefix}${r}`) };
}

function readLine(text: string): InputLine {
  const scheme = /^([a-z][a-z\d+.-]*):/i.exec(text)?.[1]?.toLowerCase();
  if (scheme === "magnet") return { text, kind: "magnet" };
  if (scheme === undefined) {
    return { text, kind: "link", problem: "This is not a link. A link starts with https://" };
  }
  if (scheme === "file") {
    return {
      text,
      kind: "link",
      problem: "This points to a file on this computer. For a torrent or Metalink file, use the button.",
    };
  }
  if (!LINK_SCHEMES.includes(scheme)) {
    return { text, kind: "link", problem: `Downdeck cannot download “${scheme}:” links.` };
  }
  const url = parse(text);
  if (!url?.host) return { text, kind: "link", problem: "This link has no server name." };
  const isStream = scheme.startsWith("http") && /\.(m3u8|mpd)$/i.test(url.pathname);
  return { text, kind: isStream ? "stream" : "link" };
}

/** One entry for each line (expanding batch wildcards like `[01-10]`). Empty and repeated lines do not count. */
export function readInput(text: string): InputLine[] {
  const rawLines = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line !== "");
  const out: InputLine[] = [];
  const seen = new Set<string>();
  for (const raw of rawLines) {
    const expanded = expandWildcardUrl(raw);
    if (expanded.problem) {
      if (!seen.has(raw)) {
        seen.add(raw);
        out.push({ text: raw, kind: "link", problem: expanded.problem });
      }
      continue;
    }
    for (const candidate of expanded.urls) {
      if (seen.has(candidate)) continue;
      seen.add(candidate);
      out.push(readLine(candidate));
    }
  }
  return out;
}

/** Whether every line is a web link to the same server, so that headers can go with all of them. */
export function isOneSite(lines: readonly InputLine[]): boolean {
  const hosts = lines.map(({ text }) => (/^https?:/i.test(text) ? parse(text)?.host : null));
  return lines.length > 0 && !!hosts[0] && hosts.every((host) => host === hosts[0]);
}

/** Whether the "Add download" dialog can do something with this text. */
export function isAddable(text: string): boolean {
  if (isCurlCommand(text)) return true;
  const lines = readInput(text);
  return lines.length > 0 && lines.every((line) => !line.problem);
}

/** Host names from a text field; Rust checks them. */
export const splitHosts = (text: string): string[] => text.split(/[\s,;]+/).filter(Boolean);
