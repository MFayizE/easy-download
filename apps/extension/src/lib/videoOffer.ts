import { parseHttpUrl } from "./classify";
import { canSendStream, isSegmented, type DetectedStream } from "./streamSniffer";

/** The registered script behind the button on videos (`entrypoints/video-button.ts`). */
export const VIDEO_SCRIPT_ID = "downdeck-video-button";
export const VIDEO_SCRIPT_FILE = "video-button.js" as const;

/** One thing to download: a file, one quality of a stream, or one format of the video of a page. */
export interface VideoPick {
  kind: "file" | "stream" | "media";
  streamUrl?: string;
  variantId?: number;
  audioId?: number;
  formatSelector?: string;
}

/** Extras for the video of a page. */
export interface VideoExtras {
  embedSubtitles?: boolean;
  embedThumbnail?: boolean;
  allowPlaylist?: boolean;
}

/** A row of the list in the page. `pick` comes back when the person clicks it. */
export interface VideoRow {
  label: string;
  format?: string;
  size?: string;
  pick: VideoPick;
}

/** What the button gets for its list: rows, or a sentence that says why there are none. */
export interface VideoRows {
  title?: string;
  durationMs?: number;
  rows: VideoRow[];
  error?: string;
  /** Whether asking again can help, and whether the best quality can be tried without a list. */
  again?: boolean;
  best?: boolean;
  /** What would give more qualities. */
  hint?: string;
}

/** What the button in a page can ask. `page` is the address that the page has now. */
export type VideoRequest = { src?: string; page?: string } & (
  | { type: "video_offer" | "video_qualities" | "video_mute_host" }
  | { type: "video_save"; choice?: VideoPick & VideoExtras }
);

/** The same request after the check. */
export interface VideoMessage {
  type: VideoRequest["type"];
  /** The address of the video. `null`: the page feeds the video itself, as it does for a stream. */
  src: URL | null;
  page?: URL;
  choice?: VideoPick & VideoExtras;
}

const TYPES: readonly unknown[] = ["video_offer", "video_qualities", "video_save", "video_mute_host"];
const KINDS: readonly unknown[] = ["file", "stream", "media"];

const isUint32 = (v: unknown): v is number => Number.isInteger(v) && (v as number) >= 0 && (v as number) <= 0xffffffff;

/** A yt-dlp format. It must never look like an option of the program. */
const isSelector = (v: unknown): v is string =>
  typeof v === "string" && v.length > 0 && v.length <= 256 && !v.startsWith("-") && !/\p{Cc}/u.test(v);

const httpUrl = (v: unknown): URL | null => (typeof v === "string" ? parseHttpUrl(v) : null);

function readChoice(raw: unknown): (VideoPick & VideoExtras) | null {
  if (!raw || typeof raw !== "object") return null;
  const { kind, streamUrl, variantId, audioId, formatSelector, ...extras } = raw as Record<string, unknown>;
  if (!KINDS.includes(kind)) return null;
  const url = httpUrl(streamUrl);
  if (streamUrl !== undefined && !url) return null;
  if (variantId !== undefined && !isUint32(variantId)) return null;
  if (audioId !== undefined && !isUint32(audioId)) return null;
  if (formatSelector !== undefined && !isSelector(formatSelector)) return null;
  return {
    kind: kind as VideoPick["kind"],
    ...(url ? { streamUrl: url.href } : {}),
    ...(variantId !== undefined ? { variantId } : {}),
    ...(audioId !== undefined ? { audioId } : {}),
    ...(formatSelector !== undefined ? { formatSelector } : {}),
    ...(extras.embedSubtitles === true ? { embedSubtitles: true } : {}),
    ...(extras.embedThumbnail === true ? { embedThumbnail: true } : {}),
    ...(extras.allowPlaylist === true ? { allowPlaylist: true } : {}),
  };
}

/** Reads what a page script asks. The page can control such a script, so nothing else gets through. */
export function readVideoMessage(raw: unknown): VideoMessage | null {
  if (!raw || typeof raw !== "object") return null;
  const { type, src, page, choice } = raw as Record<string, unknown>;
  if (!TYPES.includes(type)) return null;
  const video = httpUrl(src);
  if (src !== undefined && !video) return null;
  const wanted = type === "video_save" && choice !== undefined ? readChoice(choice) : undefined;
  if (wanted === null) return null;
  // Not every page has an http address, for example one that another page has written.
  const address = httpUrl(page);
  return {
    type: type as VideoMessage["type"],
    src: video,
    ...(address ? { page: address } : {}),
    ...(wanted ? { choice: wanted } : {}),
  };
}

/**
 * The address of the page with the video. After a click inside a page such as YouTube, Chromium goes on
 * naming the address that was loaded first as the sender, so the script says the present one. It
 * counts only on the same site, because a page can change its address only there.
 */
export function videoPage(page: URL | undefined, senderUrl: string | undefined): string | undefined {
  const sender = senderUrl ? parseHttpUrl(senderUrl) : null;
  return page && page.origin === sender?.origin ? page.href : sender?.href;
}

/**
 * `file`: a video with its own address, one click is enough.
 * `choose`: the page has loaded streams, so the person picks a quality.
 * `media`: the page feeds the video and no stream was seen (YouTube, Vimeo). yt-dlp reads the page.
 */
export type VideoOffer =
  | { kind: "file"; url: URL; stream?: DetectedStream }
  | { kind: "choose" }
  | { kind: "media"; url: URL }
  | null;

/** What Downdeck can load of a video. `streams` are the ones of its frame, newest first. */
export function offerVideo(src: URL | null, streams: DetectedStream[], pageUrl?: string): VideoOffer {
  if (src) {
    const stream = streams.find((s) => s.url === src.href);
    if (stream && !canSendStream(stream)) return null;
    const playlist = stream ? isSegmented(stream) : /\.(m3u8|mpd)$/i.test(src.pathname);
    return playlist ? { kind: "choose" } : { kind: "file", url: src, stream };
  }
  const videos = streams.filter((s) => s.kind !== "audio");
  if (videos.some(canSendStream)) return { kind: "choose" };
  // What was refused, for example because of copy protection, is not tried in another way.
  if (videos.length > 0) return null;
  const page = pageUrl ? parseHttpUrl(pageUrl) : null;
  return page ? { kind: "media", url: page } : null;
}
