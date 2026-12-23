import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it } from "vitest";
import BrandMark from "./BrandMark.svelte";
import Icon from "./Icon.svelte";
import { ICONS } from "./icons";

afterEach(cleanup);

describe("icon set", () => {
  const paths = Object.entries(ICONS);

  it("holds path data only: no colour, no markup", () => {
    for (const [name, d] of paths) expect(d, name).toMatch(/^M[MLHVCSQTAZmlhvcsqtaz0-9 .-]+$/);
  });

  it("draws no icon twice", () => {
    expect(new Set(paths.map(([, d]) => d)).size).toBe(paths.length);
  });

  it("is 20 px with a 1.75 stroke by default and 16 px with a heavier one", () => {
    const { container } = render(Icon, { name: "copy" });
    const svg = container.querySelector("svg")!;
    expect([svg.getAttribute("width"), svg.getAttribute("stroke-width"), svg.getAttribute("stroke")]).toEqual(["20", "1.75", "currentColor"]);
    cleanup();
    const small = render(Icon, { name: "copy", size: 16 }).container.querySelector("svg")!;
    expect([small.getAttribute("width"), small.getAttribute("stroke-width")]).toEqual(["16", "2.25"]);
  });
});

describe("brand mark", () => {
  it("is announced once with the wordmark, and is decoration without it", () => {
    render(BrandMark, { wordmark: true });
    expect(screen.getByRole("img", { name: "Downdeck" })).toBeTruthy();
    cleanup();
    const { container } = render(BrandMark);
    expect(screen.queryByRole("img")).toBeNull();
    expect(container.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
  });

  it("contains outlines, not live text, and no fixed colour", () => {
    const { container } = render(BrandMark, { wordmark: true });
    expect(container.querySelector("text")).toBeNull();
    expect(container.innerHTML).not.toMatch(/#[0-9a-f]{6}/i);
    expect(container.querySelectorAll(".symbol path")).toHaveLength(3);
    expect(container.querySelectorAll(".symbol rect")).toHaveLength(1);
  });
});
