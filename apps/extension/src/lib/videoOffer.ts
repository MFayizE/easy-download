import { parseHttpUrl } from "./classify";
import { canSendStream, isSegmented, type DetectedStream } from "./streamSniffer";

/** The registered script behind the button on videos (`entrypoints/video-button.ts`). */
export const VIDEO_SCRIPT_ID = "downdeck-video-button";
export const VIDEO_SCRIPT_FILE = "video-button.js";

const YOUTUBE = ["youtube.com", "youtube-nocookie.com", "youtu.be", "googlevideo.com"];
/** The script does not even run there. */
export const VIDEO_SCRIPT_EXCLUDED = YOUTUBE.map((site) => `*://*.${site}/*`);

/** The terms of YouTube and of the extension stores do not allow a download button for it. */
export function isYouTube(host: string): boolean {
  return YOUTUBE.some((site) => host === site || host.endsWith(`.${site}`));
}

export interface VideoMessage {
  type: "video_offer" | "video_save";
  /** The address of the video. `null`: the page feeds the video itself, as it does for a stream. */
  src: URL | null;
}

/** Reads what a page script asks. The page can control such a script, so nothing else gets through. */
export function readVideoMessage(raw: unknown): VideoMessage | null {
  if (!raw || typeof raw !== "object") return null;
  const { type, src } = raw as Record<string, unknown>;
  if (type !== "video_offer" && type !== "video_save") return null;
  if (src === undefined) return { type, src: null };
  const url = typeof src === "string" ? parseHttpUrl(src) : null;
  return url && { type, src: url };
}

/** `file`: one click is enough. `choose`: the person must see and choose what to load. */
export type VideoOffer =
  | { kind: "file"; url: URL; stream?: DetectedStream }
  | { kind: "choose" }
  | null;

/** What Downdeck can load of a video, from its address and from the streams that were found in its tab. */
export function offerVideo(src: URL | null, streams: DetectedStream[]): VideoOffer {
  if (src) {
    if (isYouTube(src.hostname)) return null;
    const stream = streams.find((s) => s.url === src.href);
    if (stream && !canSendStream(stream)) return null;
    const playlist = stream ? isSegmented(stream) : /\.(m3u8|mpd)$/i.test(src.pathname);
    return playlist ? { kind: "choose" } : { kind: "file", url: src, stream };
  }
  // Nothing shows that a file which was found in the tab belongs to this very video, not even a single one.
  const found = streams.some((s) => s.kind !== "audio" && canSendStream(s) && !isYouTube(s.host));
  return found ? { kind: "choose" } : null;
}
