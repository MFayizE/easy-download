import { describe, expect, it, vi } from "vitest";
import { NativeClientError } from "./nativePort";
import { defaultSettings } from "./settings";
import { STREAM_FAILURE_TEXT } from "./streamPicker";
import { describeVideo, type DetectedStream, type StreamInspectionInfo } from "./streamSniffer";
import { answerVideo, type InspectResult, type VideoAsker, type VideoDeps } from "./videoRequests";
import type { VideoRequest, VideoRows } from "./videoOffer";
import { readVideoMessage } from "./videoOffer";
import { fileRows, mediaRows, streamRows } from "./videoRows";

const SITE = "https://example.com";
const CDN = "https://cdn.example.com";
const asker: VideoAsker = { tabId: 7, frameId: 0, url: `${SITE}/first`, tabUrl: `${SITE}/watch` };
const stream = (path: string, over: Partial<DetectedStream> = {}): DetectedStream => ({
  ...describeVideo(7, new URL(path, CDN), `${SITE}/watch`),
  kind: path.endsWith(".m3u8") ? "hls" : "video",
  frameId: 0,
  ...over,
});
const info = (over: Partial<StreamInspectionInfo> = {}): StreamInspectionInfo => ({
  supported: true,
  drm: false,
  variants: [],
  audio: [],
  durationMs: 600_000,
  ...over,
});
const master = info({
  variants: [
    { id: 0, height: 720, bandwidth: 2_500_000, supported: true },
    { id: 1, height: 1080, bandwidth: 4_000_000, supported: true },
    { id: 2, height: 1080, bandwidth: 5_000_000, supported: true },
    { id: 3, height: 2160, bandwidth: 9_000_000, supported: false },
  ],
  audio: [
    { id: 4, name: "Deutsch", default: false },
    { id: 5, name: "English", default: true },
  ],
});

function setup(streams: DetectedStream[] = [], inspections: Record<string, StreamInspectionInfo | InspectResult> = {}) {
  const deps = {
    settings: vi.fn(async () => defaultSettings()),
    hasSiteAccess: vi.fn(async () => true),
    muteSite: vi.fn(async () => {}),
    streams: vi.fn(async () => streams),
    addStream: vi.fn(async () => {}),
    tabTitle: vi.fn(async () => "A page"),
    request: vi.fn<VideoDeps["request"]>(async (op) => ({
      v: 1,
      ok: true,
      ...(op === "inspect_media" ? { options: [{ label: "1080p", ext: "MP4", format_selector: "best" }] } : { id: "m1" }),
    })),
    inspectStream: vi.fn(async (_tab: number, url: string): Promise<InspectResult> => {
      const found = inspections[new URL(url).pathname] ?? { ok: false, error: "failed" };
      return "ok" in found ? found : { ok: true, inspection: found };
    }),
    sendStream: vi.fn<VideoDeps["sendStream"]>(async () => ({ ok: true, id: "s1" })),
    report: vi.fn(async () => {}),
  } satisfies VideoDeps;
  const ask = (request: VideoRequest, from: VideoAsker = asker) => answerVideo(readVideoMessage(request)!, from, deps);
  return { deps, ask, list: async (request: Partial<VideoRequest> = {}) => (await ask({ ...request, type: "video_qualities" })) as VideoRows };
}

describe("the page of a video", () => {
  it("is the one that is open now, not the one that was loaded first", async () => {
    const { deps, ask, list } = setup();
    const page = `${SITE}/watch?v=second`;
    await list({ page });
    expect(deps.request).toHaveBeenLastCalledWith("inspect_media", { url: page });
    await ask({ type: "video_save", page, choice: { kind: "media", formatSelector: "best", embedSubtitles: true } });
    expect(deps.request).toHaveBeenLastCalledWith("enqueue_media", {
      url: page,
      source_title: "A page",
      format_selector: "best",
      embed_subtitles: true,
    });
    expect(deps.report).toHaveBeenLastCalledWith({ id: "m1", filename: "A page" });
    // yt-dlp knows the title of the video better than the tab does.
    deps.request.mockResolvedValueOnce({ v: 1, ok: true, title: "The film", options: [{ label: "1080p", format_selector: "best" }] });
    await list({ page });
    await ask({ type: "video_save", page, choice: { kind: "media" } });
    expect(deps.request).toHaveBeenLastCalledWith("enqueue_media", { url: page, source_title: "The film" });
    expect(deps.report).toHaveBeenLastCalledWith({ id: "m1", filename: "The film" });
    // A page can say whatever it likes about its own site only.
    await list({ page: "https://bank.example/" });
    expect(deps.request).toHaveBeenLastCalledWith("inspect_media", { url: asker.url });
  });
});

describe("the list of a stream", () => {
  it("comes from the playlist with all qualities, also when the player has loaded others since", async () => {
    const levels = ["/1080.m3u8", "/audio.m3u8", "/480.m3u8", "/subs.m3u8", "/720.m3u8"].map((path) => stream(path));
    const { list, deps } = setup([...levels, stream("/master.m3u8")], {
      ...Object.fromEntries(levels.map((s) => [new URL(s.url).pathname, info()])),
      "/master.m3u8": master,
    });
    const { rows, title, durationMs } = await list();
    expect([title, durationMs]).toEqual(["A page", 600_000]);
    expect(rows.map(({ label, format, size }) => [label, format, size])).toEqual([
      ["1080p", "MP4", "~358 MB"],
      ["720p", "MP4", "~179 MB"],
    ]);
    expect(rows[0]!.pick).toEqual({ kind: "stream", streamUrl: `${CDN}/master.m3u8`, variantId: 2, audioId: 5 });
    expect(deps.request).not.toHaveBeenCalled();
  });

  it("is one row for a playlist without a choice, the biggest one", async () => {
    const { list } = setup([stream("/audio.m3u8"), stream("/video.m3u8")], {
      "/audio.m3u8": info({ estimatedBytes: 1_000_000 }),
      "/video.m3u8": info({ estimatedBytes: 90_000_000 }),
    });
    expect((await list()).rows).toEqual([
      { label: "Best quality", format: "MP4", size: "~85.8 MB", pick: { kind: "stream", streamUrl: `${CDN}/video.m3u8` } },
    ]);
  });

  it("looks only at the streams of the frame with the video", async () => {
    const ad = stream("/ad.m3u8", { frameId: 12 });
    const { ask, list, deps } = setup([ad, stream("/film.m3u8")], { "/film.m3u8": master, "/ad.m3u8": master });
    expect((await list()).rows[0]!.pick.streamUrl).toBe(`${CDN}/film.m3u8`);
    expect(deps.inspectStream).toHaveBeenCalledTimes(1);
    // Without a stream of its own, the page is what counts, not the advertisement.
    deps.streams.mockResolvedValue([ad]);
    expect(await ask({ type: "video_offer" })).toEqual({ offer: "media" });
  });

  it("knows a playlist that the video names itself, also when the browser has not seen it", async () => {
    const { list, deps } = setup([stream("/other.m3u8")], { "/own.m3u8": master, "/other.m3u8": master });
    const { rows } = await list({ src: `${CDN}/own.m3u8` });
    expect(deps.addStream).toHaveBeenCalledWith(expect.objectContaining({ url: `${CDN}/own.m3u8`, kind: "hls" }));
    expect(rows[0]!.pick.streamUrl).toBe(`${CDN}/own.m3u8`);
  });

  it.each(["daemon_offline", "host_missing", "no_answer"] as const)("says what is wrong instead of trying yt-dlp: %s", async (error) => {
    const { list, deps } = setup([stream("/a.m3u8")], { "/a.m3u8": { ok: false, error } });
    expect(await list()).toEqual({ rows: [], error: STREAM_FAILURE_TEXT[error], again: true, title: "A page" });
    expect(deps.request).not.toHaveBeenCalled();
  });

  it("tries yt-dlp when Downdeck cannot load the playlist, but never for a protected one", async () => {
    const { list, deps } = setup([stream("/a.m3u8")]);
    expect((await list()).rows).toHaveLength(1);
    expect(deps.request).toHaveBeenCalledWith("inspect_media", expect.anything());
    const drm = setup([stream("/a.m3u8")], { "/a.m3u8": info({ supported: false, drm: true }) });
    expect(await drm.list()).toEqual({ rows: [], error: "This video is copy-protected, so it cannot be downloaded.", title: "A page" });
    expect(drm.deps.request).not.toHaveBeenCalled();
  });
});

describe("a choice that comes back from a page", () => {
  it("can be only a stream of this tab or the video itself", async () => {
    const known = stream("/film.m3u8");
    const { ask, deps } = setup([known]);
    const save = (choice: Extract<VideoRequest, { type: "video_save" }>["choice"], src?: string) =>
      ask({ type: "video_save", ...(src ? { src } : {}), choice });
    expect(await save({ kind: "stream", streamUrl: known.url, variantId: 2, audioId: 5 })).toEqual({ ok: true, text: "Sent to Downdeck" });
    expect(deps.sendStream).toHaveBeenLastCalledWith(7, known, expect.objectContaining({ variantId: 2, audioId: 5 }));
    expect(await save({ kind: "file", streamUrl: `${CDN}/clip.mp4` }, `${CDN}/clip.mp4`)).toMatchObject({ ok: true });
    deps.sendStream.mockClear();
    for (const bad of [{ kind: "file", streamUrl: "http://192.168.0.1/config" }, { kind: "stream", streamUrl: `${CDN}/else.m3u8` }, { kind: "file" }] as const) {
      expect(await save(bad)).toEqual({ ok: false, text: STREAM_FAILURE_TEXT.refused });
      expect(await save(bad, `${CDN}/clip.mp4`)).toMatchObject({ ok: false });
    }
    expect(deps.sendStream).not.toHaveBeenCalled();
  });

  it("is asked for when a video is no plain file", async () => {
    const { ask, deps } = setup([stream("/film.m3u8")]);
    expect(await ask({ type: "video_save" })).toEqual({ offer: "choose" });
    expect(deps.sendStream).not.toHaveBeenCalled();
    expect(await ask({ type: "video_save", src: `${CDN}/clip.mp4` })).toMatchObject({ ok: true });
  });

  it("reports what went wrong", async () => {
    const { ask, deps } = setup();
    deps.request.mockRejectedValue(new NativeClientError("daemon_error", "", 409, "Conflict"));
    expect(await ask({ type: "video_save", choice: { kind: "media" } })).toEqual({ ok: false, text: STREAM_FAILURE_TEXT.install_ytdlp });
    expect(deps.report).toHaveBeenCalledWith(null);
  });
});

describe("hiding the button", () => {
  it("hides it on the site in the address bar, also from a player of another site in a frame", async () => {
    const { ask, deps } = setup();
    const player: VideoAsker = { tabId: 7, frameId: 3, url: "https://player.example.org/embed/1", tabUrl: "https://www.news.example/story" };
    expect(await ask({ type: "video_mute_host" }, player)).toEqual({ ok: true });
    expect(deps.muteSite).toHaveBeenCalledWith("www.news.example");
    deps.settings.mockResolvedValue({ ...defaultSettings(), videoButtonMutedHosts: ["www.news.example"] });
    expect(await ask({ type: "video_offer" }, player)).toEqual({ offer: null });
    expect(await ask({ type: "video_qualities" }, player)).toMatchObject({ rows: [], again: false });
    expect(await ask({ type: "video_save", choice: { kind: "media" } }, player)).toMatchObject({ ok: false });
    expect(deps.request).not.toHaveBeenCalled();
    // The same player on another site.
    expect(await ask({ type: "video_offer" }, { ...player, tabUrl: `${SITE}/` })).toEqual({ offer: "media" });
    expect(await ask({ type: "video_mute_host" }, { tabId: 7 })).toEqual({ ok: false });
  });
});

describe("rows", () => {
  it("from yt-dlp keep only what can be sent back", () => {
    const reply = {
      v: 1,
      ok: true,
      title: "Film",
      duration_ms: 65_000,
      options: [
        { label: "1080p", ext: "mp4", format_selector: "a", estimated_bytes: 52_428_800 },
        { label: "Audio only", audio_only: true, format_selector: "b", estimated_bytes: -1 },
        { label: "without a selector" },
        null,
      ],
    };
    expect(mediaRows(reply)).toEqual({
      title: "Film",
      durationMs: 65_000,
      rows: [
        { label: "1080p", format: "MP4", size: "~50.0 MB", pick: { kind: "media", formatSelector: "a" } },
        { label: "Audio only", format: "M4A", pick: { kind: "media", formatSelector: "b" } },
      ],
    });
    expect(mediaRows({ ...reply, missing_tool: "ffmpeg" }).hint).toContain("FFmpeg");
    expect(mediaRows({ v: 1, ok: true, options: [] })).toMatchObject({ rows: [], best: true, again: true });
    expect(mediaRows({ v: 1, ok: true, drm: true })).toEqual({ rows: [], error: expect.stringContaining("copy-protected") });
  });

  it("name qualities without a height by their speed, and refuse what cannot be saved", () => {
    const { rows } = streamRows("u", info({ variants: [{ id: 0, bandwidth: 96_000, supported: true }, { id: 1, height: 2160, supported: true }] }));
    expect(rows.map((r) => r.label)).toEqual(["4K (2160p)", "96 kbit/s"]);
    expect(streamRows("u", info({ variants: [{ id: 0, height: 720, supported: false }] }))).toMatchObject({ rows: [], again: false });
    expect(streamRows("u", info({ supported: false })).error).toBe(STREAM_FAILURE_TEXT.refused);
  });

  it("show the real kind of a file, and a number for a name that says nothing", () => {
    expect(fileRows([stream("/clip.webm", { contentLength: 2_097_152 })]).rows).toEqual([
      { label: "Original file", format: "WEBM", size: "2.00 MB", pick: { kind: "file", streamUrl: `${CDN}/clip.webm` } },
    ]);
    const two = fileRows([stream("/0f8fad5b-d9cb-469f-a165-70867728950e.mp4"), stream("/get")]).rows;
    expect(two.map(({ label, format }) => [label, format])).toEqual([["Video 1", "MP4"], ["get", undefined]]);
  });
});
