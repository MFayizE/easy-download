import { describe, expect, it } from "vitest";
import { dedupLinks, detectPaginationLinks, expandPaginationSeries, groupIntoPackages } from "./linkgrabber";
import {
  attachStreamInspection,
  canSendStream,
  classifyStreamResponse,
  emptyStreamStore,
  evictTabStreams,
  getTabStreams,
  MAX_STREAMS_GLOBAL,
  MAX_STREAMS_PER_TAB,
  MIN_PROGRESSIVE_MEDIA_BYTES,
  recordStreamEntry,
} from "./streamSniffer";

describe("streamSniffer (M4.4)", () => {
  it("classifies HLS, DASH, and >= 512 KiB progressive media, ignoring tiny clips", () => {
    const hls = classifyStreamResponse({
      tabId: 1,
      url: "https://cdn.example/video/master.m3u8",
      statusCode: 200,
      responseHeaders: [{ name: "Content-Type", value: "application/vnd.apple.mpegurl" }],
      documentUrl: "https://example.com/watch",
    });
    expect(hls?.kind).toBe("hls");
    expect(hls?.referrer).toBe("https://example.com/watch");

    const dash = classifyStreamResponse({
      tabId: 1,
      url: "https://cdn.example/stream.mpd",
      statusCode: 200,
      responseHeaders: [{ name: "Content-Type", value: "application/dash+xml" }],
    });
    expect(dash?.kind).toBe("dash");

    const tinyAudio = classifyStreamResponse({
      tabId: 1,
      url: "https://cdn.example/beep.mp3",
      statusCode: 200,
      responseHeaders: [
        { name: "Content-Type", value: "audio/mpeg" },
        { name: "Content-Length", value: String(MIN_PROGRESSIVE_MEDIA_BYTES - 1) },
      ],
    });
    expect(tinyAudio).toBeNull();

    const bigVideo = classifyStreamResponse({
      tabId: 1,
      url: "https://cdn.example/movie.mp4",
      statusCode: 200,
      responseHeaders: [
        { name: "Content-Type", value: "video/mp4" },
        { name: "Content-Length", value: String(MIN_PROGRESSIVE_MEDIA_BYTES) },
      ],
    });
    expect(bigVideo?.kind).toBe("video");
  });

  it("enforces <= 20/tab and <= 100 global LRU bounds and evicts on tab close", () => {
    let store = emptyStreamStore();
    for (let i = 0; i < MAX_STREAMS_PER_TAB + 5; i++) {
      const entry = classifyStreamResponse({
        tabId: 7,
        url: `https://cdn.example/s${i}.m3u8`,
        statusCode: 200,
      });
      if (entry) store = recordStreamEntry(store, entry);
    }
    expect(getTabStreams(store, 7).length).toBe(MAX_STREAMS_PER_TAB);

    for (let tab = 10; tab < 20; tab++) {
      for (let j = 0; j < 15; j++) {
        const entry = classifyStreamResponse({
          tabId: tab,
          url: `https://cdn.example/t${tab}-${j}.m3u8`,
          statusCode: 200,
        });
        if (entry) store = recordStreamEntry(store, entry);
      }
    }
    expect(store.entries.length).toBe(MAX_STREAMS_GLOBAL);

    store = evictTabStreams(store, 19);
    expect(getTabStreams(store, 19).length).toBe(0);
  });

  it("shows the size of the whole file after a jump in the video", () => {
    const part = (contentRange: string) =>
      classifyStreamResponse({
        tabId: 1,
        url: "https://cdn.example/film.mp4",
        statusCode: 206,
        responseHeaders: [
          { name: "Content-Type", value: "video/mp4" },
          { name: "Content-Length", value: "700000" },
          { name: "Content-Range", value: contentRange },
        ],
      })?.contentLength;
    expect(part("bytes 99300000-99999999/100000000")).toBe(100_000_000);
    expect(part("bytes 0-699999/*")).toBe(700_000);
  });

  it("leaves out pieces of a track, but not a playlist beside them", () => {
    const kind = (url: string) =>
      classifyStreamResponse({
        tabId: 1,
        url,
        responseHeaders: [
          { name: "Content-Type", value: "video/mp4" },
          { name: "Content-Length", value: "900000" },
        ],
      })?.kind;
    expect(kind("https://r1.googlevideo.com/videoplayback?id=1")).toBeUndefined();
    expect(kind("https://vod-adaptive-ak.vimeocdn.com/1/seg.mp4")).toBeUndefined();
    expect(kind("https://cdn.example/film.mp4?range=0-900000")).toBeUndefined();
    expect(kind("https://vod-adaptive-ak.vimeocdn.com/1/master.m3u8")).toBe("hls");
    expect(kind("https://cdn.example/film.mpd?range=1")).toBe("dash");
  });

  it("takes a file with a new token for the same one, but not another file of the same script", () => {
    const add = (urls: Array<[string, number]>) =>
      urls.reduce((store, [url, size]) => {
        const entry = classifyStreamResponse({
          tabId: 1,
          url,
          responseHeaders: [
            { name: "content-type", value: "video/mp4" },
            { name: "content-length", value: String(size) },
          ],
        });
        return entry ? recordStreamEntry(store, entry) : store;
      }, emptyStreamStore()).entries.map((e) => e.url);
    expect(add([["https://cdn.example/a.mp4?token=1", 900_000], ["https://cdn.example/a.mp4?token=2", 900_000]])).toEqual([
      "https://cdn.example/a.mp4?token=2",
    ]);
    expect(add([["https://cdn.example/video.php?id=1", 900_000], ["https://cdn.example/video.php?id=2", 950_000]])).toHaveLength(2);
  });

  it("blocks sending streams that were refused", () => {
    let store = emptyStreamStore();
    const entry = classifyStreamResponse({
      tabId: 1,
      url: "https://cdn.example/drm.m3u8",
      statusCode: 200,
    });
    expect(entry).not.toBeNull();
    if (!entry) return;
    store = recordStreamEntry(store, entry);
    expect(canSendStream(entry)).toBe(true);

    store = attachStreamInspection(store, 1, entry.url, {
      supported: false,
      drm: true,
      variants: [],
      audio: [],
    });
    const updated = getTabStreams(store, 1)[0];
    expect(updated).toBeDefined();
    if (!updated) return;
    expect(canSendStream(updated)).toBe(false);
  });
});

describe("LinkGrabber v2 grouping and pagination (M4.4)", () => {
  const sample = dedupLinks([
    { url: "https://alpha.example/season_01_ep01.mp4", text: "Ep 1", tag: "a" },
    { url: "https://alpha.example/season_01_ep02.mp4", text: "Ep 2", tag: "a" },
    { url: "https://beta.example/archive.zip", text: "Zip", tag: "a" },
    { url: "https://alpha.example/gallery?page=2", text: "Next", tag: "a" },
    { url: "https://alpha.example/gallery/page/3", text: "3", tag: "a" },
    { url: "https://other.example/gallery?page=4", text: "Cross-origin", tag: "a" },
  ]);

  it("groups by domain, preset, and custom regex capture group", () => {
    const byDomain = groupIntoPackages(sample, "domain");
    expect(byDomain.length).toBe(3);
    expect(byDomain[0]?.key).toBe("alpha.example");

    const byPreset = groupIntoPackages(sample, "preset");
    expect(byPreset.some((g) => g.key === "media" && g.items.length === 2)).toBe(true);
    expect(byPreset.some((g) => g.key === "archives" && g.items.length === 1)).toBe(true);

    const byRegex = groupIntoPackages(sample, "regex", "^(season_\\d+)");
    expect(byRegex.some((g) => g.key === "season_01" && g.items.length === 2)).toBe(true);
  });

  it("detects only same-origin gallery pagination links", () => {
    const pages = detectPaginationLinks(sample, "https://alpha.example/gallery?page=1");
    expect(pages.map((p) => p.pageNumber)).toEqual([2, 3]);
  });
});

describe("the pages of a list (not used yet)", () => {
  it("counts from the first page, in order, for all three kinds of links", () => {
    expect(expandPaginationSeries(["https://a.test/about", "https://a.test/list?sort=new&page=3#top"], 4)).toEqual([
      "https://a.test/list?sort=new&page=1",
      "https://a.test/list?sort=new&page=2",
      "https://a.test/list?sort=new&page=3",
      "https://a.test/list?sort=new&page=4",
    ]);
    expect(expandPaginationSeries(["https://a.test/list?page=all&p=2"], 2)).toEqual([
      "https://a.test/list?page=all&p=1",
      "https://a.test/list?page=all&p=2",
    ]);
    expect(expandPaginationSeries(["https://a.test/blog/page/7/?q=1"], 12).at(-1)).toBe("https://a.test/blog/page/12/?q=1");
  });

  it("stays on the site of that link and within its limits", () => {
    expect(expandPaginationSeries(["https://a.test/?page=2", "https://b.test/?page=9"], 3).every((u) => u.startsWith("https://a.test/"))).toBe(true);
    expect(expandPaginationSeries(["https://a.test/?page=2"], 9_999)).toHaveLength(50);
    expect(expandPaginationSeries(["https://a.test/?page=2"], Number.NaN)).toHaveLength(20);
    expect(expandPaginationSeries(["https://a.test/x", "javascript:alert(1)"])).toEqual([]);
  });
});
