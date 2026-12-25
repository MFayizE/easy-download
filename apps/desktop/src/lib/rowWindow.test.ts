import { describe, expect, it } from "vitest";
import { rowWindow, scrollTopFor, type ListView } from "./rowWindow";

/** Ten rows of 40 px fit below the header. */
const view = (scrollTop: number): ListView => ({
  scrollTop,
  viewportPx: 430,
  headerPx: 30,
  rowPx: 40,
});

describe("rowWindow", () => {
  it("has the visible rows and ten more on each side", () => {
    expect(rowWindow(view(0), 50_000)).toEqual({ start: 0, end: 21 });
    expect(rowWindow(view(40_000), 50_000)).toEqual({ start: 990, end: 1_021 });
    expect(rowWindow(view(50_000 * 40 - 400), 50_000)).toEqual({ start: 49_979, end: 50_000 });
  });

  it("contains every visible row at every place, and never more than 40", () => {
    for (let scrollTop = 0; scrollTop <= 1_600; scrollTop += 7) {
      const { start, end } = rowWindow(view(scrollTop), 50);
      expect(start).toBeLessThanOrEqual(Math.floor(scrollTop / 40));
      expect(end).toBeGreaterThanOrEqual(Math.min(50, Math.ceil((scrollTop + 400) / 40)));
      expect(end - start).toBeLessThanOrEqual(40);
    }
  });

  it("shows the end of a list that got shorter", () => {
    expect(rowWindow(view(40_000), 30)).toEqual({ start: 9, end: 30 });
    expect(rowWindow(view(40_000), 3)).toEqual({ start: 0, end: 3 });
    expect(rowWindow(view(0), 0)).toEqual({ start: 0, end: 0 });
  });
});

describe("scrollTopFor", () => {
  it("does not move for a row that is in view", () => {
    expect(scrollTopFor(5, view(200))).toBe(200);
    expect(scrollTopFor(14, view(200))).toBe(200);
  });

  it("moves only as far as needed", () => {
    expect(scrollTopFor(4, view(200))).toBe(160);
    expect(scrollTopFor(15, view(200))).toBe(240);
  });

  it("keeps the row above what covers the end of the list", () => {
    expect(scrollTopFor(14, view(200), 100)).toBe(300);
  });
});
