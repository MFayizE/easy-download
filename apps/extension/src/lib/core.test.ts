import { describe, expect, it, vi } from "vitest";
import { classify, effectiveUrl, extractExtension, parseHttpUrl } from "./classify";
import { readConsentedHeaders, resolveStoreId } from "./credentials";
import { formatAge, formatBytes, formatSpeed } from "./format";
import { executeHandoff, type HandoffDeps } from "./handoff";
import {
  emptyMethodCache,
  getEvidence,
  METHOD_CACHE_MAX_ENTRIES,
  METHOD_CACHE_TTL_MS,
  recordBeforeRedirect,
  recordBeforeRequest,
} from "./methodCache";
import { computeBackoffMs, NativeClientError, NativePortClient, type NativePortLike, type NativeReply } from "./nativePort";
import {
  defaultSettings,
  hostMatchesRules,
  isOneShotBypassActive,
  isVideoButtonMuted,
  MAX_MUTED_VIDEO_HOSTS,
  normalizeHost,
  sanitizeSettings,
  setVideoButtonMuted,
} from "./settings";
import type { DownloadLike, MethodCacheState } from "./types";

function makeGetCache(url: string, nowMs = 1_000, tabId = 7) {
  return recordBeforeRequest(emptyMethodCache(), { url, method: "GET", tabId, requestId: "r1" }, nowMs);
}

function makeItem(overrides: Partial<DownloadLike> = {}): DownloadLike {
  return {
    id: 42,
    url: "https://cdn.example.com/archive.zip",
    finalUrl: "https://cdn.example.com/archive.zip",
    state: "in_progress",
    incognito: false,
    totalBytes: 5 * 1024 * 1024,
    mime: "application/zip",
    canResume: false,
    ...overrides,
  };
}

describe("effectiveUrl & parsing", () => {
  it("falls back to url when finalUrl is empty string or missing (Firefox)", () => {
    expect(effectiveUrl({ url: "https://a.example/x.zip", finalUrl: "" })).toBe("https://a.example/x.zip");
    expect(effectiveUrl({ url: "https://a.example/x.zip" })).toBe("https://a.example/x.zip");
    expect(effectiveUrl({ url: "https://a.example/old", finalUrl: "https://b.example/new.zip" })).toBe(
      "https://b.example/new.zip",
    );
  });

  it("rejects non-http schemes, whitespace, control bytes, and oversize URLs", () => {
    expect(parseHttpUrl("https://cdn.example.com/f.bin")).not.toBeNull();
    expect(parseHttpUrl("blob:https://cdn.example.com/123")).toBeNull();
    expect(parseHttpUrl("data:text/plain,hi")).toBeNull();
    expect(parseHttpUrl("file:///etc/passwd")).toBeNull();
    expect(parseHttpUrl("javascript:alert(1)")).toBeNull();
    expect(parseHttpUrl("https://cdn.example.com/a\nb")).toBeNull();
    expect(parseHttpUrl("https://cdn.example.com/" + "a".repeat(8200))).toBeNull();
  });

  it("extracts extensions cleanly from filename or URL path", () => {
    expect(extractExtension("https://a.example/dl?id=1", "C:\\tmp\\App.TAR.GZ")).toBe("gz");
    expect(extractExtension("https://a.example/releases/v1.0/tool.AppImage?sig=xyz")).toBe("appimage");
    expect(extractExtension("https://a.example/noext")).toBe("");
  });
});

describe("classify 8-rule truth table", () => {
  const baseUrl = "https://cdn.example.com/archive.zip";

  it("intercepts when all 8 rules pass and p95 stays well under 5 ms", () => {
    const cache = makeGetCache(baseUrl, 1_000);
    const settings = defaultSettings();
    const timings: number[] = [];
    const res = classify({
      item: makeItem(),
      cache,
      settings,
      bypassNextUntil: 0,
      inFlightCount: 0,
      nowMs: 2_000,
    });
    expect(res).toEqual({
      intercept: true,
      reason: "ok",
      effectiveUrl: baseUrl,
      host: "cdn.example.com",
      ext: "zip",
      needsMatch: false,
    });
    for (let i = 0; i < 500; i++) {
      const t0 = performance.now();
      const out = classify({
        item: makeItem(),
        cache,
        settings,
        bypassNextUntil: 0,
        inFlightCount: 0,
        nowMs: 2_000,
      });
      expect(out.intercept).toBe(true);
      timings.push(performance.now() - t0);
    }
    timings.sort((a, b) => a - b);
    expect(timings[Math.floor(timings.length * 0.95)]).toBeLessThan(5);
  });

  it("denies each individual rule violation deterministically", () => {
    const cache = makeGetCache(baseUrl, 1_000);
    const settings = defaultSettings();
    const check = (over: Partial<Parameters<typeof classify>[0]>) =>
      classify({
        item: makeItem(),
        cache,
        settings,
        bypassNextUntil: 0,
        inFlightCount: 0,
        nowMs: 2_000,
        ...over,
      });

    expect(check({ item: makeItem({ state: "complete" }) })).toEqual({ intercept: false, reason: "not_in_progress" });
    expect(check({ item: makeItem({ incognito: true }) })).toEqual({ intercept: false, reason: "incognito" });
    expect(check({ item: makeItem({ byExtensionId: "abcdef" }) })).toEqual({
      intercept: false,
      reason: "extension_initiated",
    });
    expect(check({ item: makeItem({ url: "blob:https://a/1", finalUrl: "" }) })).toEqual({
      intercept: false,
      reason: "unsupported_scheme",
    });
    expect(check({ item: makeItem({ totalBytes: 100 }) })).toEqual({
      intercept: false,
      reason: "below_size_threshold",
    });
    expect(
      check({
        item: makeItem({
          url: "https://cdn.example.com/unknown",
          finalUrl: "",
          totalBytes: -1,
          mime: "text/plain",
        }),
      }),
    ).toEqual({ intercept: false, reason: "not_in_include_list" });
    // Chrome and Edge report an unknown size as 0, not as -1.
    expect(check({ item: makeItem({ totalBytes: 0, fileSize: 0 }) })).toMatchObject({ intercept: true });
    expect(check({ item: makeItem({ totalBytes: 0, fileSize: 100 }) })).toEqual({
      intercept: false,
      reason: "below_size_threshold",
    });
    expect(check({ settings: { ...settings, captureEnabled: false } })).toEqual({
      intercept: false,
      reason: "capture_disabled",
    });
    expect(
      check({ settings: { ...settings, bypassHosts: [{ host: "cdn.example.com", includeSubdomains: false }] } }),
    ).toEqual({ intercept: false, reason: "bypass_host" });
    expect(check({ item: makeItem({ url: "https://cdn.example.com/page.html", finalUrl: "" }) })).toEqual({
      intercept: false,
      reason: "excluded_extension",
    });
    expect(check({ bypassNextUntil: 5_000 })).toEqual({ intercept: false, reason: "one_shot_bypass" });
    expect(check({ inFlightCount: 4 })).toEqual({ intercept: false, reason: "handoff_limit_reached" });
  });

  it("captures without the access to sites when the size is known, and then asks for the same file", () => {
    const check = (cache: MethodCacheState, over: Partial<DownloadLike> = {}) =>
      classify({
        item: makeItem(over),
        cache,
        settings: defaultSettings(),
        bypassNextUntil: 0,
        inFlightCount: 0,
        nowMs: 2_000,
      });
    const none = emptyMethodCache();
    const posted = recordBeforeRequest(none, { url: baseUrl, method: "POST", tabId: 1, requestId: "p" }, 1_000);

    expect(check(makeGetCache(baseUrl))).toMatchObject({ intercept: true, needsMatch: false });
    expect(check(makeGetCache(baseUrl), { totalBytes: 0 })).toMatchObject({ intercept: true, needsMatch: false });
    expect(check(none)).toMatchObject({ intercept: true, needsMatch: true });
    for (const totalBytes of [0, -1]) {
      expect(check(none, { totalBytes })).toEqual({ intercept: false, reason: "no_get_evidence" });
    }
    expect(check(posted)).toEqual({ intercept: false, reason: "not_get" });
  });
});

describe("methodCache taint, TTL, LRU", () => {
  it("propagates POST taint through PRG 303 redirect to GET", () => {
    let c = recordBeforeRequest(
      emptyMethodCache(),
      { url: "https://bank.example/export", method: "POST", tabId: 3, requestId: "req-9" },
      1_000,
    );
    c = recordBeforeRedirect(
      c,
      {
        url: "https://bank.example/export",
        redirectUrl: "https://bank.example/statement.pdf",
        method: "POST",
        tabId: 3,
        requestId: "req-9",
      },
      1_050,
    );
    c = recordBeforeRequest(
      c,
      { url: "https://bank.example/statement.pdf", method: "GET", tabId: 3, requestId: "req-9" },
      1_100,
    );
    const whole = makeItem({ url: "https://bank.example/export", finalUrl: "https://bank.example/statement.pdf" });
    const last = makeItem({ url: "https://bank.example/statement.pdf", finalUrl: "" });
    // A server can take longer for an export than an entry is fresh.
    for (const at of [1_200, 1_200 + METHOD_CACHE_TTL_MS]) {
      expect(getEvidence(c, whole, at)).toBe("not_get");
      expect(getEvidence(c, last, at)).toBe("not_get");
    }
  });

  it("expires entries past TTL and caps LRU at 256", () => {
    let c = emptyMethodCache();
    for (let i = 0; i < METHOD_CACHE_MAX_ENTRIES + 20; i++) {
      c = recordBeforeRequest(
        c,
        { url: `https://cdn.example.com/f${i}.bin`, method: "GET", tabId: 1, requestId: `r${i}` },
        1_000 + i,
      );
    }
    expect(c.order.length).toBe(METHOD_CACHE_MAX_ENTRIES);
    expect(c.entries["https://cdn.example.com/f0.bin"]).toBeUndefined();
    const item = makeItem({ url: `https://cdn.example.com/f${METHOD_CACHE_MAX_ENTRIES + 19}.bin`, finalUrl: "" });
    const at = 1_000 + METHOD_CACHE_MAX_ENTRIES + 19;
    expect(getEvidence(c, item, at + METHOD_CACHE_TTL_MS)).toBe("get");
    expect(getEvidence(c, item, at + METHOD_CACHE_TTL_MS + 1)).toBe("none");
  });
});

describe("handoff commit-after-confirm & exhaustive fail-open table", () => {
  function mockDeps(
    handler: HandoffDeps["request"],
    overrides: Partial<HandoffDeps> = {},
  ): { deps: HandoffDeps; calls: string[]; badges: string[] } {
    const calls: string[] = [];
    const badges: string[] = [];
    const deps: HandoffDeps = {
      request: async (op, payload, timeoutMs) => {
        calls.push(`${op}:${String(payload.commit ?? "")}`);
        return handler(op, payload, timeoutMs);
      },
      pauseKeepsConnection: false,
      needsMatch: false,
      pauseBrowserDownload: async () => {
        calls.push("pause");
      },
      resumeBrowserDownload: async () => {
        calls.push("resume");
      },
      cancelBrowserDownload: async () => {
        calls.push("cancel");
      },
      eraseBrowserDownload: async () => {
        calls.push("erase");
      },
      readHeaders: async () => ({ consent: { cookies: false, authorization: false } }),
      onBadge: (k) => badges.push(k),
      sleep: async () => {},
      ...overrides,
    };
    return { deps, calls, badges };
  }

  it("stops the browser copy before it asks, and lets it run on when Downdeck does not take over", async () => {
    // As Chromium reports a new download.
    const fresh = makeItem({ canResume: false });
    const queued = async (op: string) =>
      op === "enqueue"
        ? { v: 1, ok: true, accepted: [{ id: "id-1", state: "Queued", committable: false }], rejected: [] }
        : { v: 1, ok: true };

    const chromium = mockDeps(queued, { pauseKeepsConnection: true });
    await executeHandoff(fresh, "cdn.example.com", chromium.deps);
    expect(chromium.calls).toEqual(["pause", "enqueue:", "abort_handoff:", "resume"]);

    const firefox = mockDeps(queued);
    await executeHandoff(fresh, "cdn.example.com", firefox.deps);
    expect(firefox.calls).toEqual(["enqueue:", "abort_handoff:"]);
  });

  it.each([
    // [compared, a match is needed, result]
    ["yes", true, "ok"],
    ["yes", false, "ok"],
    ["unknown", false, "ok"],
    [undefined, false, "ok"],
    ["unknown", true, "unverified"],
    [undefined, true, "unverified"],
    ["no", true, "different_file"],
    ["no", false, "different_file"],
  ])("with matches=%s and needsMatch=%s ends with %s", async (matches, needsMatch, reason) => {
    const { deps, calls } = mockDeps(
      async (op, payload) =>
        op === "enqueue"
          ? { v: 1, ok: true, accepted: [{ id: "id-1", state: "Running", committable: true }], rejected: [] }
          : { v: 1, ok: true, state: "Running", committable: true, committed: payload.commit === true, matches },
      { pauseKeepsConnection: true, needsMatch },
    );
    const result = await executeHandoff(makeItem(), "cdn.example.com", deps);
    expect(result.reason).toBe(reason);
    expect(calls.slice(3)).toEqual(
      reason === "ok" ? ["confirm:true", "cancel", "erase"] : ["abort_handoff:", "resume"],
    );
  });

  it("commits only after confirm{commit:true} and cancels browser download last", async () => {
    const { deps, calls, badges } = mockDeps(async (op, payload) => {
      if (op === "enqueue") {
        return { v: 1, ok: true, accepted: [{ id: "id-1", state: "Probing", committable: false }], rejected: [] };
      }
      if (op === "confirm" && payload.commit === false) {
        return { v: 1, ok: true, state: "Running", downloaded_bytes: 4096, committable: true, committed: false };
      }
      return { v: 1, ok: true, state: "Running", downloaded_bytes: 8192, committable: true, committed: true };
    });
    const res = await executeHandoff(makeItem({ canResume: true }), "cdn.example.com", deps);
    expect(res.outcome).toBe("committed");
    expect(calls).toEqual(["pause", "enqueue:", "confirm:false", "confirm:true", "cancel", "erase"]);
    expect(badges).toEqual(["ok"]);
  });

  it("sends a name only when the browser knows it, so that Downdeck can take the one of the server", async () => {
    for (const [filename, hint] of [[undefined, undefined], ["", undefined], ["C:\\Users\\a\\Downloads\\tool.zip", "tool.zip"]] as const) {
      let sentItem: Record<string, unknown> | undefined;
      const { deps } = mockDeps(async (op, payload) => {
        if (op === "enqueue") {
          sentItem = (payload.items as Array<Record<string, unknown>>)[0];
          return { v: 1, ok: true, accepted: [{ id: "id-n", state: "Running", committable: true }], rejected: [] };
        }
        return { v: 1, ok: true, state: "Running", downloaded_bytes: 1024, committable: true, committed: true };
      });
      const url = "https://codeload.example.com/zip/refs/heads/main";
      const r = await executeHandoff(makeItem({ url, finalUrl: url, filename }), "codeload.example.com", deps);
      expect(sentItem?.filename_hint).toBe(hint);
      // The popup still shows a name.
      expect(r.filename).toBe(hint ?? "main");
    }
  });

  it("sends a size only when the browser knows it", async () => {
    for (const [totalBytes, hint] of [[4096, 4096], [0, undefined], [-1, undefined]] as const) {
      let sentItem: Record<string, unknown> | undefined;
      const { deps } = mockDeps(async (op, payload) => {
        if (op === "enqueue") sentItem = (payload.items as Array<Record<string, unknown>>)[0];
        return { v: 1, ok: true, accepted: [], rejected: [] };
      });
      await executeHandoff(makeItem({ totalBytes }), "cdn.example.com", deps);
      expect(sentItem?.size_hint).toBe(hint);
    }
  });

  it("omits non-HTTP referrers (about:blank, data:, chrome-extension:) so valid downloads succeed", async () => {
    for (const badRef of ["about:blank", "data:text/plain,hi", "chrome-extension://abc/page.html"]) {
      let sentItem: Record<string, unknown> | undefined;
      const { deps } = mockDeps(async (op, payload) => {
        if (op === "enqueue") {
          const items = payload.items as Array<Record<string, unknown>>;
          sentItem = items[0];
          return { v: 1, ok: true, accepted: [{ id: "id-ref", state: "Running", committable: true }], rejected: [] };
        }
        return { v: 1, ok: true, state: "Running", downloaded_bytes: 1024, committable: true, committed: true };
      });
      const r = await executeHandoff(makeItem({ referrer: badRef }), "cdn.example.com", deps);
      expect(r.outcome).toBe("committed");
      expect(sentItem?.referrer).toBeUndefined();
    }
  });

  it("fails open cleanly across every §6.6 failure case", async () => {
    // 1. Host missing / daemon offline / queue_full / timeout before enqueue id
    for (const code of ["host_missing", "daemon_offline", "queue_full", "timeout", "host_disconnected"]) {
      const { deps, calls } = mockDeps(async () => {
        throw new NativeClientError(code, code);
      });
      const r = await executeHandoff(makeItem({ canResume: true }), "cdn.example.com", deps);
      expect(r).toMatchObject({ outcome: "fail_open", reason: code });
      expect(calls).toEqual(["pause", "enqueue:", "resume"]);
    }

    // 2. Rejected (SSRF / invalid_url)
    {
      const { deps, calls } = mockDeps(async () => ({
        v: 1,
        ok: true,
        accepted: [],
        rejected: [{ index: 0, code: "invalid_url" }],
      }));
      const r = await executeHandoff(makeItem(), "cdn.example.com", deps);
      expect(r).toMatchObject({ outcome: "fail_open", reason: "invalid_url" });
      expect(calls).not.toContain("cancel");
    }

    // 3. Queued => immediate abort_handoff, zero polling
    {
      const { deps, calls } = mockDeps(async (op) => {
        if (op === "enqueue") {
          return { v: 1, ok: true, accepted: [{ id: "id-q", state: "Queued", committable: false }], rejected: [] };
        }
        return { v: 1, ok: true, aborted: true };
      });
      const r = await executeHandoff(makeItem({ canResume: true }), "cdn.example.com", deps);
      expect(r).toMatchObject({ outcome: "fail_open", reason: "queued", duplicatePossible: false });
      expect(calls).toEqual(["pause", "enqueue:", "abort_handoff:", "resume"]);
    }

    // 4. Auth failure / AwaitingRefresh surfaces authPromptHost
    {
      const { deps } = mockDeps(async (op) => {
        if (op === "enqueue") {
          return { v: 1, ok: true, accepted: [{ id: "id-a", state: "Probing", committable: false }], rejected: [] };
        }
        if (op === "confirm") {
          return { v: 1, ok: true, state: "AwaitingRefresh", committable: false, committed: false };
        }
        return { v: 1, ok: true, aborted: true };
      });
      const r = await executeHandoff(makeItem(), "files.example.com", deps);
      expect(r).toMatchObject({
        outcome: "fail_open",
        reason: "awaitingrefresh",
        authPromptHost: "files.example.com",
      });
    }

    // 5. Confirm timeout triggers abort_handoff
    {
      let t = 0;
      const { deps, calls } = mockDeps(
        async (op) => {
          if (op === "enqueue") {
            return { v: 1, ok: true, accepted: [{ id: "id-t", state: "Probing", committable: false }], rejected: [] };
          }
          if (op === "confirm") {
            t += 2_000;
            return { v: 1, ok: true, state: "Probing", committable: false, committed: false };
          }
          return { v: 1, ok: true, aborted: true };
        },
        { now: () => t },
      );
      const r = await executeHandoff(makeItem({ canResume: true }), "cdn.example.com", deps);
      expect(r).toMatchObject({ outcome: "fail_open", reason: "confirm_timeout" });
      expect(calls).toContain("abort_handoff:");
      expect(calls).toContain("resume");
    }

    // 6. abort_handoff itself fails => duplicatePossible: true, still resumes browser download
    {
      const { deps, calls } = mockDeps(async (op) => {
        if (op === "enqueue") {
          return { v: 1, ok: true, accepted: [{ id: "id-d", state: "Probing", committable: false }], rejected: [] };
        }
        if (op === "confirm") throw new NativeClientError("host_disconnected", "died");
        throw new NativeClientError("host_disconnected", "dead");
      });
      const r = await executeHandoff(makeItem({ canResume: true }), "cdn.example.com", deps);
      expect(r).toMatchObject({ outcome: "fail_open", duplicatePossible: true });
      expect(calls).toContain("resume");
    }

    // 7. downloads.cancel throws after commit => still returns committed (harmless duplicate)
    {
      const { deps } = mockDeps(
        async (op, payload) => {
          if (op === "enqueue") {
            return { v: 1, ok: true, accepted: [{ id: "id-c", state: "Running", committable: true }], rejected: [] };
          }
          if (op === "confirm" && payload.commit === true) {
            return { v: 1, ok: true, state: "Running", committable: true, committed: true };
          }
          return { v: 1, ok: true, state: "Running", committable: true, committed: false };
        },
        {
          cancelBrowserDownload: async () => {
            throw new Error("already gone");
          },
        },
      );
      const r = await executeHandoff(makeItem(), "cdn.example.com", deps);
      expect(r.outcome).toBe("committed");
    }
  });

  it("takes back a download that Downdeck accepts after the browser has gone on", async () => {
    let answerLate: ((reply: NativeReply) => void) | undefined;
    const aborted: unknown[] = [];
    const { deps, calls } = mockDeps(async (op, payload) => {
      if (op === "enqueue") throw new NativeClientError("timeout", "too late");
      aborted.push(payload.id);
      return { v: 1, ok: true };
    });
    const { request } = deps;
    deps.request = (op, payload, timeoutMs, onLate) => {
      if (op === "enqueue") answerLate = onLate;
      return request(op, payload, timeoutMs);
    };
    const r = await executeHandoff(makeItem({ canResume: true }), "cdn.example.com", deps);
    expect(r).toMatchObject({ outcome: "fail_open", reason: "timeout" });
    expect(calls).toEqual(["pause", "enqueue:", "resume"]);

    answerLate!({ v: 1, ok: true, accepted: [{ id: "id-late", state: "Probing" }], rejected: [] });
    expect(aborted).toEqual(["id-late"]);
    expect(() => answerLate!({ v: 1, ok: true })).not.toThrow();
  });

  it.each([
    ["not_abortable", "committed", ["cancel", "erase"]],
    [undefined, "fail_open", ["resume"]],
  ])("finds out who has the download when the commit gets no answer (%s)", async (abortError, outcome, last) => {
    const { deps, calls } = mockDeps(async (op, payload) => {
      if (op === "enqueue") {
        return { v: 1, ok: true, accepted: [{ id: "id-c", state: "Running", committable: true }], rejected: [] };
      }
      if (payload.commit) throw new NativeClientError("timeout", "too late");
      if (op === "abort_handoff" && abortError) throw new NativeClientError(abortError, "no");
      return { v: 1, ok: true, state: "Running", committable: true };
    });
    const r = await executeHandoff(makeItem({ canResume: true }), "cdn.example.com", deps);
    expect(r.outcome).toBe(outcome);
    expect(r.duplicatePossible ?? false).toBe(false);
    expect(calls).toEqual(["pause", "enqueue:", "confirm:false", "confirm:true", "abort_handoff:", ...last]);
  });
});

describe("credentials default-deny & storeId scoping", () => {
  it("never reads cookies when host is untrusted or permission is denied", async () => {
    const getAllCookies = vi.fn(async () => [{ name: "sid", value: "secret" }]);
    const res1 = await readConsentedHeaders(
      "https://files.example.com/a.zip",
      "files.example.com",
      {},
      1,
      { trustedHosts: [] },
      {
        hasCookiesPermission: async () => true,
        getAllCookies,
        getAllCookieStores: async () => [{ id: "0", tabIds: [1] }],
      },
    );
    expect(res1.consent.cookies).toBe(false);
    expect(getAllCookies).not.toHaveBeenCalled();

    const res2 = await readConsentedHeaders(
      "https://files.example.com/a.zip",
      "files.example.com",
      {},
      1,
      { trustedHosts: [{ host: "files.example.com", includeSubdomains: false }] },
      {
        hasCookiesPermission: async () => false,
        getAllCookies,
        getAllCookieStores: async () => [{ id: "0", tabIds: [1] }],
      },
    );
    expect(res2.consent.cookies).toBe(false);
    expect(getAllCookies).not.toHaveBeenCalled();
  });

  it("prefers Firefox item.cookieStoreId and fails closed on unknown store", async () => {
    const getAllCookieStores = vi.fn(async () => [{ id: "0", tabIds: [5] }]);
    expect(await resolveStoreId({ cookieStoreId: "firefox-container-2" }, 5, { getAllCookieStores })).toBe(
      "firefox-container-2",
    );
    expect(await resolveStoreId({}, 5, { getAllCookieStores })).toBe("0");
    expect(await resolveStoreId({}, 999, { getAllCookieStores })).toBeNull();
  });
});

describe("nativePort, settings, format helpers", () => {
  it("handles idle disconnect, version mismatch, and backoff bounds", async () => {
    vi.useFakeTimers();
    let msgListener: ((m: unknown) => void) | null = null;
    const disconnect = vi.fn();
    const fakePort: NativePortLike = {
      postMessage: (m) => {
        if (m.op === "hello") {
          msgListener?.({
            v: 1,
            rid: m.rid,
            ok: false,
            error: { code: "unsupported_version", message: "Unsupported." },
          });
        } else {
          msgListener?.({ v: 1, rid: m.rid, ok: true });
        }
      },
      disconnect,
      onMessage: { addListener: (fn) => (msgListener = fn) },
      onDisconnect: { addListener: () => {} },
    };
    const onMismatch = vi.fn();
    const client = new NativePortClient({
      connect: () => fakePort,
      getLastError: () => undefined,
      onVersionMismatch: onMismatch,
      idleCloseMs: 20_000,
    });
    await expect(client.request("hello")).rejects.toMatchObject({ code: "unsupported_version" });
    expect(onMismatch).toHaveBeenCalledOnce();
    await expect(client.request("status")).rejects.toMatchObject({ code: "unsupported_version" });
    vi.advanceTimersByTime(20_001);
    expect(disconnect).toHaveBeenCalledOnce();
    vi.useRealTimers();

    expect(computeBackoffMs(0, () => 0)).toBe(1_000);
    expect(computeBackoffMs(10, () => 1)).toBe(30_000);
  });

  it("hands a late reply on once, and none after the port is closed", async () => {
    vi.useFakeTimers();
    const sent: Record<string, unknown>[] = [];
    let answer: ((m: unknown) => void) | undefined;
    const client = new NativePortClient({
      connect: () => ({
        postMessage: (m) => void sent.push(m),
        disconnect: () => {},
        onMessage: { addListener: (fn) => (answer = fn) },
        onDisconnect: { addListener: () => {} },
      }),
      getLastError: () => undefined,
    });
    const onLate = vi.fn();
    for (const round of [1, 2, 3]) {
      const asked = client.request("enqueue", {}, 100, onLate);
      const refused = expect(asked).rejects.toMatchObject({ code: "timeout" });
      vi.advanceTimersByTime(101);
      await refused;
      // Closing the port ends the session, and the connector then takes everything back by itself.
      if (round === 3) client.disconnect();
      const reply = { v: 1, rid: sent.at(-1)!.rid, ok: round !== 2 };
      answer!(reply);
      answer!(reply);
      expect(onLate).toHaveBeenCalledTimes(1);
    }
    vi.useRealTimers();
  });

  it("sanitizes settings and matches hosts/formatting", () => {
    expect(normalizeHost("  Files.Example.COM. ")).toBe("files.example.com");
    expect(normalizeHost("https://bad/path")).toBeNull();
    expect(normalizeHost("my_files.example.com")).toBe("my_files.example.com");
    expect(
      hostMatchesRules("sub.example.com", [{ host: "example.com", includeSubdomains: true }]),
    ).toBe(true);
    expect(
      hostMatchesRules("sub.example.com", [{ host: "example.com", includeSubdomains: false }]),
    ).toBe(false);
    expect(isOneShotBypassActive(2_000, 1_000)).toBe(true);
    expect(isOneShotBypassActive(1_000, 2_000)).toBe(false);
    expect(sanitizeSettings({ alarmPeriodSecs: 5, minSizeBytes: -10 }).alarmPeriodSecs).toBe(30);
    expect(formatBytes(1536)).toBe("1.50 KB");
    expect(formatSpeed(2 * 1024 * 1024)).toBe("2.00 MB/s");
    expect(formatAge(125)).toBe("2m");
  });
});

describe("sites without the button on videos", () => {
  const muted = (...hosts: string[]) => ({ ...defaultSettings(), videoButtonMutedHosts: hosts });

  it("cover the site with and without www and what is below it, and nothing else", () => {
    const settings = muted("www.video.example", "en.wiki.example");
    for (const host of ["www.video.example", "video.example", "m.video.example", "EN.wiki.example"]) {
      expect(isVideoButtonMuted(settings, host), host).toBe(true);
    }
    for (const host of ["myvideo.example", "example", "de.wiki.example", "wiki.example"]) {
      expect(isVideoButtonMuted(settings, host), host).toBe(false);
    }
  });

  it("can be shown again from every address of the site", () => {
    const once = setVideoButtonMuted(muted("www.video.example"), "m.video.example", true);
    expect(once.videoButtonMutedHosts).toEqual(["m.video.example"]);
    expect(setVideoButtonMuted(muted("www.video.example", "b.example"), "m.video.example", false).videoButtonMutedHosts).toEqual(["b.example"]);
  });

  it("read old and broken settings, and keep the newest sites when the list is full", () => {
    expect(sanitizeSettings({ captureEnabled: false }).videoButtonMutedHosts).toEqual([]);
    expect(sanitizeSettings({ videoButtonMutedHosts: "a.example" }).videoButtonMutedHosts).toEqual([]);
    expect(sanitizeSettings({ videoButtonMutedHosts: ["A.example", 5, "a.example", "bad/host"] }).videoButtonMutedHosts).toEqual(["a.example"]);
    const full = muted(...Array.from({ length: MAX_MUTED_VIDEO_HOSTS }, (_, i) => `s${i}.example`));
    const { videoButtonMutedHosts } = sanitizeSettings(setVideoButtonMuted(full, "new.example", true));
    expect(videoButtonMutedHosts).toHaveLength(MAX_MUTED_VIDEO_HOSTS);
    expect(videoButtonMutedHosts.at(-1)).toBe("new.example");
  });
});
