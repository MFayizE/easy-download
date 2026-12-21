import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const TOKENS_PATH = resolve(process.cwd(), "src/styles/tokens.css");

function parseHex(hex) {
  const clean = hex.trim().replace(/^#/, "");
  const r = parseInt(clean.slice(0, 2), 16) / 255;
  const g = parseInt(clean.slice(2, 4), 16) / 255;
  const b = parseInt(clean.slice(4, 6), 16) / 255;
  return [r, g, b];
}

function luminance(hex) {
  const [r, g, b] = parseHex(hex).map((c) =>
    c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4),
  );
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(fg, bg) {
  const l1 = luminance(fg);
  const l2 = luminance(bg);
  const [hi, lo] = l1 >= l2 ? [l1, l2] : [l2, l1];
  return (hi + 0.05) / (lo + 0.05);
}

function extractVars(block) {
  const out = {};
  for (const m of block.matchAll(/(--[a-z0-9-]+)\s*:\s*(#[0-9a-fA-F]{6})\s*;/g)) {
    out[m[1]] = m[2];
  }
  return out;
}

describe("Design tokens WCAG AA contrast & forbidden CSS rules", () => {
  const tokensCss = readFileSync(TOKENS_PATH, "utf8");
  const lightBlock = /:root\s*\{([\s\S]*?)\}/.exec(tokensCss)?.[1] ?? "";
  const darkBlock = /:root\[data-theme="dark"\]\s*\{([\s\S]*?)\}/.exec(tokensCss)?.[1] ?? "";
  const light = extractVars(lightBlock);
  const dark = extractVars(darkBlock);

  const textPairs = [
    ["--text-primary", "--bg-surface"],
    ["--text-primary", "--bg-app"],
    ["--text-primary", "--bg-selected"],
    ["--text-secondary", "--bg-surface"],
    ["--text-muted", "--bg-surface"],
    ["--text-muted", "--bg-selected"],
    ["--on-accent", "--accent"],
    ["--on-danger", "--status-danger"],
    ["--accent", "--bg-surface"],
    ["--status-success", "--bg-surface"],
    ["--status-warning", "--bg-surface"],
    ["--status-danger", "--bg-surface"],
    ["--status-info", "--bg-surface"],
  ];

  const graphicPairs = [
    ["--line-strong", "--bg-surface"],
    ["--focus-ring", "--bg-app"],
  ];

  it("satisfies >= 4.5:1 text contrast and >= 3.0:1 UI graphic contrast in light & dark modes", () => {
    for (const [mode, vars] of [
      ["light", light],
      ["dark", dark],
    ]) {
      for (const [fg, bg] of textPairs) {
        expect(vars[fg], `${mode} missing ${fg}`).toBeDefined();
        expect(vars[bg], `${mode} missing ${bg}`).toBeDefined();
        const ratio = contrastRatio(vars[fg], vars[bg]);
        expect(ratio, `${mode} ${fg} on ${bg} = ${ratio.toFixed(2)}`).toBeGreaterThanOrEqual(4.5);
      }
      for (const [fg, bg] of graphicPairs) {
        expect(vars[fg], `${mode} missing ${fg}`).toBeDefined();
        expect(vars[bg], `${mode} missing ${bg}`).toBeDefined();
        const ratio = contrastRatio(vars[fg], vars[bg]);
        expect(ratio, `${mode} ${fg} on ${bg} = ${ratio.toFixed(2)}`).toBeGreaterThanOrEqual(3.0);
      }
    }
  });

  it("bans backdrop-filter, blur(), gradients, and remote URLs in tokens.css", () => {
    const stripped = tokensCss.replace(/\/\*[\s\S]*?\*\//g, "");
    const banned = [
      /backdrop-filter/i,
      /\bblur\s*\(/i,
      /linear-gradient/i,
      /radial-gradient/i,
      /url\(\s*['"]?https?:/i,
    ];
    for (const rx of banned) {
      expect(stripped, `tokens.css matched ${rx}`).not.toMatch(rx);
    }
  });
});
