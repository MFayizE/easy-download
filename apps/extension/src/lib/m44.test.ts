import { describe, expect, it } from "vitest";
import { dedupLinks, detectPaginationLinks, groupIntoPackages } from "./linkgrabber";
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

  it("blocks sending streams marked drm_unsupported", () => {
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
      kind: "hls",
      isLive: false,
      drmStatus: "drm_unsupported",
      drmSystems: ["Widevine"],
      variants: [],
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
