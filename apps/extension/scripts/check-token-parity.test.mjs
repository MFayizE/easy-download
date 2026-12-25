import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { checkParity, loadCss, parseTokens, SHARED_FILES } from "./check-token-parity.mjs";

const real = loadCss(".");
const failsWith = (extensionCss, needle, desktopCss = real.desktopCss) => {
  const errors = checkParity(extensionCss, desktopCss);
  expect(errors.length, `expected failure containing "${needle}"`).toBeGreaterThan(0);
  expect(errors.join("\n")).toContain(needle);
};

describe("token parity", () => {
  it("passes on the real files", () => {
    expect(checkParity(real.extensionCss, real.desktopCss)).toEqual([]);
  });

  it("the icons, the brand mark and the controls equal those of the desktop app", () => {
    for (const file of SHARED_FILES) {
      const [own, desktop] = [file, `../desktop/${file}`].map((f) => readFileSync(f, "utf8").replace(/\r\n/g, "\n"));
      expect(own === desktop, file).toBe(true);
    }
  });

  it("the only font file of the extension is the one of the brand, and it is its own copy", () => {
    expect(real.extensionCss.match(/url\([^)]*\)/g)).toEqual(['url("../assets/fonts/Manrope-Variable.woff2")']);
    const [own, desktop] = [".", "../desktop"].map((app) => readFileSync(`${app}/src/assets/fonts/Manrope-Variable.woff2`));
    expect(own.equals(desktop)).toBe(true);
  });

  it("the shared controls use only tokens that the extension has", () => {
    const own = [...parseTokens(real.extensionCss).keys()].join("\n");
    for (const [, name] of readFileSync("src/styles/controls.css", "utf8").matchAll(/var\((--[a-z0-9-]+)/g)) {
      expect(own, name).toContain(`| ${name}`);
    }
  });

  it("parses nested at-rules, selector lists and multi-line values", () => {
    const css = `
      /* c */ :root { --a: 1px;
        --font: system-ui,
          "Segoe UI"; }
      @media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) { --a: 2px; } }
      *,
      *::before { transition-duration: 0ms !important; }`;
    const m = parseTokens(css);
    expect(m.get(":root | --a")).toEqual(["1px"]);
    expect(m.get(':root | --font')).toEqual(['system-ui, "Segoe UI"']);
    expect(m.get('@media (prefers-color-scheme: dark) > :root:not([data-theme="light"]) | --a')).toEqual(["2px"]);
    expect(m.get("*, *::before | transition-duration")).toEqual(["0ms !important"]);
  });

  it("is insensitive to whitespace and comments", () => {
    const a = ":root{--x:#fff;}";
    const b = "/* hi */\n:root {\n  --x:   #fff ;\n}\n";
    expect(checkParity(a, b)).toEqual([]);
  });

  it("rejects a changed value", () => failsWith(real.extensionCss.replace("--accent: #1f5fd1;", "--accent: #ff0000;"), "value differs from desktop"));
  it("rejects a changed dark-theme value", () =>
    failsWith(real.extensionCss.replace("--bg-surface: #111b2e;", "--bg-surface: #000000;"), "value differs from desktop"));
  it("rejects a token that is not in desktop", () =>
    failsWith(real.extensionCss.replace(":root {", ":root {\n  --ext-only: 1px;"), "not present in desktop tokens.css"));
  it("rejects a renamed token", () => failsWith(real.extensionCss.replace("--bg-app:", "--background-app:"), "not present in desktop"));
  it("rejects the same value under a different context", () =>
    failsWith(":root[data-theme=\"light\"] { --accent: #1f5fd1; }", "not present in desktop tokens.css"));
  it("rejects duplicated declarations", () =>
    failsWith(":root { --accent: #1f5fd1; --accent: #1f5fd1; }", "duplicate declaration"));
  it("rejects an empty extension file", () => failsWith("/* nothing */", "no declarations"));
  it("accepts a strict subset", () => expect(checkParity(":root { --accent: #1f5fd1; }", real.desktopCss)).toEqual([]));
});
