import { extractExtension } from "./classify";
import { formatBytes } from "./format";
import type { NativeReply } from "./nativePort";
import { STREAM_FAILURE_TEXT, variantLabel, type StreamFailure } from "./streamPicker";
import type { DetectedStream, StreamInspectionInfo } from "./streamSniffer";
import type { VideoRow, VideoRows } from "./videoOffer";

const MAX_ROWS = 12;
export const PROTECTED_TEXT = "This video is copy-protected, so it cannot be downloaded.";

const FFMPEG_TEXT = "Better qualities need FFmpeg. Add it in Downdeck, Settings, Browser and video.";

/** Failures that end when the person does something or waits. The others stay. */
const CAN_PASS: readonly StreamFailure[] = ["daemon_offline", "host_missing", "install_ytdlp", "no_answer", "no_space", "failed"];

export function noRows(why: StreamFailure): VideoRows {
  return { rows: [], error: STREAM_FAILURE_TEXT[why], again: CAN_PASS.includes(why) };
}

const text = (v: unknown): string | undefined => (typeof v === "string" && v ? v : undefined);
const positive = (v: unknown): number | undefined =>
  typeof v === "number" && Number.isFinite(v) && v > 0 ? v : undefined;
const about = (bytes: number | undefined) => (bytes ? { size: `~${formatBytes(bytes)}` } : {});

/** Rows from an `inspect_media` reply, which yt-dlp has filled. */
export function mediaRows(reply: NativeReply): VideoRows {
  if (reply.drm === true) return { rows: [], error: PROTECTED_TEXT };
  const options = Array.isArray(reply.options) ? (reply.options as unknown[]) : [];
  const rows = options.slice(0, MAX_ROWS + 1).flatMap((raw): VideoRow[] => {
    if (!raw || typeof raw !== "object") return [];
    const option = raw as Record<string, unknown>;
    const formatSelector = text(option.format_selector);
    if (!formatSelector) return [];
    return [
      {
        label: text(option.label) ?? "Best quality",
        format: (text(option.ext) ?? (option.audio_only === true ? "M4A" : "MP4")).toUpperCase(),
        ...about(positive(option.estimated_bytes)),
        pick: { kind: "media", formatSelector },
      },
    ];
  });
  const title = text(reply.title);
  const durationMs = positive(reply.duration_ms);
  return {
    ...(title ? { title } : {}),
    ...(durationMs ? { durationMs } : {}),
    ...(rows.length > 0 ? { rows } : { ...noRows("failed"), best: true }),
    ...(rows.length > 0 && reply.missing_tool === "ffmpeg" ? { hint: FFMPEG_TEXT } : {}),
  };
}

/** Rows from the qualities of a stream, one for each height. The engine writes an MP4 file. */
export function streamRows(streamUrl: string, info: StreamInspectionInfo): VideoRows {
  if (info.drm) return { rows: [], error: PROTECTED_TEXT };
  if (!info.supported) return noRows("refused");
  const { durationMs } = info;
  const length = durationMs ? { durationMs } : {};
  const audio = info.audio.find((a) => a.default) ?? info.audio[0];
  const sound = audio ? { audioId: audio.id } : {};
  // A playlist without qualities of its own is one quality already.
  if (info.variants.length === 0) {
    const row: VideoRow = { label: "Best quality", format: "MP4", ...about(info.estimatedBytes), pick: { kind: "stream", streamUrl, ...sound } };
    return { ...length, rows: [row] };
  }
  const heights = new Set<number>();
  const rows = info.variants
    .filter((v) => v.supported)
    .sort((a, b) => (b.height ?? 0) - (a.height ?? 0) || (b.bandwidth ?? 0) - (a.bandwidth ?? 0))
    .filter(({ height }) => !height || (!heights.has(height) && heights.add(height)))
    .slice(0, MAX_ROWS)
    .map((v): VideoRow => ({
      label: !v.height ? variantLabel(v) : v.height >= 2160 ? `4K (${v.height}p)` : `${v.height}p`,
      format: "MP4",
      ...about(v.bandwidth && durationMs ? (v.bandwidth / 8) * (durationMs / 1000) : undefined),
      pick: { kind: "stream", streamUrl, variantId: v.id, ...sound },
    }));
  return rows.length > 0 ? { ...length, rows } : noRows("refused");
}

/** Rows for video files that the page has loaded. */
export function fileRows(files: DetectedStream[]): VideoRows {
  const rows = files.slice(0, MAX_ROWS).map((file, i): VideoRow => {
    const format = extractExtension(file.url).toUpperCase();
    // A long code says less than a number.
    const isCode = /^[0-9a-f-]{20,}(\.\w+)?$/i.test(file.label);
    return {
      label: files.length === 1 ? "Original file" : isCode ? `Video ${i + 1}` : file.label,
      ...(/^[A-Z0-9]{2,5}$/.test(format) ? { format } : {}),
      ...(file.contentLength ? { size: formatBytes(file.contentLength) } : {}),
      pick: { kind: "file", streamUrl: file.url },
    };
  });
  return rows.length > 0 ? { rows } : noRows("failed");
}
