import { describe, expect, it } from "vitest";
import { backoffSchedule } from "./events";
import { explainLoginError } from "./explain";
import { parseUrls } from "./parseUrls";
import { ApiError } from "./api";

describe("reconnect backoff", () => {
  it("doubles from 1s and caps at 30s", () => {
    expect(backoffSchedule(8)).toEqual([1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]);
  });
});

describe("login error guidance", () => {
  it("explains each failure without echoing anything secret", () => {
    expect(explainLoginError(new ApiError(429, "UNAUTHORIZED", "x", 60))).toContain("about 60 seconds");
    expect(explainLoginError(new ApiError(429, "UNAUTHORIZED", "x"))).toContain("Too many failed attempts");
    expect(explainLoginError(new ApiError(403, "UNAUTHORIZED", "cookie_login_disabled"))).toContain("listening without TLS");
    expect(explainLoginError(new ApiError(403, "UNAUTHORIZED", "origin mismatch"))).toContain("public origin");
    expect(explainLoginError(new ApiError(401, "UNAUTHORIZED", "authentication required"))).toContain("not accepted");
    expect(explainLoginError(new ApiError(503, "CONFLICT", "busy"))).toContain("busy");
    expect(explainLoginError(new ApiError(0, "NETWORK", "n"))).toContain("Cannot reach");
    expect(explainLoginError(new Error("ezdl_aaaaaaaa_secret"))).toBe("Sign-in failed.");
  });
});

describe("parseUrls", () => {
  it("keeps one trimmed URL per non-empty line", () => {
    expect(parseUrls(" https://a/x \r\n\n  magnet:?xt=urn:btih:abc\n")).toEqual(["https://a/x", "magnet:?xt=urn:btih:abc"]);
    expect(parseUrls("   \n")).toEqual([]);
  });
});
