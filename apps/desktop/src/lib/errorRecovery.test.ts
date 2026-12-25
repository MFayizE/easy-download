import { describe, expect, it } from "vitest";
import { describeRecovery } from "./errorRecovery";

describe("plain-English error recovery (Phase 10)", () => {
  it("explains expired links, disk full, rate limits, and missing files clearly", () => {
    expect(
      describeRecovery({ state: "AwaitingRefresh", errorCode: null, errorMessage: null, filePresence: "NotFinalized" }),
    ).toMatchObject({ title: "Download link expired", actionKind: "refresh" });

    expect(
      describeRecovery({ state: "Completed", errorCode: null, errorMessage: null, filePresence: "Missing" }),
    ).toMatchObject({ title: "File was moved or deleted", actionKind: "relink" });

    expect(
      describeRecovery({ state: "Failed", errorCode: "InsufficientDiskSpace", errorMessage: "ENOSPC", filePresence: "NotFinalized" }),
    ).toMatchObject({ title: "Not enough free disk space", actionKind: "settings" });

    expect(
      describeRecovery({ state: "Failed", errorCode: null, errorMessage: "HTTP 429 Too Many Requests", filePresence: "NotFinalized" }),
    ).toMatchObject({ title: "Server asked us to slow down", actionKind: "resume" });

    expect(
      describeRecovery({ state: "Running", errorCode: null, errorMessage: null, filePresence: "NotFinalized" }),
    ).toBeNull();
  });
});
