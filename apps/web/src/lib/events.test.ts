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
    expect(explainLoginError(new Error("ddk_aaaaaaaa_secret"))).toBe("Sign-in failed.");
  });
});

describe("parseUrls", () => {
  it("keeps one trimmed URL per non-empty line", () => {
    const text = " https://a/x \r\n\n  magnet:?xt=urn:btih:abc\nhttps://a/x";
    expect(parseUrls(text)).toEqual({ urls: ["https://a/x", "magnet:?xt=urn:btih:abc"], problem: null });
    expect(parseUrls("   \n")).toEqual({ urls: [], problem: null });
  });

  it("writes out a pattern, and says what it cannot use", () => {
    expect(parseUrls("https://a.test/p[08-10].zip").urls).toEqual(["08", "09", "10"].map((n) => `https://a.test/p${n}.zip`));
    expect(parseUrls("https://a.test/[1-9999]").problem).toContain("more than 500 links");
    const mixed = parseUrls("hello\nhttps://a.test/1");
    expect(mixed.urls).toEqual(["https://a.test/1"]);
    expect(mixed.problem).toContain("“hello” is not a link");
  });
});
