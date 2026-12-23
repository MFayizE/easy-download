import { describe, expect, it } from "vitest";

const sources = import.meta.glob<string>("../**/*.{svelte,css}", {
  query: "?raw",
  import: "default",
  eager: true,
});
const files = Object.entries(sources).map(([name, text]) => ({ name, text }));

describe("styles (M8.2)", () => {
  it("finds the token file", () => {
    expect(sources["../styles/tokens.css"]).toContain("--accent");
  });

  it("uses only custom properties that exist", () => {
    // An unknown one silently removes the whole declaration.
    const defined = new Set(
      files.flatMap(({ text }) => [...text.matchAll(/(--[\w-]+)\s*[:=]/g)].map((m) => m[1])),
    );
    const unknown = files.flatMap(({ name, text }) =>
      [...text.matchAll(/var\((--[\w-]+)/g)].flatMap((m) =>
        defined.has(m[1]) ? [] : [`${name}: ${m[1]}`],
      ),
    );
    expect(unknown).toEqual([]);
  });

  it("has no gradients, no blur and no backdrop filter", () => {
    const banned = /gradient\s*\(|\bblur\s*\(|backdrop-filter\s*:/;
    expect(files.filter(({ text }) => banned.test(text)).map((f) => f.name)).toEqual([]);
  });
});
