import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { compareTokens } from "./check-token-parity.mjs";

describe("token parity", () => {
  it("the real web tokens equal the desktop tokens", () => {
    const web = readFileSync(resolve(process.cwd(), "src/styles/tokens.css"), "utf8");
    const desktop = readFileSync(resolve(process.cwd(), "../desktop/src/styles/tokens.css"), "utf8");
    expect(compareTokens(web, desktop)).toBeNull();
  });
  it("ignores line endings but flags any value drift or missing line", () => {
    expect(compareTokens("a\r\nb", "a\nb")).toBeNull();
    expect(compareTokens("--accent: #111;", "--accent: #222;")).toMatch(/line 1/);
    expect(compareTokens("a\nb", "a")).toMatch(/line 2/);
  });
});
