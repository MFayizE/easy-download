import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, ApiError, eventsUrl } from "./api";

type Call = { url: string; init: RequestInit };
let calls: Call[] = [];

function mockFetch(responder: (url: string, init: RequestInit) => Response) {
  calls = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      calls.push({ url, init });
      return responder(url, init);
    }),
  );
}

const json = (body: unknown, status = 200, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json", ...headers } });

const headersOf = (c: Call) => c.init.headers as Record<string, string>;

beforeEach(() => api.clearSession());
afterEach(() => vi.unstubAllGlobals());

describe("api: cookie session + CSRF discipline (rule W-9)", () => {
  it("login posts the key once WITHOUT a CSRF header, then keeps the CSRF value in memory only", async () => {
    mockFetch((url) => (url === "v1/auth/session" ? json({ scope: "control", csrf: "csrf-abc", expires_in: 1200 }) : json({})));
    expect(api.hasCsrf()).toBe(false);
    const res = await api.login("ddk_aaaaaaaa_secret");
    expect(res.scope).toBe("control");
    expect(api.hasCsrf()).toBe(true);
    const login = calls[0] as Call;
    expect(login.init.method).toBe("POST");
    expect(headersOf(login)["X-Downdeck-CSRF"]).toBeUndefined();
    expect(JSON.parse(login.init.body as string)).toEqual({ key: "ddk_aaaaaaaa_secret" });
    expect(login.init.credentials).toBe("same-origin");
    // Nothing is persisted anywhere the page could later read back.
    expect(JSON.stringify(Object.entries(window.localStorage))).not.toContain("csrf-abc");
    expect(document.cookie).not.toContain("csrf-abc");
  });

  it("every state-changing call attaches X-Downdeck-CSRF; GET never does; all are same-origin", async () => {
    mockFetch((url) => (url === "v1/auth/session" ? json({ scope: "admin", csrf: "tok", expires_in: 1 }) : new Response(null, { status: 204 })));
    await api.login("k");
    calls = [];
    await api.pause("id1");
    await api.resume("id1");
    await api.downloadFirst("id1");
    await api.cancel("id1");
    await api.remove("id1", false);
    await api.pauseAll();
    await api.resumeAll();
    await api.add("https://example.com/a", false);
    await api.updateSettings({ overwrite_existing: true });
    for (const c of calls) {
      expect(headersOf(c)["X-Downdeck-CSRF"], `${c.init.method} ${c.url}`).toBe("tok");
      expect(c.init.credentials).toBe("same-origin");
      expect(c.url.startsWith("v1/")).toBe(true);
    }
    expect(calls.length).toBe(9);
    calls = [];
    mockFetch(() => json({ items: [] }));
    await api.list(10);
    await api.stats().catch(() => {});
    expect(calls.every((c) => headersOf(c)["X-Downdeck-CSRF"] === undefined)).toBe(true);
  });

  it("logout clears the in-memory CSRF even when the request fails", async () => {
    mockFetch((url) => (url === "v1/auth/session" && calls.length === 1 ? json({ scope: "read", csrf: "t", expires_in: 1 }) : json({ error: { code: "X", message: "boom" } }, 500)));
    await api.login("k");
    await expect(api.logout()).rejects.toBeInstanceOf(ApiError);
    expect(api.hasCsrf()).toBe(false);
  });

  it("turns the server error envelope and Retry-After into a typed error", async () => {
    mockFetch(() => json({ error: { code: "UNAUTHORIZED", message: "too many failed authentication attempts" } }, 429, { "Retry-After": "42" }));
    const err = (await api.login("bad").catch((e: unknown) => e)) as ApiError;
    expect(err).toBeInstanceOf(ApiError);
    expect(err.status).toBe(429);
    expect(err.retryAfterSecs).toBe(42);
    expect(err.message).toContain("too many");
  });

  it("encodes path segments and never puts credentials in a URL", async () => {
    mockFetch(() => json({}));
    await api.peers("a/b?c");
    expect((calls[0] as Call).url).toBe("v1/downloads/a%2Fb%3Fc/peers");
    await api.search("x y&z");
    expect((calls[1] as Call).url).toBe("v1/history/search?q=x%20y%26z&limit=200");
    for (const c of calls) expect(c.url).not.toMatch(/[?&](token|key|csrf)=/i);
  });

  it("resolves the API and the event stream beside the page, at / and below a base path", async () => {
    mockFetch(() => json({}));
    await api.health();
    const { url } = calls[0] as Call;
    const origin = location.origin;
    const ws = origin.replace(/^http/, "ws");
    for (const [page, base] of [["/", "/"], ["/index.html", "/"], ["/downdeck/", "/downdeck/"], ["/apps/downdeck/", "/apps/downdeck/"]]) {
      history.replaceState(null, "", page);
      expect(new URL(url, document.baseURI).href).toBe(`${origin}${base}v1/health`);
      expect(eventsUrl(250)).toBe(`${ws}${base}v1/events?interval_ms=250`);
    }
    history.replaceState(null, "", "/");
  });
});
