import { describe, expect, it } from "vitest";
import {
  isAddable,
  isCurlCommand,
  isOneSite,
  isVideoList,
  pageKind,
  readInput,
  splitHosts,
} from "./smartAdd";
import { expandWildcardUrl, MAX_BATCH_EXPANSION } from "./wildcards";

const kinds = (text: string) => readInput(text).map((l) => (l.problem ? "refused" : l.kind));

describe("smart add input (M8.2)", () => {
  it.each([
    ["https://example.com/file.zip", "link"],
    ["HTTP://example.com/a", "link"],
    ["sftp://host/a.bin", "link"],
    ["ftps://host/a.bin", "link"],
    ["s3://bucket/key", "link"],
    ["hf://org/model/file", "link"],
    ["gh://owner/repo/asset", "link"],
    ["https://example.com/live/index.m3u8?token=1", "stream"],
    ["https://example.com/manifest.MPD", "stream"],
    ["https://example.com/?f=a.m3u8", "link"],
    ["magnet:?xt=urn:btih:0123", "magnet"],
    ["javascript:alert(1)", "refused"],
    ["file:///etc/passwd", "refused"],
    ["data:text/plain,x", "refused"],
    ["example.com/file", "refused"],
    ["https://", "refused"],
  ])("%s is %s", (text, kind) => {
    expect(kinds(text)).toEqual([kind]);
  });

  it("reads one entry per line, without empty and repeated ones", () => {
    expect(kinds("https://a.test/1\r\n\n  https://a.test/2  \nnope\nhttps://a.test/1")).toEqual([
      "link",
      "link",
      "refused",
    ]);
  });

  it("says why a line is refused", () => {
    expect(readInput("javascript:1")[0]?.problem).toContain("javascript:");
    expect(readInput("file:///a.torrent")[0]?.problem).toContain("use the button");
  });

  it("sends headers to one server only", () => {
    expect(isOneSite(readInput("https://a.test/1\nhttps://a.test/2"))).toBe(true);
    expect(isOneSite(readInput("https://a.test/1\nhttps://b.test/2"))).toBe(false);
    expect(isOneSite(readInput("https://a.test/1\nmagnet:?xt=1"))).toBe(false);
    expect(isOneSite(readInput("sftp://a.test/1"))).toBe(false);
    expect(isOneSite([])).toBe(false);
  });

  it("knows a curl command, and what the clipboard may hold", () => {
    expect(isCurlCommand("  curl 'https://a.test'")).toBe(true);
    expect(isCurlCommand("curly")).toBe(false);
    expect(isAddable("magnet:?xt=1")).toBe(true);
    expect(isAddable("hello world")).toBe(false);
    expect(isAddable("")).toBe(false);
  });

  it("knows pages, those with a video, and lists of videos", () => {
    const kind = (text: string) => pageKind(readInput(text)[0]!);
    for (const text of ["https://www.youtube.com/watch?v=a.mp4", "https://youtu.be/abc", "https://x.com/a/status/1"]) {
      expect(kind(text), text).toBe("video");
    }
    for (const text of ["https://notyoutube.com/watch", "https://a.example/film.html", "https://a.example/v1.2/film"]) {
      expect(kind(text), text).toBe("page");
    }
    for (const text of ["https://a.example/film.mp4", "https://a.example/a.tar.gz?x=1", "https://a.example/m.m3u8", "sftp://a.example/film", "magnet:?xt=1", "nothing"]) {
      expect(kind(text), text).toBeNull();
    }
    expect(isVideoList("https://www.youtube.com/watch?v=a&list=b")).toBe(true);
    expect(isVideoList("https://www.youtube.com/watch?v=playlist")).toBe(false);
  });

  it("splits host names", () => {
    expect(splitHosts(" a.test, b.test\nc.test ;")).toEqual(["a.test", "b.test", "c.test"]);
  });

  it("expands numeric, stepped, and alphabetic link patterns while respecting safety caps and IPv6", () => {
    expect(expandWildcardUrl("https://cdn.example.com/ep[01-03].mp4")).toEqual({
      urls: [
        "https://cdn.example.com/ep01.mp4",
        "https://cdn.example.com/ep02.mp4",
        "https://cdn.example.com/ep03.mp4",
      ],
    });
    expect(expandWildcardUrl("https://cdn.example.com/img_[1-5:2]_[a-b].jpg")).toEqual({
      urls: [
        "https://cdn.example.com/img_1_a.jpg",
        "https://cdn.example.com/img_1_b.jpg",
        "https://cdn.example.com/img_3_a.jpg",
        "https://cdn.example.com/img_3_b.jpg",
        "https://cdn.example.com/img_5_a.jpg",
        "https://cdn.example.com/img_5_b.jpg",
      ],
    });
    // IPv6 host brackets are never treated as wildcards.
    expect(expandWildcardUrl("http://[::1]:8080/file.bin")).toEqual({
      urls: ["http://[::1]:8080/file.bin"],
    });
    // Exceeding MAX_BATCH_EXPANSION fails safely with a clear message.
    const huge = expandWildcardUrl(`https://cdn.example.com/f[1-${MAX_BATCH_EXPANSION + 10}].bin`);
    expect(huge.urls).toEqual([]);
    expect(huge.problem).toContain(String(MAX_BATCH_EXPANSION));
    // Integrates cleanly with readInput.
    expect(readInput("https://cdn.example.com/part[01-04].zip")).toHaveLength(4);
  });
});
