import { expandWildcardUrl } from "./wildcards";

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
const MAX_MIRRORS = 16;
export const isCurlCommand = (text: string): boolean => /^\s*curl(\.exe)?\s/i.test(text);

/** `URL.parse` is missing in the web view of older macOS versions. */
function parse(text: string): URL | null {
  try {
    return new URL(text);
  } catch {
    return null;
  }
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

/** Sites whose links lead to a page with a video and not to a file. yt-dlp knows many more. */
const VIDEO_SITES =
  /(^|\.)(youtube\.com|youtu\.be|vimeo\.com|dailymotion\.com|dai\.ly|twitch\.tv|tiktok\.com|instagram\.com|facebook\.com|fb\.watch|twitter\.com|x\.com|reddit\.com|soundcloud\.com|bilibili\.com|streamable\.com|rumble\.com|odysee\.com)$/;

/** Whether a web link can lead to a page, and whether that page is one of a site for videos. */
export function pageKind({ text, kind, problem }: InputLine): "video" | "page" | null {
  const url = kind === "link" && !problem && /^https?:/i.test(text) ? parse(text) : null;
  if (!url) return null;
  if (VIDEO_SITES.test(url.hostname)) return "video";
  return /\/[^/]+\.(?!(html?|php|aspx?|jsp)$)[a-z\d]{1,8}$/i.test(url.pathname) ? null : "page";
}

/** Whether the address names a list of videos. */
export const isVideoList = (text: string): boolean => /[?&]list=|\/playlist\b/i.test(text);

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

/** Whether the address itself is one in the network at home, or on this computer. */
export function isOwnNetwork(text: string): boolean {
  const host = parse(text)?.hostname.toLowerCase() ?? "";
  if (/^[\d.]+$/.test(host)) {
    const [a, b = 0] = host.split(".").map(Number);
    if (a === 172) return b >= 16 && b < 32;
    if (a === 100) return b >= 64 && b < 128;
    return a === 10 || a === 127 || (a === 192 && b === 168);
  }
  if (host.startsWith("[")) return /^\[(::1]|f[cd]|fe[89ab])/.test(host);
  return host !== "" && (!host.includes(".") || /\.(local|lan|home|internal|home\.arpa)$/.test(host));
}

/** The name at the end of a link, as the server will probably call the file. */
export function fileNameOf(text: string): string {
  const last = parse(text)?.pathname.split("/").at(-1) ?? "";
  try {
    return decodeURIComponent(last);
  } catch {
    return last;
  }
}

/** Whether all lines can be one file on several servers: the same name on different hosts. */
export function areMirrors(lines: readonly InputLine[]): boolean {
  if (lines.length < 2 || lines.length > MAX_MIRRORS) return false;
  if (!lines.every(({ text, kind }) => kind === "link" && /^https?:/i.test(text))) return false;
  const names = new Set(lines.map(({ text }) => fileNameOf(text).toLowerCase()));
  const hosts = new Set(lines.map(({ text }) => parse(text)?.host));
  return names.size === 1 && !names.has("") && hosts.size === lines.length;
}

/** Whether the "Add download" dialog can do something with this text. */
export function isAddable(text: string): boolean {
  if (isCurlCommand(text)) return true;
  const lines = readInput(text);
  return lines.length > 0 && lines.every((line) => !line.problem);
}

/** Host names from a text field; Rust checks them. */
export const splitHosts = (text: string): string[] => text.split(/[\s,;]+/).filter(Boolean);
