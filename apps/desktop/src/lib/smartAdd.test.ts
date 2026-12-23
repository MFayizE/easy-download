import { describe, expect, it } from "vitest";
import { isAddable, isCurlCommand, isOneSite, readInput, splitHosts } from "./smartAdd";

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

  it("splits host names", () => {
    expect(splitHosts(" a.test, b.test\nc.test ;")).toEqual(["a.test", "b.test", "c.test"]);
  });
});
