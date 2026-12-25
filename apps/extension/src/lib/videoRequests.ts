import { parseHttpUrl } from "./classify";
import type { NativeReply } from "./nativePort";
import { isVideoButtonMuted } from "./settings";
import { cleanTitle, STREAM_FAILURE_TEXT, streamFailure, type StreamFailure } from "./streamPicker";
import {
  canSendStream,
  classifyStreamResponse,
  describeVideo,
  isSegmented,
  type DetectedStream,
  type StreamInspectionInfo,
} from "./streamSniffer";
import type { ExtensionSettings } from "./types";
import { offerVideo, videoPage, type VideoExtras, type VideoMessage, type VideoPick, type VideoRows } from "./videoOffer";
import { fileRows, mediaRows, noRows, streamRows } from "./videoRows";

export type SendResult = { ok: true; id: string } | { ok: false; error: StreamFailure };
export type InspectResult = { ok: true; inspection: StreamInspectionInfo } | { ok: false; error: StreamFailure };

/** Who asks. All of it comes from the browser, not from the page. */
export interface VideoAsker {
  tabId: number;
  frameId?: number;
  /** The address of the frame, as the browser names it. */
  url?: string;
  tabUrl?: string;
}

/** What the answers need from the background page. */
export interface VideoDeps {
  settings(): Promise<ExtensionSettings>;
  hasSiteAccess(): Promise<boolean>;
  muteSite(host: string): Promise<void>;
  /** The streams that a tab has loaded, newest first. */
  streams(tabId: number): Promise<DetectedStream[]>;
  addStream(stream: DetectedStream): Promise<void>;
  tabTitle(tabId: number): Promise<string | undefined>;
  /** Starts Downdeck if it does not run, within the limits for things that a page can cause. */
  request(op: string, payload: Record<string, unknown>): Promise<NativeReply>;
  inspectStream(tabId: number, url: string): Promise<InspectResult>;
  sendStream(tabId: number, stream: DetectedStream, pick: Pick<VideoPick, "variantId" | "audioId">): Promise<SendResult>;
  /** Shows a new download in the popup and at the icon, or that it did not work. */
  report(sent: { id: string; filename: string } | null): Promise<void>;
}

/** Streams to look at for one list, four at a time. */
const MAX_LOOKS = 12;
const LOOKS_AT_ONCE = 4;

/** Reasons to stop. With any other one, yt-dlp may still read the page. */
const FINAL: readonly StreamFailure[] = ["daemon_offline", "host_missing", "update_app", "no_answer", "no_space"];

/** What the button on a video asks. The answer goes back to a page, so it holds only what the list shows. */
export async function answerVideo(
  { type, src, page, choice }: VideoMessage,
  asker: VideoAsker,
  deps: VideoDeps,
): Promise<Record<string, unknown> | VideoRows> {
  const { tabId } = asker;
  const pageUrl = videoPage(page, asker.url);
  // The person means the site in the address bar, also when the video sits in a frame of another one.
  const site = [asker.tabUrl, pageUrl].map((url) => parseHttpUrl(url ?? "")?.hostname).find(Boolean);
  if (type === "video_mute_host") {
    if (!site) return { ok: false };
    await deps.muteSite(site);
    return { ok: true };
  }

  const [settings, access, tabStreams] = await Promise.all([deps.settings(), deps.hasSiteAccess(), deps.streams(tabId)]);
  const streams = tabStreams.filter((s) => s.frameId === undefined || s.frameId === asker.frameId);
  const allowed = settings.videoButton && access && !(site && isVideoButtonMuted(settings, site));
  const offer = allowed ? offerVideo(src, streams, pageUrl) : null;

  if (type === "video_offer") return { offer: offer?.kind ?? null };
  if (type === "video_qualities") {
    if (!offer) return noRows("refused");
    const list =
      offer.kind === "media"
        ? await listMedia(offer.url, deps)
        : offer.kind === "file"
          ? fileRows([offer.stream ?? describeVideo(tabId, offer.url, pageUrl)])
          : await listStreams(src, streams, asker, pageUrl, deps);
    const title = list.title ?? (await deps.tabTitle(tabId));
    return { ...list, ...(title ? { title } : {}) };
  }

  if (!offer) return answer({ ok: false, error: "refused" });
  if (!choice) {
    // The page has found out in the meantime that it is no plain file. The button then opens the list.
    if (offer.kind !== "file") return { offer: offer.kind };
    return answer(await deps.sendStream(tabId, offer.stream ?? describeVideo(tabId, offer.url, pageUrl), {}));
  }
  if (choice.kind === "media") {
    const target = parseHttpUrl(pageUrl ?? "");
    return answer(target ? await sendMedia(target, tabId, choice, deps) : { ok: false, error: "refused" });
  }
  // Only what the browser has seen in this tab, or the video itself. The page cannot name anything else.
  const picked =
    tabStreams.find((s) => s.url === choice.streamUrl) ??
    (choice.kind === "file" && src && src.href === choice.streamUrl ? describeVideo(tabId, src, pageUrl) : undefined);
  return answer(picked ? await deps.sendStream(tabId, picked, choice) : { ok: false, error: "refused" });
}

function answer(sent: SendResult): { ok: boolean; text: string } {
  return { ok: sent.ok, text: sent.ok ? "Sent to Downdeck" : STREAM_FAILURE_TEXT[sent.error] };
}

/** What yt-dlp has called the videos of the last pages. The title of a tab can hold more than that. */
const titles = new Map<string, string>();
const MAX_TITLES = 20;

/** The formats that yt-dlp finds in the page. */
async function listMedia(page: URL, deps: VideoDeps): Promise<VideoRows> {
  try {
    const list = mediaRows(await deps.request("inspect_media", { url: page.href }));
    titles.delete(page.href);
    if (list.title) titles.set(page.href, list.title);
    if (titles.size > MAX_TITLES) titles.delete([...titles.keys()][0] ?? "");
    return list;
  } catch (err) {
    const why = streamFailure(err);
    return { ...noRows(why), best: why === "failed" || why === "no_answer" };
  }
}

/** The qualities of the stream that the video plays, or the video files that the page has loaded. */
async function listStreams(
  src: URL | null,
  streams: DetectedStream[],
  { tabId, frameId }: VideoAsker,
  pageUrl: string | undefined,
  deps: VideoDeps,
): Promise<VideoRows> {
  let playlists = streams.filter((s) => isSegmented(s));
  if (src) {
    const own = streams.find((s) => s.url === src.href) ?? classifyStreamResponse({ tabId, frameId, url: src.href, documentUrl: pageUrl });
    // The inspection takes only streams that the tab is known to have.
    if (own && !streams.includes(own)) await deps.addStream(own);
    playlists = own ? [own] : [];
  }
  if (playlists.length === 0) return fileRows(streams.filter((s) => s.kind === "video" && canSendStream(s)));

  const { found, why } = await findMaster(playlists.slice(0, MAX_LOOKS), tabId, deps);
  if (found) return streamRows(found.stream.url, found.info);
  const page = parseHttpUrl(pageUrl ?? "");
  return FINAL.includes(why) || !page ? noRows(why) : await listMedia(page, deps);
}

interface Look {
  stream: DetectedStream;
  info: StreamInspectionInfo;
}

/**
 * A player loads one playlist with all qualities and then, again and again, the ones of single qualities.
 * So the newest is mostly not the one with the choice, and this looks for the newest that has one.
 */
async function findMaster(
  playlists: DetectedStream[],
  tabId: number,
  deps: VideoDeps,
): Promise<{ found?: Look; why: StreamFailure }> {
  const looks: Look[] = [];
  let why: StreamFailure = "failed";
  for (let i = 0; i < playlists.length; i += LOOKS_AT_ONCE) {
    const results = await Promise.all(
      playlists.slice(i, i + LOOKS_AT_ONCE).map(async (stream) => {
        const result: InspectResult = stream.inspection
          ? { ok: true, inspection: stream.inspection }
          : await deps.inspectStream(tabId, stream.url);
        return { stream, result };
      }),
    );
    for (const { stream, result } of results) {
      if (result.ok) looks.push({ stream, info: result.inspection });
      else why = result.error;
    }
    const master = looks.find(({ info }) => info.supported && info.variants.length > 0);
    if (master) return { found: master, why };
    if (FINAL.includes(why)) return { why };
  }
  // The picture is bigger than the sound and the subtitles, which can have playlists of their own.
  const size = ({ info }: Look) => info.estimatedBytes ?? 0;
  const usable = looks.filter(({ info }) => info.supported).sort((a, b) => size(b) - size(a));
  return { found: usable[0] ?? looks.find(({ info }) => info.drm) ?? looks[0], why };
}

/** Sends the address of a page to yt-dlp in the daemon. */
async function sendMedia(page: URL, tabId: number, pick: VideoPick & VideoExtras, deps: VideoDeps): Promise<SendResult> {
  try {
    const title = cleanTitle(titles.get(page.href) ?? (await deps.tabTitle(tabId)));
    const { id } = await deps.request("enqueue_media", {
      url: page.href,
      ...(title ? { source_title: title } : {}),
      ...(pick.formatSelector ? { format_selector: pick.formatSelector } : {}),
      ...(pick.embedSubtitles ? { embed_subtitles: true } : {}),
      ...(pick.embedThumbnail ? { embed_thumbnail: true } : {}),
      ...(pick.allowPlaylist ? { allow_playlist: true } : {}),
    });
    if (typeof id === "string") {
      await deps.report({ id, filename: title ?? page.hostname });
      return { ok: true, id };
    }
    await deps.report(null);
    return { ok: false, error: "failed" };
  } catch (err) {
    await deps.report(null);
    return { ok: false, error: streamFailure(err) };
  }
}
