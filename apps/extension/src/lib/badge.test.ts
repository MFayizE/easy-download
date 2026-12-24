import { describe, expect, it } from "vitest";
import { badgeTitle, computeBadge, type BadgeInput, type BadgeMark } from "./badge";
import type { ConnectionState } from "./types";

const CONNECTIONS: ConnectionState[] = [
  "unknown",
  "connected",
  "daemon_offline",
  "host_missing",
  "update_required",
];
const MARKS: BadgeMark[] = [null, "ok", "error"];

function* everyInput(): Generator<BadgeInput> {
  for (const mark of MARKS)
    for (const connection of CONNECTIONS)
      for (const captureEnabled of [true, false])
        for (const streamCount of [0, 3])
          for (const awaitingRefresh of [0, 7])
            yield { mark, connection, captureEnabled, streamCount, awaitingRefresh };
}

describe("badge precedence (M7.2)", () => {
  it("is `!` > `✓` > stream count > `OFF` > awaiting refresh > empty for every input", () => {
    let seen = 0;
    for (const input of everyInput()) {
      const broken =
        input.mark === "error" ||
        ["daemon_offline", "host_missing", "update_required"].includes(input.connection);
      // Highest first; the first that applies is shown.
      const ladder: Array<[boolean, string]> = [
        [broken, "!"],
        [input.mark === "ok", "✓"],
        [input.streamCount > 0, "3"],
        [!input.captureEnabled, "OFF"],
        [input.awaitingRefresh > 0, "7"],
        [true, ""],
      ];
      const expected = ladder.find(([applies]) => applies)?.[1];
      expect(computeBadge(input).text, JSON.stringify(input)).toBe(expected);
      seen += 1;
    }
    expect(seen).toBe(120);
  });

  it("colors every mark differently and leaves the color alone when empty", () => {
    const base: BadgeInput = {
      mark: null,
      connection: "connected",
      captureEnabled: true,
      streamCount: 0,
      awaitingRefresh: 0,
    };
    const colors = [
      computeBadge({ ...base, mark: "error" }),
      computeBadge({ ...base, mark: "ok" }),
      computeBadge({ ...base, streamCount: 1 }),
      computeBadge({ ...base, captureEnabled: false }),
      computeBadge({ ...base, awaitingRefresh: 1 }),
    ].map((v) => v.color);
    expect(new Set(colors).size).toBe(5);
    expect(computeBadge(base)).toEqual({ text: "" });
  });
});

describe("the words for the badge", () => {
  it("say something whenever the badge shows something", () => {
    for (const input of everyInput()) {
      const { text } = computeBadge(input);
      expect(badgeTitle(input) === "Downdeck", JSON.stringify(input)).toBe(text === "");
    }
  });

  it("tell a missing connection from a failed download", () => {
    const input = { captureEnabled: true, streamCount: 0, awaitingRefresh: 0 };
    expect(badgeTitle({ ...input, mark: "error", connection: "host_missing" })).toMatch(/connect this browser/);
    expect(badgeTitle({ ...input, mark: "error", connection: "connected" })).toMatch(/did not go to Downdeck/);
  });
});
