import { NativeClientError, type NativeReply } from "./nativePort";
import type { StreamAudioInfo, StreamInspectionInfo, StreamVariantInfo } from "./streamSniffer";

export const OPEN_PICKER_COMMAND = "open-stream-picker";
/** Session flag that tells the popup to start in the picker. */
export const OPEN_PICKER_KEY = "downdeck_open_picker_v1";
export const OPEN_PICKER_MS = 5_000;
/** Reading a playlist and planning a stream need several requests in the daemon. */
export const STREAM_REQUEST_TIMEOUT_MS = 30_000;

const MAX_CHOICES = 64;
const MAX_TITLE_BYTES = 512;

const text = (v: unknown): string | undefined =>
  typeof v === "string" && v.length > 0 ? v.slice(0, 200) : undefined;
const count = (v: unknown): number | undefined =>
  typeof v === "number" && Number.isSafeInteger(v) && v >= 0 ? v : undefined;

/** An id the native host accepts (`u32`). */
export function choiceId(v: unknown): number | undefined {
  const n = count(v);
  return n !== undefined && n <= 0xffffffff ? n : undefined;
}

function list<T>(raw: unknown, read: (item: Record<string, unknown>) => T | null): T[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .slice(0, MAX_CHOICES)
    .map((item) => (item && typeof item === "object" ? read(item as Record<string, unknown>) : null))
    .filter((item): item is T => item !== null);
}

/** Reads an `inspect_stream` reply. `null`: the host is older than the native engine. */
export function readInspection(reply: NativeReply): StreamInspectionInfo | null {
  const drm = reply.drm_status === "drm_unsupported";
  if (typeof reply.supported !== "boolean" && !drm) return null;
  const variants = list<StreamVariantInfo>(reply.variants, (v) => {
    const id = choiceId(v.id);
    if (id === undefined) return null;
    const width = count(v.width);
    const height = count(v.height);
    const bandwidth = count(v.bandwidth);
    const codecs = text(v.codecs);
    return {
      id,
      supported: v.supported === true,
      ...(width !== undefined ? { width } : {}),
      ...(height !== undefined ? { height } : {}),
      ...(bandwidth !== undefined ? { bandwidth } : {}),
      ...(codecs ? { codecs } : {}),
    };
  });
  const audio = list<StreamAudioInfo>(reply.audio, (a) => {
    const id = choiceId(a.id);
    if (id === undefined) return null;
    const language = text(a.language);
    return {
      id,
      name: text(a.name) ?? `Track ${id + 1}`,
      default: a.default === true,
      ...(language ? { language } : {}),
    };
  });
  const reason = text(reply.reason);
  const durationMs = count(reply.duration_ms);
  const estimatedBytes = count(reply.estimated_bytes);
  return {
    supported: reply.supported === true && !drm,
    drm,
    variants,
    audio,
    ...(reason ? { reason } : {}),
    ...(durationMs !== undefined ? { durationMs } : {}),
    ...(estimatedBytes !== undefined ? { estimatedBytes } : {}),
  };
}

export function variantLabel(v: StreamVariantInfo): string {
  const parts: string[] = [];
  if (v.height) parts.push(`${v.height}p`);
  if (v.bandwidth) {
    parts.push(
      v.bandwidth >= 1_000_000
        ? `${(v.bandwidth / 1_000_000).toFixed(1)} Mbit/s`
        : `${Math.round(v.bandwidth / 1000)} kbit/s`,
    );
  }
  if (parts.length === 0) parts.push(`Quality ${v.id + 1}`);
  return parts.join(" · ") + (v.supported ? "" : " (not supported)");
}

export function audioLabel(a: StreamAudioInfo): string {
  return a.language && a.language !== a.name ? `${a.name} (${a.language})` : a.name;
}

/** A page title the host accepts: one line, no control characters, at most 512 bytes. */
export function cleanTitle(raw: string | undefined): string | undefined {
  let title = (raw ?? "")
    .replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\p{Cs}]+/gu, " ")
    .replace(/\s+/g, " ")
    .trim();
  const bytes = new TextEncoder();
  if (bytes.encode(title).length > MAX_TITLE_BYTES) {
    // 512 bytes hold at least 128 code points.
    title = [...title].slice(0, 128).join("").trim();
  }
  return title || undefined;
}

/** A file name the host accepts, or nothing: the daemon then takes the name from the URL. */
export function fileNameHint(label: string): string | undefined {
  const name = label.replace(/[\p{Cc}/\\]/gu, "_").trim();
  const usable = name !== "" && name !== "." && name !== "..";
  return usable && new TextEncoder().encode(name).length <= 255 ? name : undefined;
}

export interface EnqueueStreamInput {
  url: string;
  referrer?: string;
  headers?: Record<string, string>;
  consent: { cookies: boolean; authorization: boolean };
  variantId?: number;
  audioId?: number;
  title?: string;
}

/** The `enqueue_stream` payload. The folder is always the user's own default. */
export function enqueueStreamPayload(input: EnqueueStreamInput): Record<string, unknown> {
  const title = cleanTitle(input.title);
  return {
    url: input.url,
    consent: input.consent,
    ...(input.referrer ? { referrer: input.referrer } : {}),
    ...(input.headers && Object.keys(input.headers).length > 0 ? { headers: input.headers } : {}),
    ...(input.variantId !== undefined ? { variant_id: input.variantId } : {}),
    ...(input.audioId !== undefined ? { audio_id: input.audioId } : {}),
    ...(title ? { source_title: title } : {}),
  };
}

export type StreamFailure =
  | "update_app"
  | "daemon_offline"
  | "host_missing"
  | "no_space"
  | "install_ytdlp"
  | "no_answer"
  | "refused"
  | "failed";

/** Every request here is valid for a current host, so `invalid_request` means an older one. */
export function streamFailure(err: unknown): StreamFailure {
  if (!(err instanceof NativeClientError)) return "failed";
  if (err.code === "invalid_request" || err.code === "unsupported_version") return "update_app";
  if (err.code === "daemon_offline") return "daemon_offline";
  if (err.code === "host_missing") return "host_missing";
  if (err.code === "timeout" || err.code === "host_disconnected") return "no_answer";
  if (err.daemonCode === "InsufficientDiskSpace") return "no_space";
  // The answer of the daemon while yt-dlp is missing, too old or not the file that was checked.
  if (err.http === 409 && err.daemonCode === "Conflict") return "install_ytdlp";
  if (err.http === 422) return "refused";
  return "failed";
}

export const STREAM_FAILURE_TEXT: Record<StreamFailure, string> = {
  update_app: "Update the Downdeck app to save videos from the browser.",
  daemon_offline: "Downdeck is not running. Open it, then try again.",
  host_missing: "This browser is not connected to Downdeck. Open Downdeck to connect it.",
  no_space: "There is not enough free disk space for this video.",
  install_ytdlp: "This site needs yt-dlp, a free helper. Install it in Downdeck: Settings, Browser and video.",
  no_answer: "Downdeck did not answer in time. Try again.",
  refused: "Downdeck cannot save this video.",
  failed: "Downdeck could not read this video.",
};
