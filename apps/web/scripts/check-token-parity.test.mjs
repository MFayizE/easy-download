import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { compareFolders, compareTokens, SHARED_FILES } from "./check-token-parity.mjs";

describe("token parity", () => {
  it("the real web tokens equal the desktop tokens", () => {
    const web = readFileSync(resolve(process.cwd(), "src/styles/tokens.css"), "utf8");
    const desktop = readFileSync(resolve(process.cwd(), "../desktop/src/styles/tokens.css"), "utf8");
    expect(compareTokens(web, desktop)).toBeNull();
  });
  it("the shared controls, dialogs and texts equal those of the desktop app", () => {
    expect(SHARED_FILES).toContain("src/lib/focusTrap.ts");
    for (const file of SHARED_FILES) {
      const [web, desktop] = [file, `../desktop/${file}`].map((f) => readFileSync(resolve(process.cwd(), f), "utf8"));
      expect(compareTokens(web, desktop), file).toBeNull();
    }
  });
  it("ignores line endings but flags any value drift or missing line", () => {
    expect(compareTokens("a\r\nb", "a\nb")).toBeNull();
    expect(compareTokens("--accent: #111;", "--accent: #222;")).toMatch(/line 1/);
    expect(compareTokens("a\nb", "a")).toMatch(/line 2/);
  });
  it("flags a changed, missing or extra shared file, but not a test", () => {
    const f = (s) => Buffer.from(s);
    expect(compareFolders({ "icons.ts": f("a\r\n") }, { "icons.ts": f("a\n"), "brand.test.ts": f("t") })).toEqual([]);
    expect(compareFolders({ "icons.ts": f("a") }, { "icons.ts": f("b") })).toEqual(["icons.ts differs"]);
    expect(compareFolders({ "x.woff2": f("a\r\n") }, { "x.woff2": f("a\n") })).toEqual(["x.woff2 differs"]);
    expect(compareFolders({}, { "icons.ts": f("b") })).toEqual(["icons.ts exists in one app only"]);
  });
});
