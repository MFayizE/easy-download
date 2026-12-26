import { describe, expect, it } from "vitest";
import { describeRecovery } from "./errorRecovery";
import type { DownloadRow } from "./types";

const title = (row: Partial<DownloadRow>) =>
  describeRecovery({
    state: "Failed",
    errorCode: null,
    errorMessage: null,
    filePresence: "NotFinalized",
    ...row,
  })?.title;

describe("what to do about a download that needs the user", () => {
  it("goes by the code of the daemon first", () => {
    // As dm-protocol writes them.
    const full = { errorCode: "INSUFFICIENT_DISK_SPACE", errorMessage: "connection to disk" };
    expect(title(full)).toBe("The disk is full");
    expect(title({ errorCode: "LOCAL_FILE_CORRUPTED" })).toMatch(/checksum/);
    expect(title({ errorCode: "VPN_KILL_SWITCH_TRIGGERED" })).toMatch(/network/);
    const login = "https://files.example asks for a name and a password";
    expect(title({ errorCode: "UNAUTHORIZED", errorMessage: login })).toMatch(/a password/);
  });

  it("reads the answer of the server when there is no telling code", () => {
    expect(title({ errorMessage: "HTTP 403 Forbidden" })).toMatch(/does not give out/);
    expect(title({ errorMessage: "HTTP 429 Too Many Requests" })).toBe("The server is busy");
    expect(title({ errorMessage: "TLS handshake failed" })).toMatch(/could not be reached/);
    // Not every number is a status code.
    expect(title({ errorMessage: "stopped at byte 14032" })).toBe("The download stopped");
  });

  it("explains a missing file and an old link, and nothing else", () => {
    expect(title({ state: "Completed", filePresence: "Missing" })).toMatch(/moved or deleted/);
    expect(title({ state: "AwaitingRefresh" })).toBe("The link has expired");
    expect(title({ state: "Running" })).toBeUndefined();
    expect(title({ state: "Completed", filePresence: "Present" })).toBeUndefined();
  });
});
