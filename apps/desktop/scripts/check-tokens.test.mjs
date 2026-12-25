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
  const systemDarkBlock =
    /@media \(prefers-color-scheme: dark\)\s*\{\s*:root:not\(\[data-theme="light"\]\)\s*\{([\s\S]*?)\}/.exec(tokensCss)?.[1] ?? "";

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
    ...["--status-success", "--status-warning", "--status-danger", "--status-info"].flatMap((status) => [
      [status, "--bg-hover"],
      [status, "--bg-selected"],
    ]),
    ["--on-accent", "--accent-hover"],
    ["--deck-text", "--deck-bg"],
    ["--deck-muted", "--deck-bg"],
    ["--deck-muted", "--deck-hover"],
    ["--deck-warning", "--deck-bg"],
    ["--deck-success", "--deck-bg"],
  ];

  const graphicPairs = [
    ["--line-control", "--bg-surface"],
    ["--line-strong", "--bg-surface"],
    ["--deck-accent", "--deck-bg"],
    ["--focus-ring", "--bg-app"],
  ];

  // One test for each pair and theme: text needs 4.5:1, lines and focus rings need 3:1.
  const checks = [
    ["light", light],
    ["dark", dark],
  ].flatMap(([mode, vars]) => [
    ...textPairs.map(([fg, bg]) => ({ mode, vars, fg, bg, min: 4.5 })),
    ...graphicPairs.map(([fg, bg]) => ({ mode, vars, fg, bg, min: 3 })),
  ]);

  it("covers 31 different pairs in 2 themes", () => {
    expect(new Set(checks.map((c) => `${c.mode} ${c.fg} ${c.bg}`)).size).toBe(62);
  });

  it.each(checks)("$mode: $fg on $bg is at least $min:1", ({ vars, fg, bg, min }) => {
    expect(vars[fg], `missing ${fg}`).toBeDefined();
    expect(vars[bg], `missing ${bg}`).toBeDefined();
    expect(contrastRatio(vars[fg], vars[bg])).toBeGreaterThanOrEqual(min);
  });

  it("has the same declarations in both dark blocks", () => {
    const declarations = (block) =>
      block
        .split(";")
        .map((d) => d.replace(/\s+/g, " ").trim())
        .filter(Boolean);
    expect(declarations(darkBlock).length).toBeGreaterThan(20);
    expect(declarations(systemDarkBlock)).toEqual(declarations(darkBlock));
  });

  it("declares one bundled font, whose text is visible while it loads", () => {
    const faces = tokensCss.match(/@font-face\s*{[^}]*}/g) ?? [];
    expect(faces).toHaveLength(1);
    expect(faces[0]).toMatch(/font-display:\s*swap;/);
    expect(faces[0]).toMatch(/url\("\.\.\/assets\/fonts\/[^":]+\.woff2"\)/);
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
