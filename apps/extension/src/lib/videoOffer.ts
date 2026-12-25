import { parseHttpUrl } from "./classify";
import { canSendStream, isSegmented, type DetectedStream } from "./streamSniffer";

/** The registered script behind the button on videos (`entrypoints/video-button.ts`). */
export const VIDEO_SCRIPT_ID = "downdeck-video-button";
export const VIDEO_SCRIPT_FILE = "video-button.js";

/** One validated quality choice echoed back when the user picks an item in the in-page dropdown. */
export interface VideoSaveChoice {
  kind: "file" | "stream" | "media";
  streamUrl?: URL;
  variantId?: number;
  audioId?: number;
  formatSelector?: string;
  label?: string;
  embedSubtitles?: boolean;
  embedThumbnail?: boolean;
  allowPlaylist?: boolean;
}

export interface VideoMessage {
  type: "video_offer" | "video_qualities" | "video_save" | "video_mute_host";
  /** The address of the video. `null`: the page feeds the video itself, as it does for a stream. */
  src: URL | null;
  choice?: VideoSaveChoice;
}

function readUint32(v: unknown): number | undefined {
  return typeof v === "number" && Number.isSafeInteger(v) && v >= 0 && v <= 0xffffffff ? v : undefined;
}

function readSafeSelector(v: unknown): string | undefined {
  if (typeof v !== "string" || v.length === 0 || v.length > 256 || v.startsWith("-")) return undefined;
  if (/\p{Cc}/u.test(v)) return undefined;
  return v;
}

function readSafeLabel(v: unknown): string | undefined {
  if (typeof v !== "string") return undefined;
  const clean = v.replace(/\p{Cc}+/gu, " ").trim().slice(0, 48);
  return clean || undefined;
}

function readChoice(raw: unknown): VideoSaveChoice | undefined | null {
  if (raw === undefined) return undefined;
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  if (obj.kind !== "file" && obj.kind !== "stream" && obj.kind !== "media") return null;
  let streamUrl: URL | undefined;
  if (obj.streamUrl !== undefined) {
    const parsed = typeof obj.streamUrl === "string" ? parseHttpUrl(obj.streamUrl) : null;
    if (!parsed) return null;
    streamUrl = parsed;
  }
  const variantId = obj.variantId === undefined ? undefined : readUint32(obj.variantId);
  if (obj.variantId !== undefined && variantId === undefined) return null;
  const audioId = obj.audioId === undefined ? undefined : readUint32(obj.audioId);
  if (obj.audioId !== undefined && audioId === undefined) return null;
  const formatSelector = obj.formatSelector === undefined ? undefined : readSafeSelector(obj.formatSelector);
  if (obj.formatSelector !== undefined && formatSelector === undefined) return null;
  const label = readSafeLabel(obj.label);
  return {
    kind: obj.kind,
    ...(streamUrl ? { streamUrl } : {}),
    ...(variantId !== undefined ? { variantId } : {}),
    ...(audioId !== undefined ? { audioId } : {}),
    ...(formatSelector ? { formatSelector } : {}),
    ...(label ? { label } : {}),
    ...(obj.embedSubtitles === true ? { embedSubtitles: true } : {}),
    ...(obj.embedThumbnail === true ? { embedThumbnail: true } : {}),
    ...(obj.allowPlaylist === true ? { allowPlaylist: true } : {}),
  };
}

/** Reads what a page script asks. The page can control such a script, so nothing else gets through. */
export function readVideoMessage(raw: unknown): VideoMessage | null {
  if (!raw || typeof raw !== "object") return null;
  const { type, src, choice } = raw as Record<string, unknown>;
  if (
    type !== "video_offer" &&
    type !== "video_qualities" &&
    type !== "video_save" &&
    type !== "video_mute_host"
  ) {
    return null;
  }
  let parsedSrc: URL | null = null;
  if (src !== undefined) {
    const url = typeof src === "string" ? parseHttpUrl(src) : null;
    if (!url) return null;
    parsedSrc = url;
  }
  const parsedChoice = type === "video_save" ? readChoice(choice) : undefined;
  if (parsedChoice === null) return null;
  return {
    type,
    src: parsedSrc,
    ...(parsedChoice ? { choice: parsedChoice } : {}),
  };
}

/**
 * `file`: one click is enough for a direct video URL.
 * `choose`: the tab has detected streams — open the in-page quality dropdown.
 * `media`: page-fed (MSE/blob) video without a detected manifest (e.g. YouTube, Vimeo) —
 *          probe qualities and download via the local daemon's verified `yt-dlp` sidecar.
 */
export type VideoOffer =
  | { kind: "file"; url: URL; stream?: DetectedStream }
  | { kind: "choose" }
  | { kind: "media"; url: URL }
  | null;

/** What Downdeck can load of a video, from its address, tab streams, and frame page URL. */
export function offerVideo(
  src: URL | null,
  streams: DetectedStream[],
  pageUrl?: string,
): VideoOffer {
  if (src) {
    const stream = streams.find((s) => s.url === src.href);
    if (stream && !canSendStream(stream)) return null;
    const playlist = stream ? isSegmented(stream) : /\.(m3u8|mpd)$/i.test(src.pathname);
    return playlist ? { kind: "choose" } : { kind: "file", url: src, stream };
  }
  const videoStreams = streams.filter((s) => s.kind !== "audio");
  if (videoStreams.some((s) => canSendStream(s))) return { kind: "choose" };
  // Never fall back to page-media if a detected video stream in this tab was explicitly refused (e.g. DRM).
  if (videoStreams.length > 0) return null;
  const page = pageUrl ? parseHttpUrl(pageUrl) : null;
  return page ? { kind: "media", url: page } : null;
}
