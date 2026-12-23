import { describe, expect, it } from "vitest";
import { fileIcon } from "./fileKind";

const icon = (filename: string, category = "Other", url = "https://example.com/x") =>
  fileIcon({ filename, category, url });

describe("file icons (M8.2)", () => {
  it.each([
    ["a.MKV", "video"],
    ["a.flac", "audio"],
    ["a.webp", "image"],
    ["a.tar.zst", "archive"],
    ["a.pdf", "document"],
    ["a.iso", "program"],
    ["README", "file"],
  ])("%s is %s", (name, expected) => expect(icon(name)).toBe(expected));

  it("uses the category for an unknown name, and knows a torrent", () => {
    expect(icon("clip", "Videos")).toBe("video");
    expect(icon("a.mkv", "torrent")).toBe("torrent");
    expect(icon("a.mkv", "Videos", "https://torrent.local/00ff")).toBe("torrent");
  });
});
