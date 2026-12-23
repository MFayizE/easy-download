import { describe, expect, it } from "vitest";
import { checkFontAndNotices, FONT_LIMIT, NOTICES } from "./check-bundle-size.mjs";

const good = () => [...NOTICES.map((path) => ({ path, size: 1000 })), { path: "assets/Manrope.woff2", size: FONT_LIMIT }];

describe("font and notices", () => {
  it("accepts one font at the limit with both notices", () => expect(checkFontAndNotices(good())).toEqual([]));
  it("rejects a larger font", () => {
    const files = good();
    files[2].size += 1;
    expect(checkFontAndNotices(files).join()).toContain("over 40000 B");
  });
  it("rejects a second font, another format, and no font", () => {
    expect(checkFontAndNotices([...good(), { path: "assets/b.woff2", size: 1 }]).join()).toContain("found 2");
    expect(checkFontAndNotices([...good().slice(0, 2), { path: "a.ttf", size: 1 }])).toHaveLength(1);
    expect(checkFontAndNotices(good().slice(0, 2)).join()).toContain("found 0");
  });
  it("rejects a missing or empty notice", () => {
    expect(checkFontAndNotices(good().slice(1))).toEqual(["licenses/Manrope-OFL.txt is missing"]);
    const files = good();
    files[1].size = 0;
    expect(checkFontAndNotices(files)).toEqual(["licenses/Feather-MIT.txt is missing"]);
  });
});
