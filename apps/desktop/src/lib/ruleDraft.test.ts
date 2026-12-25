import { describe, expect, it } from "vitest";
import { conditionsOf, draftOf, emptyDraft, ruleOf } from "./ruleDraft";

describe("routing rule form", () => {
  it("keeps every field of a rule that is only opened and saved again", () => {
    const rule = ruleOf(
      {
        ...emptyDraft(),
        id: "r1",
        name: "Films",
        domain: "*.example.com",
        extension: "mkv",
        mime: "video/*",
        urlRegex: "/films/",
        minMb: 1.5,
        maxMb: 4000,
        folder: "D:/Films",
        category: "Video",
        priorityMode: "Sequential",
        enabled: false,
      },
      30,
    );
    expect(rule).toMatchObject({ minSizeBytes: 1_500_000, maxSizeBytes: 4_000_000_000, priority: 30 });
    expect(ruleOf(draftOf(rule), 30)).toEqual(rule);
  });

  it("asks for nothing where a field is empty, and reads an extension with a dot", () => {
    const rule = ruleOf({ ...emptyDraft(), name: " a ", extension: "*.iso", folder: "D:/" }, 1);
    expect(rule).toMatchObject({
      name: "a",
      matchExtGlob: "iso",
      matchDomainGlob: null,
      minSizeBytes: null,
      maxSizeBytes: null,
      filenameTemplate: "{name}.{ext}",
    });
  });

  it("says in words what a rule applies to", () => {
    expect(conditionsOf(ruleOf(emptyDraft(), 1))).toBe("Every download");
    const draft = { ...emptyDraft(), extension: "iso", domain: "*.ubuntu.com", minMb: 5 };
    expect(conditionsOf(ruleOf(draft, 1))).toBe(".iso files, from *.ubuntu.com, from 5 MB");
  });
});
